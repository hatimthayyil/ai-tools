use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs, io,
    marker::PhantomData,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, DeserializeSeed, Error as _, IgnoredAny, MapAccess, Visitor},
};
use toml::Spanned;

use crate::{
    backup,
    file::{AtPath, pretty},
    project::{self, CONVERTER, Project},
    summariser, thread,
};

/// The settings file: the user's in `~/.ai`, a project's at or above where `ai` runs.
pub const FILE: &str = "ai.toml";

/// The variable that moves the user's [`Homes`]: set, `~/ai` and `~/.ai` are `ai` and `.ai` in
/// the directory it names, and the rest of the user's home stays where it is.
pub const HOME_VAR: &str = "AI_HOME";

/// The link in a project's top directory to its [private settings](Project::private).
pub const LOCAL: &str = "ai.local.toml";

/// Refuses an [`LOCAL`] in `home` that is a file of its own rather than the link to `private`,
/// the project's private settings.
pub fn check_link(home: &Path, private: &Path) -> Result<()> {
    let p = home.join(LOCAL);
    match fs::symlink_metadata(&p) {
        Ok(m) if !m.file_type().is_symlink() => bail!(
            "{} is a file of its own. Move it to {}, then run `ai init` to link it.",
            pretty(&p),
            pretty(private)
        ),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).at(&p),
    }
}

/// Where `ai` keeps one user's stores. `repo` is the user's git repository, `~/ai`: every
/// thread and each project's private settings, what a new machine needs. `machine` is `~/.ai`:
/// what belongs to this machine and never goes in git, such as locks, logs, the settings and the
/// backup. `home` is the user's home, which holds each harness's folder by default, and both
/// others unless [`HOME_VAR`] moves them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Homes {
    pub repo: PathBuf,
    pub machine: PathBuf,
    pub home: PathBuf,
}

impl Homes {
    /// `~/ai` and `~/.ai`, or `ai` and `.ai` in the directory [`HOME_VAR`] names. An empty or
    /// relative [`HOME_VAR`] is an error.
    pub fn user() -> Result<Homes> {
        let moved = moved()?;
        let home = std::env::home_dir().context("Cannot find your home directory: set HOME.")?;
        Ok(match moved {
            Some(dir) => Homes {
                home,
                ..Homes::at(&dir)
            },
            None => Homes::at(&home),
        })
    }

    /// `ai` and `.ai` in `dir`, as a home directory holds them.
    pub fn at(dir: &Path) -> Homes {
        Homes {
            repo: dir.join("ai"),
            machine: dir.join(".ai"),
            home: dir.to_path_buf(),
        }
    }

    /// The user's own `ai.toml`, in `machine`.
    pub fn settings(&self) -> PathBuf {
        self.machine.join(FILE)
    }

    /// Makes `c`, a run of this program, find these homes, laid out as [`Homes::at`] lays them
    /// out: its [`Homes::user`] is these.
    pub fn name_to<'c>(&self, c: &'c mut Command) -> &'c mut Command {
        let dir = self.repo.parent().expect("~/ai is in a directory");
        c.env("HOME", &self.home).env(HOME_VAR, dir)
    }
}

/// The directory [`HOME_VAR`] names, `None` while it is unset.
fn moved() -> Result<Option<PathBuf>> {
    let Some(v) = std::env::var_os(HOME_VAR) else {
        return Ok(None);
    };
    let dir = PathBuf::from(v);
    if dir.as_os_str().is_empty() {
        bail!("{HOME_VAR} is empty: set it to an absolute path, or unset it.");
    }
    if !dir.is_absolute() {
        bail!(
            "{HOME_VAR} is '{}', a relative path: set it to an absolute path, or unset it.",
            dir.display()
        );
    }
    Ok(Some(dir))
}

/// The project's `ai.toml`: the nearest at or above `cwd`, never the user's in `homes`.
pub fn project_file(homes: &Homes, cwd: &Path) -> Option<PathBuf> {
    nearest(Some(&homes.settings()), cwd)
}

/// Whether `p` is the user's `ai.toml` in `homes`.
pub fn is_user(homes: &Homes, p: &Path) -> bool {
    same(&homes.settings(), p)
}

fn nearest(user: Option<&Path>, cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .map(|d| d.join(FILE))
        .filter(|p| !user.is_some_and(|u| same(u, p)))
        .find(|p| p.is_file())
}

fn same(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// The tables an `ai.toml` may hold, each read on its own by the commands that use it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Tables {
    project: Option<IgnoredAny>,
    #[serde(rename = "thread")]
    _thread: Option<IgnoredAny>,
    #[serde(rename = "memory")]
    _memory: Option<IgnoredAny>,
    #[serde(rename = "summariser")]
    _summariser: Option<IgnoredAny>,
    #[serde(rename = "threads")]
    _threads: Option<IgnoredAny>,
    backup: Option<IgnoredAny>,
}

/// `[threads.<name>]`: what a thread runs with. A relative `instructions` is from the folder of the
/// file that sets it, or for the private settings from the project's [`home`](project::home), where
/// their [link](LOCAL) sits; a relative `worktree` is from the home, so every checkout of the
/// project names the same directory. Its superiors are the [`Hierarchy`]'s.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Thread {
    /// The Markdown files of the thread's instructions, one from each file that names one: the
    /// user's, then the project's, then the local one.
    pub instructions: Vec<PathBuf>,
    /// The directory the thread's sessions run in.
    pub worktree: Option<PathBuf>,
}

/// `[threads.<name>]` read for the thread itself: `reports-to` is only named, so a bad hierarchy
/// stops nothing that runs the thread. Its keys are [`Rank`]'s.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Keys {
    #[serde(deserialize_with = "paths")]
    instructions: Vec<PathBuf>,
    #[serde(deserialize_with = "path")]
    worktree: Option<PathBuf>,
    #[serde(rename = "reports-to")]
    _reports_to: IgnoredAny,
}

/// `[threads.<name>]` read for the [`Hierarchy`]: the other keys are only named, so a bad one
/// stops nothing that reads the hierarchy. Its keys are [`Keys`]'.
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Rank {
    /// `None` when the file does not set the key.
    #[serde(rename = "reports-to", deserialize_with = "superiors")]
    reports_to: Option<Vec<String>>,
    #[serde(rename = "instructions")]
    _instructions: IgnoredAny,
    #[serde(rename = "worktree")]
    _worktree: IgnoredAny,
}

fn path<'de, D: Deserializer<'de>>(d: D) -> Result<Option<PathBuf>, D::Error> {
    match String::deserialize(d)?.trim() {
        "" => Err(D::Error::custom(
            "is empty: name a path, or leave the key out",
        )),
        p => Ok(Some(p.into())),
    }
}

/// A whole number of 1 or more.
pub(crate) fn positive<'de, D: Deserializer<'de>>(d: D) -> Result<Option<usize>, D::Error> {
    match usize::deserialize(d)? {
        0 => Err(D::Error::custom("must be a positive whole number")),
        n => Ok(Some(n)),
    }
}

/// A [thread name](thread::check_name).
pub(crate) fn thread_name<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let name = String::deserialize(d)?;
    thread::check_name(&name).map_err(D::Error::custom)?;
    Ok(Some(name))
}

fn paths<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<PathBuf>, D::Error> {
    Ok(path(d)?.into_iter().collect())
}

/// Thread names, each a [name](thread::check_name), none twice.
fn superiors<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
    let names = Vec::<String>::deserialize(d)?;
    let mut seen = BTreeSet::new();
    for n in &names {
        thread::check_name(n).map_err(D::Error::custom)?;
        if !seen.insert(n) {
            return Err(D::Error::custom(format!("names {n} twice")));
        }
    }
    Ok(Some(names))
}

impl Thread {
    fn over(self, base: Thread) -> Thread {
        Thread {
            instructions: [base.instructions, self.instructions].concat(),
            worktree: self.worktree.or(base.worktree),
        }
    }

    fn under(self, root: &Path) -> Thread {
        Thread {
            worktree: self.worktree.map(|p| root.join(p)),
            ..self
        }
    }
}

/// What `seed` reads from key `key` of a table, the table's other keys skipped unread; `None`
/// without the key.
struct Only<'a, S> {
    key: &'a str,
    seed: S,
}

impl<'de, S: DeserializeSeed<'de>> DeserializeSeed<'de> for Only<'_, S> {
    type Value = Option<S::Value>;

    fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
        d.deserialize_map(self)
    }
}

impl<'de, S: DeserializeSeed<'de>> Visitor<'de> for Only<'_, S> {
    type Value = Option<S::Value>;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a table")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut seed = Some(self.seed);
        let mut found = None;
        while let Some(k) = map.next_key::<String>()? {
            match seed.take_if(|_| k == self.key) {
                Some(s) => found = Some(map.next_value_seed(s)?),
                None => {
                    map.next_value::<IgnoredAny>()?;
                }
            }
        }
        Ok(found)
    }
}

/// One `ai.toml` that exists: where it is, the folder its relative instructions are from, its
/// place, and its text, which is TOML holding only the tables its place allows.
struct Source {
    path: PathBuf,
    dir: PathBuf,
    layer: Layer,
    text: String,
}

impl Source {
    /// The `ai.toml` at `path`, `None` without the file. Refuses text that is not TOML, a table
    /// no part of the settings has, and `[project]` outside a project's own file: each leaves
    /// every part of the file in doubt.
    fn read(path: &Path, dir: PathBuf, layer: Layer) -> Result<Option<Source>> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).at(path),
        };
        let s = Source {
            path: path.to_path_buf(),
            dir,
            layer,
            text,
        };
        let tables: Tables = s.de(PhantomData)?;
        if tables.project.is_some() {
            match layer {
                Layer::User => bail!(
                    "{}: [project] belongs in a project's {FILE}, not in your own.",
                    pretty(path)
                ),
                Layer::Local => bail!(
                    "{}: [project] belongs in the project's {FILE}, not in its private one.",
                    pretty(path)
                ),
                Layer::Project => {}
            }
        }
        if tables.backup.is_some() && !matches!(layer, Layer::User) {
            bail!(
                "{}: [backup] belongs in your own {FILE}, not in a project's: a project's \
                 settings never choose where backups go or what commands print their passwords.",
                pretty(path)
            );
        }
        Ok(Some(s))
    }

    /// What `seed` reads from the file; a bad key or value names the file.
    fn de<'a, S: DeserializeSeed<'a>>(&'a self, seed: S) -> Result<S::Value> {
        toml::Deserializer::parse(&self.text)
            .and_then(|d| seed.deserialize(d))
            .map_err(|e| anyhow!("{}: {e}", pretty(&self.path)))
    }

    /// Table `key`, `None` when the file has none.
    fn part<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.de(Only {
            key,
            seed: PhantomData,
        })
    }
}

/// `[project]` of the project's `ai.toml` at `p`, `None` without the file or the table. Only the
/// file as a whole and that table are checked: a bad key elsewhere in it stops nothing that needs
/// the project.
pub(crate) fn project_table(p: &Path) -> Result<Option<project::Table>> {
    let dir = p.parent().unwrap_or(Path::new("")).to_path_buf();
    match Source::read(p, dir, Layer::Project)? {
        Some(s) => s.part("project"),
        None => Ok(None),
    }
}

/// `[backup]` of the user's own `ai.toml` at `file`, the only file that may hold the table; its
/// defaults without the file or the table. Only the file as a whole and that table are checked.
pub(crate) fn backup(file: &Path) -> Result<backup::config::Table> {
    let dir = file.parent().unwrap_or(Path::new("")).to_path_buf();
    Ok(match Source::read(file, dir, Layer::User)? {
        Some(s) => s.part("backup")?.unwrap_or_default(),
        None => backup::config::Table::default(),
    })
}

/// What `ai.toml` sets: the project's private settings over its `ai.toml` over the user's, key by
/// key, except a thread's instructions, which add up; unset keys keep their defaults.
///
/// Each part is read when a command asks for it, from the files as they are then, so a bad key
/// or value stops only the commands that read its part. A file that is not TOML, or holds a table
/// no part has, stops every part read from it: what it was meant to set is unknown.
#[derive(Clone, Debug)]
pub struct Settings {
    user: Option<PathBuf>,
    homes: Option<Homes>,
    cwd: PathBuf,
}

impl Settings {
    /// The user's `ai.toml` in `homes`, under the nearest one at or above `cwd`, under that
    /// project's [private settings](Project::private) in `homes`.
    pub fn find(homes: &Homes, cwd: &Path) -> Settings {
        Settings::load(Some(&homes.settings()), Some(homes), cwd)
    }

    /// [`Settings::find`] with the user's file at `user` and the private settings under
    /// `homes`; without `homes`, no private settings.
    pub fn load(user: Option<&Path>, homes: Option<&Homes>, cwd: &Path) -> Settings {
        Settings {
            user: user.map(Path::to_path_buf),
            homes: homes.cloned(),
            cwd: cwd.to_path_buf(),
        }
    }

    /// `[thread]`.
    pub fn thread_table(&self) -> Result<thread::Table> {
        self.part("thread", thread::Table::over)
    }

    /// `[summariser]`. Only the user's own file may set `[summariser.keys]`: a project's
    /// settings never run commands.
    pub fn summariser(&self) -> Result<summariser::Config> {
        self.part_checked("summariser", summariser::Config::over, |s, c| {
            match (s.layer, c.keys_table()) {
                (Layer::Project | Layer::Local, Some(table)) => bail!(
                    "{}: {table} belongs in your own {}: a project's settings never run \
                     commands.",
                    pretty(&s.path),
                    self.user
                        .as_deref()
                        .map_or_else(|| format!("~/.ai/{FILE}"), pretty)
                ),
                _ => Ok(()),
            }
        })
    }

    /// `[threads.<name>]`, its paths absolute, except a relative `worktree` outside a project;
    /// `None` when no file has the table. Of the threads' tables, only this thread's are checked.
    pub fn thread(&self, name: &str) -> Result<Option<Thread>> {
        let (sources, home) = self.sources()?;
        let mut found: Option<Thread> = None;
        for s in &sources {
            let keys = s.de(Only {
                key: "threads",
                seed: Only {
                    key: name,
                    seed: PhantomData::<Keys>,
                },
            })?;
            if let Some(k) = keys.flatten() {
                let t = Thread {
                    instructions: k.instructions.iter().map(|p| s.dir.join(p)).collect(),
                    worktree: k.worktree,
                };
                found = Some(t.over(found.unwrap_or_default()));
            }
        }
        Ok(found.map(|t| match &home {
            Some(h) => t.under(h),
            None => t,
        }))
    }

    /// The threads' `reports-to`, each file's over those beneath it: a hierarchy with no cycle,
    /// each superior a thread with a table.
    pub fn hierarchy(&self) -> Result<Hierarchy> {
        let (sources, _) = self.sources()?;
        let mut ranks = BTreeMap::<String, Option<Vec<String>>>::new();
        for s in &sources {
            let threads: Option<BTreeMap<String, Rank>> = s.part("threads")?;
            for (name, r) in threads.unwrap_or_default() {
                let at = ranks.entry(name).or_default();
                if r.reports_to.is_some() {
                    *at = r.reports_to;
                }
            }
        }
        let h = Hierarchy {
            superiors: ranks
                .into_iter()
                .map(|(n, r)| (n, r.unwrap_or_default()))
                .collect(),
        };
        h.check()?;
        Ok(h)
    }

    /// Each place a file names thread `name`, lowest file first, then by line: its
    /// `[threads.<name>]` table, and every `reports-to` that names it. Only the threads' tables
    /// are read, and of them only that much, so a bad key elsewhere stops nothing.
    pub fn mentions(&self, name: &str) -> Result<Vec<Mention>> {
        let (sources, _) = self.sources()?;
        let mut out = Vec::new();
        for s in &sources {
            let threads: Option<BTreeMap<Spanned<String>, SpannedKeys>> = s.part("threads")?;
            let mut found = Vec::new();
            for (thread, keys) in threads.unwrap_or_default() {
                if thread.get_ref() == name {
                    found.push((thread.span().start, None));
                }
                let names_it = |v: &toml::Value| {
                    v.as_array()
                        .is_some_and(|a| a.iter().any(|n| n.as_str() == Some(name)))
                };
                if let Some(r) = keys.get("reports-to").filter(|r| names_it(r.get_ref())) {
                    found.push((r.span().start, Some(thread.into_inner())));
                }
            }
            found.sort();
            out.extend(found.into_iter().map(|(at, by)| Mention {
                path: s.path.clone(),
                line: s.text[..at].matches('\n').count() + 1,
                by,
            }));
        }
        Ok(out)
    }

    /// Table `key` of every file, each over those beneath it by `over`; `T::default()` when no
    /// file has the table. Only the files as a whole and that table are checked.
    pub(crate) fn part<T: DeserializeOwned + Default>(
        &self,
        key: &str,
        over: fn(T, T) -> T,
    ) -> Result<T> {
        self.part_checked(key, over, |_, _| Ok(()))
    }

    /// [`Settings::part`], each file's table first passing `check`.
    fn part_checked<T: DeserializeOwned + Default>(
        &self,
        key: &str,
        over: fn(T, T) -> T,
        check: impl Fn(&Source, &T) -> Result<()>,
    ) -> Result<T> {
        let (sources, _) = self.sources()?;
        sources.iter().try_fold(T::default(), |base, s| {
            Ok(match s.part(key)? {
                Some(t) => {
                    check(s, &t)?;
                    over(t, base)
                }
                None => base,
            })
        })
    }

    /// The files that exist, lowest first: the user's, the nearest project's, its private one;
    /// and the project's [`home`](project::home), if in one.
    fn sources(&self) -> Result<(Vec<Source>, Option<PathBuf>)> {
        let user = self.user.as_deref();
        let project = nearest(user, &self.cwd);
        let home = match project.as_deref().and_then(Path::parent) {
            Some(dir) => Some(project::home(dir)?),
            None => None,
        };
        let private = match (project.as_deref(), &self.homes) {
            (Some(p), Some(homes)) => match Project::at(p)? {
                Some(project) => {
                    let private = project.private(homes)?;
                    if private.is_none() {
                        warn_unconverted(&project, homes)?;
                    }
                    private
                }
                None => None,
            },
            _ => None,
        };
        if let (Some(h), Some(p)) = (&home, &private) {
            check_link(h, p)?;
        }
        let beside = |p: &Path| p.parent().unwrap_or(Path::new("")).to_path_buf();
        let sources = [
            user.map(|p| (p.to_path_buf(), beside(p), Layer::User)),
            project.map(|p| {
                let dir = beside(&p);
                (p, dir, Layer::Project)
            }),
            private.zip(home.clone()).map(|(p, h)| (p, h, Layer::Local)),
        ]
        .into_iter()
        .flatten()
        .filter_map(|(p, dir, layer)| Source::read(&p, dir, layer).transpose())
        .collect::<Result<Vec<_>>>()?;
        Ok((sources, home))
    }
}

/// Says once per process, on stderr, that the private settings ai 0.17 kept for `project` are
/// read by no command until the [converter](CONVERTER) moves them.
fn warn_unconverted(project: &Project, homes: &Homes) -> Result<()> {
    static TOLD: AtomicBool = AtomicBool::new(false);
    if let Some(old) = project.unconverted(homes)?
        && fs::metadata(old.join(FILE)).is_ok_and(|m| m.len() > 0)
        && !TOLD.swap(true, Ordering::Relaxed)
    {
        eprintln!(
            "This project's private settings in {} are not read until they are converted: run \
             `{CONVERTER} {}`.",
            pretty(&old.join(FILE)),
            pretty(&project.home)
        );
    }
    Ok(())
}

/// A thread's table as [`Settings::mentions`] reads it: each key, with where its value is.
type SpannedKeys = BTreeMap<String, Spanned<toml::Value>>;

/// A place a settings file names a thread, as [`Settings::mentions`] finds it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mention {
    pub path: PathBuf,
    /// Its line, from 1.
    pub line: usize,
    /// The thread whose `reports-to` names it; `None` for the thread's own table.
    pub by: Option<String>,
}

/// The threads' superiors, as `reports-to` sets them: a graph with no cycle, each superior a
/// thread with a table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hierarchy {
    /// Every thread with a table, and the threads it reports to.
    superiors: BTreeMap<String, Vec<String>>,
}

impl Hierarchy {
    /// The threads `name` reports to; none when no file sets its `reports-to`.
    pub fn superiors(&self, name: &str) -> &[String] {
        self.superiors.get(name).map_or(&[], Vec::as_slice)
    }

    /// The threads below thread `name`: those that report to it, and every thread below them,
    /// through any number of levels. These are the threads `name` may read besides its own; its
    /// superiors and siblings are never among them.
    pub fn below(&self, name: &str) -> BTreeSet<&str> {
        let mut found = BTreeSet::new();
        let mut next = vec![name];
        while let Some(boss) = next.pop() {
            for (n, s) in &self.superiors {
                if s.iter().any(|s| s == boss) && found.insert(n.as_str()) {
                    next.push(n);
                }
            }
        }
        found
    }

    /// Refuses a thread that reports to itself, to a thread no table defines, or, through others,
    /// to a thread below it.
    fn check(&self) -> Result<()> {
        for (n, superiors) in &self.superiors {
            for s in superiors {
                if s == n {
                    bail!("Thread {n} reports to itself. Take {n} out of its reports-to.");
                }
                if !self.superiors.contains_key(s) {
                    bail!(
                        "Thread {n} reports to {s}, which no [threads.{s}] table defines. Add the \
                         table to an {FILE}, or take {s} out of {n}'s reports-to."
                    );
                }
            }
        }
        let mut done = BTreeSet::new();
        for n in self.superiors.keys() {
            if let Some(cycle) = self.cycle_from(n, &mut Vec::new(), &mut done) {
                bail!(
                    "Threads report to each other in a cycle: {}. Take one name out of a \
                     reports-to.",
                    cycle.join(" -> ")
                );
            }
        }
        Ok(())
    }

    /// The first cycle of superiors reachable from `n`, its first thread repeated at its end, by a
    /// depth-first walk; `path` holds the threads walked to reach `n`, `done` those no cycle
    /// passes.
    fn cycle_from<'a>(
        &'a self,
        n: &'a str,
        path: &mut Vec<&'a str>,
        done: &mut BTreeSet<&'a str>,
    ) -> Option<Vec<&'a str>> {
        if done.contains(n) {
            return None;
        }
        if let Some(at) = path.iter().position(|p| *p == n) {
            let mut cycle = path[at..].to_vec();
            cycle.push(n);
            return Some(cycle);
        }
        path.push(n);
        for s in self.superiors(n) {
            if let Some(cycle) = self.cycle_from(s, path, done) {
                return Some(cycle);
            }
        }
        path.pop();
        done.insert(n);
        None
    }
}

/// Where a settings file sits, which decides whether it may hold `[project]`.
#[derive(Clone, Copy)]
enum Layer {
    User,
    Project,
    Local,
}
