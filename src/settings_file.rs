//! One settings file, `ai.toml`: where the user's and a project's sit, with the user's [`Homes`];
//! the tables each may hold; and reading one table of one file.

use std::{
    fmt, fs, io,
    marker::PhantomData,
    ops::Range,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, anyhow, bail};
use schematic::{ConfigError, ConfigLoader};
use serde::{
    Deserialize, Deserializer,
    de::{DeserializeOwned, DeserializeSeed, Error as _, IgnoredAny, MapAccess, Visitor},
};
use toml::Spanned;

use crate::{
    error::Located,
    file::{AtPath, pretty},
};

/// The settings file: the user's in `~/.ai`, a project's at or above where `ai` runs.
pub const FILE: &str = "ai.toml";

/// The variable that moves the user's [`Homes`]: set, `~/ai` and `~/.ai` are `ai` and `.ai` in
/// the directory it names, and the rest of the user's home stays where it is.
pub const HOME_VAR: &str = "AI_HOME";

/// The link in a project's top directory to its private settings, the `ai.toml` in the project's
/// folder of `~/ai`.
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

/// The nearest `ai.toml` at or above `cwd` that is not `user`, the user's own.
pub(crate) fn nearest(user: Option<&Path>, cwd: &Path) -> Option<PathBuf> {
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
    /// Its span is the table's header, or its first key where it has none.
    project: Option<Spanned<IgnoredAny>>,
    #[serde(rename = "thread")]
    _thread: Option<IgnoredAny>,
    #[serde(rename = "memory")]
    _memory: Option<IgnoredAny>,
    #[serde(rename = "summariser")]
    _summariser: Option<IgnoredAny>,
    #[serde(rename = "threads")]
    _threads: Option<IgnoredAny>,
    /// Its span is the table's header, or its first key where it has none.
    backup: Option<Spanned<IgnoredAny>>,
}

/// A whole number of 1 or more.
pub(crate) fn positive<'de, D: Deserializer<'de>>(d: D) -> Result<Option<usize>, D::Error> {
    match usize::deserialize(d)? {
        0 => Err(D::Error::custom("must be a positive whole number")),
        n => Ok(Some(n)),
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
pub(crate) struct Source {
    path: PathBuf,
    dir: PathBuf,
    layer: Layer,
    text: String,
}

impl Source {
    /// The `ai.toml` at `path`, `None` without the file. Refuses text that is not TOML, a table
    /// no part of the settings has, `[project]` outside a project's own file, and `[backup]`
    /// outside the user's own: each leaves every part of the file in doubt.
    pub(crate) fn read(path: &Path, dir: PathBuf, layer: Layer) -> Result<Option<Source>> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).at(path),
        };
        let tables: Tables =
            toml::from_str(&text).map_err(|e| Located::new(path, &text, e.span(), e.message()))?;
        let s = Source {
            path: path.to_path_buf(),
            dir,
            layer,
            text,
        };
        if let Some(project) = &tables.project {
            let wrong = match layer {
                Layer::User => Some(format!(
                    "[project] belongs in a project's {FILE}, not in your own."
                )),
                Layer::Local => Some(format!(
                    "[project] belongs in the project's {FILE}, not in its private one."
                )),
                Layer::Project => None,
            };
            if let Some(m) = wrong {
                return Err(s.mistake(project.span(), &m));
            }
        }
        if let Some(backup) = &tables.backup
            && !matches!(layer, Layer::User)
        {
            return Err(s.mistake(
                backup.span(),
                &format!(
                    "[backup] belongs in your own {FILE}, not in a project's: a project's \
                     settings never choose where backups go or what commands print their \
                     passwords."
                ),
            ));
        }
        Ok(Some(s))
    }

    /// `message` about the bytes `span` of the file, told at their place in it.
    pub(crate) fn mistake(&self, span: Range<usize>, message: &str) -> anyhow::Error {
        Located::new(&self.path, &self.text, Some(span), message).into()
    }

    /// What `seed` reads from the file; a bad key or value names the file.
    fn de<'a, S: DeserializeSeed<'a>>(&'a self, seed: S) -> Result<S::Value> {
        toml::Deserializer::parse(&self.text)
            .and_then(|d| seed.deserialize(d))
            .map_err(|e| anyhow!("{}: {e}", pretty(&self.path)))
    }

    /// Table `key`, `None` when the file has none.
    pub(crate) fn part<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        self.de(Only {
            key,
            seed: PhantomData,
        })
    }

    /// Key `key` of table `table`, `None` when the file has neither. Of the table, only that
    /// key is checked.
    pub(crate) fn entry<T: DeserializeOwned>(&self, table: &str, key: &str) -> Result<Option<T>> {
        let found = self.de(Only {
            key: table,
            seed: Only {
                key,
                seed: PhantomData,
            },
        })?;
        Ok(found.flatten())
    }

    /// Where the file is.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Its text.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    /// The folder its relative paths are from.
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    /// Where it sits.
    pub(crate) fn layer(&self) -> Layer {
        self.layer
    }

    /// The line of its text that byte `offset` falls on, from 1.
    pub(crate) fn line(&self, offset: usize) -> usize {
        self.text[..offset].matches('\n').count() + 1
    }
}

/// `e` as `ai` tells it: a key or value schematic refused, at its place in the file that holds
/// it, under the key's path through the tables.
pub(crate) fn located(e: ConfigError) -> anyhow::Error {
    match e {
        ConfigError::Parser {
            location, error, ..
        } => {
            let message = match error.path.as_str() {
                "." => error.message,
                key => format!("{key}: {}", error.message),
            };
            let span = error.span.map(|s| s.offset()..s.offset() + s.len());
            Located::new(Path::new(&location), error.content.inner(), span, &message).into()
        }
        e => e.into(),
    }
}

/// What `F`, a reading of one table of a whole file, reads from the one `ai.toml` at `file`,
/// which sits at `layer`; `F`'s defaults without the file. Only the file as a whole and `F`'s
/// table are checked: a bad key elsewhere in it stops nothing that reads this table.
pub(crate) fn file_config<F: schematic::Config>(file: &Path, layer: Layer) -> Result<F> {
    let dir = file.parent().unwrap_or(Path::new("")).to_path_buf();
    let mut loader = ConfigLoader::<F>::new();
    if let Some(s) = Source::read(file, dir, layer)? {
        loader.code(s.text(), s.path()).map_err(located)?;
    }
    Ok(loader.load().map_err(located)?.config)
}

/// Table `key` of the one `ai.toml` at `file`, which sits at `layer`; `None` without the file or
/// the table. Only the file as a whole and that table are checked: a bad key elsewhere in it
/// stops nothing that reads this table.
pub(crate) fn file_part<T: DeserializeOwned>(
    file: &Path,
    layer: Layer,
    key: &str,
) -> Result<Option<T>> {
    let dir = file.parent().unwrap_or(Path::new("")).to_path_buf();
    match Source::read(file, dir, layer)? {
        Some(s) => s.part(key),
        None => Ok(None),
    }
}

/// Where a settings file sits, which decides the tables and keys it may hold.
#[derive(Clone, Copy)]
pub(crate) enum Layer {
    /// The user's own, in `~/.ai`.
    User,
    /// A project's, the nearest at or above where `ai` runs.
    Project,
    /// The project's private settings, in its folder of `~/ai`.
    Local,
}
