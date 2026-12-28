//! The thread store: each project's threads in its folder of `~/ai`, the names of their files,
//! and this machine's locks and logs for them in `~/.ai`.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, Read as _, Seek as _, SeekFrom},
    ops::Range,
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context, Result, anyhow, bail};
use jiff::Timestamp;

use crate::{
    backup, error,
    file::{self, AtPath, human, pretty},
    jsonl,
    project::{PROJECTS, Project, read_id},
    repo,
    settings::Settings,
    settings_file::Homes,
    summariser::CALLS,
    text::word,
    thread::{
        model::{Item, Kind, SourceId, Transcript, Tree},
        record::{
            Agent, Binding, Event, Head, Key, Line, LineOp, Pointer, Row, State, Tag, Track,
            check_id, check_name, parent,
        },
        source::{self, Version},
    },
};

/// The thread store format this ai reads and writes, named by the `format` file of a project's
/// folder of `~/ai`.
pub const FORMAT: u32 = 7;
/// The directory of the thread store of format 6, which `ai convert` converts: in a project's
/// folder of `~/ai`, its threads and format; in `~/.ai`, this machine's files for each project's
/// threads, by the project's id.
pub const OLD_DIR: &str = "agents";
/// The directory of threads, one directory each, in a project's folder of `~/ai` and in this
/// machine's files for the project.
pub const THREADS: &str = "threads";
/// A thread's items.
pub const ITEMS: &str = "items.jsonl";
/// A thread's summary lines.
pub const LINES: &str = "lines.jsonl";
/// A thread's session [tracks](super::record::Track).
pub const SESSIONS: &str = "sessions.jsonl";
/// A thread's attachment [changes](super::record::Event).
pub const ATTACHMENTS: &str = "attachments.jsonl";
/// A thread's subagents.
pub const SUBAGENTS: &str = "subagents.jsonl";
/// A thread's directory of its subagents' items: `<harness>/<agent>.jsonl` each.
pub const SUBAGENT_ITEMS: &str = "subagents";
/// What a thread read of its sessions' files: [records](super::record::Pointer).
pub const SOURCES: &str = "sources.jsonl";
/// The lock every writer of a thread's files takes.
const WRITE_LOCK: &str = "write.lock";
/// The compactor's lock on a thread, and its log.
const COMPACT_LOCK: &str = "compact.lock";
const COMPACT_LOG: &str = "compact.log";

/// The items nothing follows, in order.
fn tips(heads: &[Head]) -> Vec<u64> {
    let mut tip = vec![true; heads.len()];
    for p in heads.iter().filter_map(|h| h.parent) {
        tip[p as usize] = false;
    }
    (0..heads.len() as u64)
        .filter(|&i| tip[i as usize])
        .collect()
}

/// The turns on the branch to `tip`, as `model::turns` counts them: one, plus one per item
/// below the root that opens a turn.
fn count_turns(heads: &[Head], opens: &[bool], tip: u64) -> usize {
    let mut n = 1;
    let mut at = tip as usize;
    while let Some(p) = heads[at].parent {
        n += usize::from(opens[at]);
        at = p as usize;
    }
    n
}

/// The dedupe key of an entry: its harness and entry id.
fn key(id: &SourceId) -> (String, String) {
    (id.harness.clone(), id.entry.clone())
}

/// What a sync or attach added to a thread.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Added {
    /// The new items of the main tree.
    pub items: Range<u64>,
    /// How many subagent items are new.
    pub agent_items: u64,
    /// A warning for each file of the session that no longer holds what the thread read of it:
    /// one that is gone, on every sync; one that no longer begins with it, on the sync that
    /// finds so.
    pub unheld: Vec<String>,
}

impl Added {
    pub fn is_empty(&self) -> bool {
        self.items.is_empty() && self.agent_items == 0
    }
}

/// The rows a sync or attach appends to a thread, as [`Snapshot::ingest`] computes them, and
/// what they add.
pub(super) struct Ingest {
    /// The records of the session's files, for `sources.jsonl`.
    pub sources: Vec<Pointer>,
    /// Each subagent's file of items, with the items it lacks.
    pub agent_items: Vec<(PathBuf, Vec<Row>)>,
    /// The main tree's new items, for `items.jsonl`.
    pub items: Vec<Row>,
    /// The subagents' new or changed records, for `subagents.jsonl`.
    pub agents: Vec<Agent>,
    pub added: Added,
}

/// A thread at a glance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThreadInfo {
    pub name: String,
    /// Its newest item: its harness, session and time.
    pub newest: Option<Head>,
    pub tips: Vec<u64>,
    /// The turns on its newest branch.
    pub turns: usize,
    /// Its sessions, each with the time of its newest item (else of its attaching), newest
    /// first.
    pub sessions: Vec<(Binding, Timestamp)>,
    /// Every version of its sessions' files that it read; the error if its source records
    /// can't be read, which leaves the rest of the thread listed.
    pub sources: Result<Vec<Version>, String>,
}

/// A state of a thread: the lengths of its item, line and session files then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    items: u64,
    lines: u64,
    sessions: u64,
}

/// This machine's files for the threads of the project with id `id`: `projects/<id>` in `~/.ai`.
pub fn local(homes: &Homes, id: &str) -> PathBuf {
    homes.machine.join(PROJECTS).join(id)
}

/// Refuses the threads of the project folder `folder` of `homes.repo`, whose id is `id`, while
/// the folder, or this machine's files for the project, are still as the store of format 6 kept
/// them, in [`OLD_DIR`]: a store started beside them would leave every thread there unread.
pub fn refuse_old(homes: &Homes, folder: &Path, id: Option<&str>) -> Result<()> {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let old = folder.join(OLD_DIR);
    if old.exists() {
        bail!(
            "The threads of project {name} are still in {}, where an earlier ai kept them; this \
             ai keeps them in {}. To move them there, run: ai convert",
            pretty(&old),
            pretty(&folder.join(THREADS))
        );
    }
    if let Some(id) = id {
        let old = homes.machine.join(OLD_DIR).join(id);
        if old.exists() {
            bail!(
                "This machine's files for the threads of project {name} are still in {}, where \
                 an earlier ai kept them; this ai keeps them in {}. To move them there, run: ai \
                 convert",
                pretty(&old),
                pretty(&local(homes, id))
            );
        }
    }
    Ok(())
}

/// The versions of every thread in `homes`' repository, by the thread's address: every thread of
/// every project's folder under `~/ai/projects/`. A thread whose records can't be read has the
/// error in their place. A project's threads still where [`refuse_old`] looks are refused, and so
/// are those of a project's folder whose name holds a dot ([`refuse_dotted`]).
pub fn everywhere(homes: &Homes) -> Result<Vec<(String, Result<Vec<Version>>)>> {
    let mut out = Vec::new();
    for (project, dir) in folders(&homes.repo.join(PROJECTS))? {
        let id = read_id(&dir)?;
        if id.is_some() {
            refuse_dotted(&dir)?;
        }
        refuse_old(homes, &dir, id.as_deref())?;
        for (name, thread) in folders(&dir.join(THREADS))? {
            if check_name(&name).is_err() {
                continue;
            }
            let address = format!("{project}.{name}");
            let file = thread.join(SOURCES);
            let versions = jsonl::read(&file).and_then(|bytes| source::decode(&address, &bytes));
            out.push((address, versions));
        }
    }
    Ok(out)
}

/// The folders in `dir`, by name; none if it doesn't exist.
fn folders(dir: &Path) -> Result<Vec<(String, PathBuf)>> {
    let entries = match fs::read_dir(dir) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).at(dir),
    };
    let mut out = BTreeMap::new();
    for e in entries {
        let e = e.at(dir)?;
        if e.file_type().at(&e.path())?.is_dir()
            && let Some(n) = e.file_name().to_str()
        {
            out.insert(n.to_owned(), e.path());
        }
    }
    Ok(out.into_iter().collect())
}

/// The project's folder and the thread's name in `address`, `<project>.<thread>` as
/// [`Store::address`] makes it: split at its first dot, since a project's name holds none, and a
/// child thread's name, `<thread>.<child>`, does.
pub fn split_address(address: &str) -> Result<(&str, &str)> {
    let Some((project, name)) = address.split_once('.') else {
        bail!("'{address}' is not a thread's address: <project>.<thread>.");
    };
    if !folder_name(project) {
        bail!(
            "'{address}' is not a thread's address: <project>.<thread>, the project's folder \
             named with letters, digits, '-' and '_'."
        );
    }
    Ok((project, check_name(name)?))
}

/// The id of the project whose folder of `~/ai/projects` in `homes` is named `folder`; `None`
/// when no folder of that name holds one.
pub(super) fn folder_id(homes: &Homes, folder: &str) -> Result<Option<String>> {
    if !folder_name(folder) {
        return Ok(None);
    }
    read_id(&homes.repo.join(PROJECTS).join(folder))
}

/// Whether `name` can name a project's folder in an address: letters, digits, `-` and `_`. No
/// dot, which ends the project's name in an address.
fn folder_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

/// Refuses the project folder `folder` of `~/ai/projects` while its name holds a dot, as an
/// earlier ai, whose project names could hold one, may have named it: no address can name it
/// now, so its threads are refused rather than passed over. `~/ai` refuses a commit by hand
/// without `--no-verify`, which the rename it asks for needs.
fn refuse_dotted(folder: &Path) -> Result<()> {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    if name.contains('.') {
        let repo = folder.parent().and_then(Path::parent).unwrap_or(folder);
        bail!(
            "The project's folder {} has a dot in its name, which a thread's address, \
             <project>.<thread>, keeps to end the project's name. Rename it in one commit, by \
             hand: git -C {repo} mv {PROJECTS}/{name} {PROJECTS}/{new} && git -C {repo} commit \
             --no-verify -m 'Rename project {name} to {new}'. ai finds the folder by its id. Then \
             run `ai init` in each checkout of the project, which links its private settings \
             there again.",
            pretty(folder),
            repo = pretty(repo),
            new = name.replace('.', "-")
        );
    }
    Ok(())
}

/// The threads of one project, shared by its checkouts: a directory of [threads](Thread) in the
/// project's [folder](Project::folder) of the user's repository `~/ai`, which `ai` commits, and
/// the store's format in the folder's `format`. The threads' locks and logs and the sessions'
/// locks are this machine's, in [`local`].
pub struct Store {
    /// The project as a checkout of it found it; `None` for a store opened by its folder's name
    /// ([`Store::named`]).
    project: Option<Project>,
    /// The project's id.
    id: String,
    homes: Homes,
    root: PathBuf,
    /// This machine's files for the project's threads.
    local: PathBuf,
    cwd: PathBuf,
}

impl Store {
    /// The threads of the project at or above `dir`, in `homes`; `None` outside a project. A
    /// store of another format, threads ai 0.17 kept and [`Project::unconverted`] finds, and
    /// threads still where [`refuse_old`] looks are refused.
    pub fn find_in(homes: &Homes, dir: &Path) -> Result<Option<Store>> {
        Project::find(homes, dir)?
            .map(|p| Store::of(p, homes, dir))
            .transpose()
    }

    /// [`Store::find_in`], else an error saying how to make the project.
    pub fn open_in(homes: &Homes, dir: &Path) -> Result<Store> {
        Store::of(Project::require(homes, dir)?, homes, dir)
    }

    /// Where the threads of `project` live: its [folder](Project::folder) of `homes.repo`.
    pub fn root(homes: &Homes, project: &Project) -> Result<PathBuf> {
        project.folder(homes)
    }

    fn of(project: Project, homes: &Homes, cwd: &Path) -> Result<Store> {
        project.refuse_unconverted(homes)?;
        let root = Store::root(homes, &project)?;
        refuse_dotted(&root)?;
        refuse_old(homes, &root, Some(&project.id))?;
        file::check_format(&root, FORMAT, "thread")?;
        Ok(Store {
            local: local(homes, &project.id),
            id: project.id.clone(),
            project: Some(project),
            homes: homes.clone(),
            root,
            cwd: cwd.to_path_buf(),
        })
    }

    /// The threads of the project whose folder of `~/ai/projects` in `homes` is named `folder`,
    /// opened without a checkout of the project, from `cwd`: what an address names, so a thread
    /// of any project can be reached from any directory. A folder that holds no project id, and
    /// a store that [`refuse_old`] or the format check refuses, are refused. Without a project
    /// folder `folder`, a project's folder whose name holds a dot and is `folder`, or `folder`, a
    /// dot and more, is the one meant, and is refused as [`refuse_dotted`] refuses it.
    pub fn named(homes: &Homes, folder: &str, cwd: &Path) -> Result<Store> {
        let projects = homes.repo.join(PROJECTS);
        let root = projects.join(folder);
        let Some(id) = folder_id(homes, folder)? else {
            for (name, dir) in folders(&projects)? {
                let meant = !folder.is_empty()
                    && (name == folder || name.starts_with(&format!("{folder}.")));
                if meant && name.contains('.') && read_id(&dir)?.is_some() {
                    refuse_dotted(&dir)?;
                }
            }
            bail!(
                "No project {folder} in {}. Run `ai init` in its checkout.",
                pretty(&projects)
            );
        };
        Store::in_folder(homes, root, id, cwd)
    }

    /// The threads of the project whose folder of `~/ai/projects` is `root` and whose id is `id`, as
    /// [`read_id`] reads it there, opened as [`Store::named`] opens it. The folder's name may be one no
    /// address can begin with, which a checkout of the project opens too; one that holds a dot is
    /// refused, as there.
    pub(crate) fn in_folder(homes: &Homes, root: PathBuf, id: String, cwd: &Path) -> Result<Store> {
        refuse_dotted(&root)?;
        refuse_old(homes, &root, Some(&id))?;
        file::check_format(&root, FORMAT, "thread")?;
        Ok(Store {
            local: local(homes, &id),
            id,
            project: None,
            homes: homes.clone(),
            root,
            cwd: cwd.to_path_buf(),
        })
    }

    /// The project's id.
    pub(super) fn id(&self) -> &str {
        &self.id
    }

    /// The project as a checkout of it found it; an error for a store opened by its folder's
    /// name, which has none.
    pub(super) fn project(&self) -> Result<&Project> {
        self.project.as_ref().with_context(|| {
            format!(
                "The threads of {} were opened by the folder's name, without a checkout of the \
                 project, which this needs.",
                pretty(&self.root)
            )
        })
    }

    /// Where it lives: the user's `~/ai` and this machine's `~/.ai`.
    pub fn homes(&self) -> &Homes {
        &self.homes
    }

    /// The directory it was found from.
    pub(super) fn cwd(&self) -> &Path {
        &self.cwd
    }

    /// What `ai.toml` sets where this store was found; for a store opened by its folder's name,
    /// what the user's and the project's private settings set ([`Settings::without_checkout`]).
    pub fn settings(&self) -> Settings {
        match self.project {
            Some(_) => Settings::find(&self.homes, &self.cwd),
            None => Settings::without_checkout(&self.homes, &self.root),
        }
    }

    /// The store's directory: the project's folder of `~/ai`.
    pub fn dir(&self) -> &Path {
        &self.root
    }

    pub(super) fn session_lock(&self, harness: &str, session: &str) -> Result<file::Lock> {
        check_id(harness, "harness")?;
        check_id(session, "session")?;
        let dir = self.local.join("sessions").join(harness);
        fs::create_dir_all(&dir).at(&dir)?;
        file::lock(&dir.join(format!("{session}.lock")))
    }

    /// The file of the lock [`Store::session_lock`] takes.
    #[cfg(test)]
    pub(super) fn session_file(&self, harness: &str, session: &str) -> PathBuf {
        let dir = self.local.join("sessions").join(harness);
        dir.join(format!("{session}.lock"))
    }

    /// The thread `session` is attached to: the one whose last change of the session's
    /// attachment attached it. An error if several did, which no command of ai records but a
    /// merge of `~/ai` can leave; detaching the session clears it.
    pub(super) fn owner(&self, harness: &str, session: &str) -> Result<Option<String>> {
        only_one(harness, session, self.owners(harness, session)?)
    }

    /// Every thread `session` is attached to, by name. The caller holds the session's lock,
    /// which a rename of its thread holds too, so a thread renamed away while this reads it
    /// holds no attachment of the session and is passed over.
    pub(super) fn owners(&self, harness: &str, session: &str) -> Result<Vec<String>> {
        let mut owners = Vec::new();
        for t in self.threads()? {
            match t.holds(harness, session) {
                Ok(true) => owners.push(t.name),
                Ok(false) => {}
                Err(_) if !t.exists()? => {}
                Err(e) => return Err(e),
            }
        }
        Ok(owners)
    }

    /// Thread `name`; it exists once it is created.
    pub fn thread(&self, name: &str) -> Result<Thread> {
        check_name(name)?;
        Ok(Thread {
            name: name.into(),
            dir: self.root.join(THREADS).join(name),
            local: self.local.join(THREADS).join(name),
        })
    }

    /// Thread `name`; an error if there is no such thread.
    pub fn existing(&self, name: &str) -> Result<Thread> {
        let t = self.thread(name)?;
        if !t.exists()? {
            bail!("No thread {name} in this project. Create it: ai thread new {name}");
        }
        Ok(t)
    }

    /// Thread `name`'s address, `<project>.<name>`: the name of the project's folder in `~/ai`,
    /// which every checkout and clone shares, a dot, then the thread's name. A project's name
    /// holds no dot, so an address splits at its first: `p.coding.pair` is child thread
    /// `coding.pair` of project `p`. An error if the folder's name holds a character an address
    /// can't.
    pub fn address(&self, name: &str) -> Result<String> {
        check_name(name)?;
        let folder = &self.root;
        let project = folder
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if !folder_name(project) {
            return Err(self.refuse_odd(folder));
        }
        Ok(format!("{project}.{name}"))
    }

    /// The refusal of the project's folder `folder`, whose name no address can begin with, which
    /// says how to rename it: by hand, as [`refuse_dotted`]'s does.
    fn refuse_odd(&self, folder: &Path) -> anyhow::Error {
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        let mut new: String = name
            .chars()
            .map(|c| match c.is_ascii_alphanumeric() || c == '_' {
                true => c,
                false => '-',
            })
            .collect();
        // mv would put the folder into one that is there.
        while folder.with_file_name(&new).exists() {
            new.push_str("-2");
        }
        let repo = pretty(&self.homes.repo);
        let (old, to) = (format!("{PROJECTS}/{name}"), format!("{PROJECTS}/{new}"));
        anyhow!(
            "The project's folder {} has a name a thread's address can't begin with: use letters, \
             digits, '-' and '_'. Rename it by hand. First bring {repo} up to date on every \
             computer that shares it: a thread added there later under the old name would not be \
             found. Then run the command that ends this, and `ai init` in each checkout of the \
             project, which links its private settings there again; ai finds the folder by its id. \
             The command: mv {repo}/{} {repo}/{to} && {}",
            pretty(folder),
            word(&old),
            repo::by_hand(
                &self.homes.repo,
                Path::new(&to),
                &[Path::new(&old)],
                &format!("Rename project {name} to {new}")
            )
        )
    }

    /// Stills thread `t`, and `beside` with it, a thread of this store or of `other`: takes their
    /// compactor locks, then the locks of the sessions attached to `t`, in this store and in
    /// `other`, then their writer locks; threads in the order of their directories, stores in
    /// the order of their ids. While they are held, no summariser, sync or attach of `t` is
    /// mid-write, and one that found `t` before fails at its next lock if `t` has moved.
    /// `waiting` hears the name of each compactor it waits for. An attach records its attachment
    /// under the writer's lock, so a session attached while this waited for that lock is seen,
    /// and its lock taken too.
    pub(super) fn still(
        &self,
        t: &Thread,
        beside: Option<&Thread>,
        other: Option<&Store>,
        waiting: impl Fn(&str),
    ) -> Result<Still> {
        let mut threads: Vec<&Thread> = std::iter::once(t).chain(beside).collect();
        threads.sort_by(|a, b| a.dir.cmp(&b.dir));
        let mut stores: Vec<&Store> = std::iter::once(self).chain(other).collect();
        stores.sort_by(|a, b| a.id.cmp(&b.id));
        let mut held = Vec::new();
        for t in &threads {
            let p = t.local_file(COMPACT_LOCK)?;
            held.push(match file::try_lock(&p)? {
                Some(l) => l,
                None => {
                    waiting(&t.name);
                    file::lock(&p)?
                }
            });
        }
        loop {
            let attached = t.attached()?;
            let mut locks = stores
                .iter()
                .flat_map(|store| attached.iter().map(|(h, s)| store.session_lock(h, s)))
                .collect::<Result<Vec<_>>>()?;
            for t in &threads {
                locks.push(file::lock(&t.local_file(WRITE_LOCK)?)?);
            }
            t.here()?;
            if t.attached()?.iter().all(|s| attached.contains(s)) {
                held.extend(locks);
                return Ok(Still {
                    attached,
                    _locks: held,
                });
            }
        }
    }

    /// Thread `t`'s path in `~/ai`.
    pub(super) fn path_in_repo(&self, t: &Thread) -> PathBuf {
        t.dir
            .strip_prefix(&self.homes.repo)
            .expect("a thread is in the user's repository")
            .to_path_buf()
    }

    /// Every thread, by name.
    pub fn threads(&self) -> Result<Vec<Thread>> {
        let dir = self.root.join(THREADS);
        let mut names = Vec::new();
        match fs::read_dir(&dir) {
            Ok(entries) => {
                for e in entries {
                    let e = e.at(&dir)?;
                    if let Some(n) = e.file_name().to_str().filter(|n| check_name(n).is_ok()) {
                        names.push(n.to_string());
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).at(&dir),
        }
        names.sort();
        names.iter().map(|n| self.thread(n)).collect()
    }

    /// The names of thread `name`'s child threads, `<name>.<child>`, in order; none for a child,
    /// which has none.
    pub fn children(&self, name: &str) -> Result<Vec<String>> {
        Ok(self
            .threads()?
            .into_iter()
            .filter(|t| parent(&t.name) == Some(name))
            .map(|t| t.name)
            .collect())
    }

    /// Every thread with its newest item, tips, turns and sessions; newest first.
    pub fn list(&self) -> Result<Vec<ThreadInfo>> {
        let mut list = self
            .threads()?
            .iter()
            .map(Thread::info)
            .collect::<Result<Vec<_>>>()?;
        list.sort_by_key(|t| std::cmp::Reverse(t.newest.as_ref().map(|h| h.ts)));
        Ok(list)
    }

    /// Whether `dir` shares this store: an existing directory of this project, in any checkout or
    /// clone of it.
    pub fn holds(&self, dir: &Path) -> bool {
        Project::find(&self.homes, dir).is_ok_and(|p| p.is_some_and(|p| p.id == self.id))
    }
}

/// The changes of attachment in `bytes`, thread `name`'s attachments file.
fn events(name: &str, bytes: &[u8]) -> Result<Vec<Event>> {
    jsonl::decode_all(bytes).map_err(|e| unreadable(name, "the attachments file", e))
}

/// What [`Store::still`] holds: the locks that keep a thread still, until dropped.
pub(super) struct Still {
    /// The sessions attached to the thread, by harness and session id.
    pub(super) attached: Vec<(String, String)>,
    _locks: Vec<file::Lock>,
}

/// One thread: a directory `threads/<name>` of the store; its locks and its compactor's log
/// are this machine's, in `local`.
pub struct Thread {
    name: String,
    dir: PathBuf,
    local: PathBuf,
}

impl Thread {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn exists(&self) -> Result<bool> {
        Ok(self.dir.is_dir())
    }

    /// Its directory, `threads/<name>` of the store.
    pub(super) fn dir(&self) -> &Path {
        &self.dir
    }

    /// This thread with its files at `dir` in place of its own, as a restore stages them; its
    /// locks and log stay this machine's.
    pub(super) fn staged(&self, dir: PathBuf) -> Thread {
        Thread {
            name: self.name.clone(),
            dir,
            local: self.local.clone(),
        }
    }

    /// The thread as it is now; empty if it does not exist. A record names only items appended
    /// before it, so the records are read first and the items last: the state is whole without
    /// the writer's lock. Files read from a thread renamed away meanwhile may be of two states,
    /// so a snapshot that read anything from a directory gone by its end is an error.
    pub fn snapshot(&self) -> Result<Snapshot> {
        let events = jsonl::read(&self.dir.join(ATTACHMENTS))?;
        let tracks = jsonl::read(&self.dir.join(SESSIONS))?;
        let sources = jsonl::read(&self.dir.join(SOURCES))?;
        let lines = jsonl::read(&self.dir.join(LINES))?;
        let agents = jsonl::read(&self.dir.join(SUBAGENTS))?;
        let s = Snapshot {
            name: self.name.clone(),
            dir: self.dir.clone(),
            items: jsonl::read(&self.dir.join(ITEMS))?,
            lines,
            tracks,
            sources,
            agents,
            events,
        };
        let read = [
            &s.items, &s.lines, &s.tracks, &s.sources, &s.agents, &s.events,
        ];
        if read.iter().any(|b| !b.is_empty()) {
            self.here()?;
        }
        Ok(s)
    }

    /// The thread at a glance, as [`Store::list`] lists it.
    pub fn info(&self) -> Result<ThreadInfo> {
        let snap = self.snapshot()?;
        let heads = snap.heads()?;
        let tips = tips(&heads);
        let turns = match tips.last() {
            Some(&tip) => count_turns(&heads, &snap.opens()?, tip),
            None => 0,
        };
        let mut sessions: Vec<(Binding, Timestamp)> = snap
            .bindings()?
            .into_iter()
            .map(|b| {
                let newest = b.tip.and_then(|t| heads.get(t as usize));
                let at = newest.map_or(b.attached, |h| h.ts);
                (b, at)
            })
            .collect();
        sessions.sort_by_key(|s| std::cmp::Reverse(s.1));
        Ok(ThreadInfo {
            name: self.name.clone(),
            tips,
            newest: heads.into_iter().last(),
            turns,
            sessions,
            sources: snap.versions().map_err(|e| error::line(&e)),
        })
    }

    /// An error once the thread's directory is gone: renamed or removed since this process
    /// found it.
    pub(super) fn here(&self) -> Result<()> {
        if !self.dir.is_dir() {
            bail!(
                "Thread {} was renamed or removed while this ran.",
                self.name
            );
        }
        Ok(())
    }

    /// `lock`, one of the thread's locks, taken once whoever held it let go; an error if the
    /// thread is gone by then. A rename holds the thread's locks, so a writer that found the
    /// thread before it moved fails here rather than remaking it at its old name.
    fn held(&self, lock: file::Lock) -> Result<file::Lock> {
        self.here()?;
        Ok(lock)
    }

    /// The writers' lock on this thread's files; an error if the thread is gone.
    pub(super) fn writer(&self) -> Result<file::Lock> {
        self.held(file::lock(&self.local_file(WRITE_LOCK)?)?)
    }

    /// The file of the lock [`Thread::writer`] takes.
    #[cfg(test)]
    pub(super) fn writer_file(&self) -> PathBuf {
        self.local.join(WRITE_LOCK)
    }

    /// The file `name` among this machine's files for the thread, their directory made.
    fn local_file(&self, name: &str) -> Result<PathBuf> {
        fs::create_dir_all(&self.local).at(&self.local)?;
        Ok(self.local.join(name))
    }

    /// The changes of the attachments of sessions to this thread, in order, read without the
    /// rest of the thread; an error if the thread went while this read them.
    fn events(&self) -> Result<Vec<Event>> {
        let bytes = jsonl::read(&self.dir.join(ATTACHMENTS))?;
        if !bytes.is_empty() {
            self.here()?;
        }
        events(&self.name, &bytes)
    }

    /// Whether `session` is attached here: whether its last change of attachment to this thread
    /// attached it.
    pub(super) fn holds(&self, harness: &str, session: &str) -> Result<bool> {
        let last =
            (self.events()?.into_iter()).rfind(|e| e.harness == harness && e.session == session);
        Ok(last.is_some_and(|e| e.state == State::Attached))
    }

    /// The sessions attached here, by harness and session id, in order: those whose last
    /// change of attachment to this thread attached them, as [`Store::owners`] finds them.
    pub(super) fn attached(&self) -> Result<Vec<(String, String)>> {
        let mut last = BTreeMap::new();
        for e in self.events()? {
            last.insert((e.harness, e.session), e.state);
        }
        Ok(last
            .into_iter()
            .filter(|(_, s)| *s == State::Attached)
            .map(|(k, _)| k)
            .collect())
    }

    /// The compactor's lock on this thread; `None` while another process holds it. An error if
    /// the thread is gone.
    pub fn try_lock(&self) -> Result<Option<file::Lock>> {
        file::try_lock(&self.local_file(COMPACT_LOCK)?)?
            .map(|l| self.held(l))
            .transpose()
    }

    /// The compactor's lock on this thread, waiting for it however long another process holds
    /// it. An error if the thread is gone.
    pub(super) fn lock(&self) -> Result<file::Lock> {
        self.held(file::lock(&self.local_file(COMPACT_LOCK)?)?)
    }

    /// The compactor's lock on this thread, waiting for it until `deadline`; `None` if another
    /// process still holds it then. An error if the thread is gone.
    pub(super) fn lock_before(&self, deadline: Instant) -> Result<Option<file::Lock>> {
        file::lock_before(&self.local_file(COMPACT_LOCK)?, deadline)?
            .map(|l| self.held(l))
            .transpose()
    }

    /// The compactor's log, beside its lock, on this machine.
    pub fn log_path(&self) -> PathBuf {
        self.local.join(COMPACT_LOG)
    }

    /// Where the compactor keeps its calls to the model: `threads/<name>/calls`.
    pub(super) fn calls_dir(&self) -> PathBuf {
        self.dir.join(CALLS)
    }
}

/// The one thread of `owners`, which `session` is attached to, if any; an error if they are several.
pub(super) fn only_one(
    harness: &str,
    session: &str,
    mut owners: Vec<String>,
) -> Result<Option<String>> {
    match owners.len() {
        0 | 1 => Ok(owners.pop()),
        _ => bail!(
            "Session {harness} {session} is attached to {}. Detach it, which detaches it \
             from each (ai thread detach --harness {harness} --session {session}), then \
             attach it to one.",
            owners.join(" and ")
        ),
    }
}

/// A thread as read at one moment: every read through it sees the same state.
pub struct Snapshot {
    name: String,
    dir: PathBuf,
    items: Vec<u8>,
    lines: Vec<u8>,
    tracks: Vec<u8>,
    sources: Vec<u8>,
    agents: Vec<u8>,
    events: Vec<u8>,
}

fn check_head(thread: &str, what: &str, i: u64, h: &Head) -> Result<()> {
    if h.seq != i || h.parent.is_some_and(|p| p >= i) {
        bail!(
            "Thread {thread}: {what} {i} is corrupt: it is numbered {} with parent {:?}.",
            h.seq,
            h.parent
        );
    }
    Ok(())
}

/// The error of record `what` of thread `thread` that decoding failed on with `e`: one that
/// holds a kind this ai does not know says so ([`unknown`]); any other is corrupt.
pub(super) fn unreadable(thread: &str, what: &str, e: anyhow::Error) -> anyhow::Error {
    let said = format!("{e:#}");
    let kind = said
        .split_once("unknown variant `")
        .and_then(|(_, rest)| rest.split_once('`'))
        .map(|(kind, _)| kind);
    match kind {
        Some(kind) => unknown(&format!("Thread {thread}: {what}"), &format!("'{kind}'")),
        None => e.context(format!("Thread {thread}: {what} is corrupt")),
    }
}

/// The error of record `what`, which holds `kind`, a kind this ai does not know: as a newer ai
/// writes, or as a corrupt record holds.
pub(super) fn unknown(what: &str, kind: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "{what} holds {kind}, which this ai does not know: a newer ai may have written it, or \
         the record is corrupt."
    )
}

/// The records of one item sequence from the one numbered `first` on, checked: positions are sequence
/// numbers, parents earlier.
fn decode_seq<T: serde::de::DeserializeOwned>(
    thread: &str,
    what: &str,
    first: u64,
    b: &[u8],
    head: impl Fn(&T) -> &Head,
) -> Result<Vec<T>> {
    (first..)
        .zip(jsonl::lines(b))
        .map(|(i, l)| {
            let r: T =
                jsonl::decode(l).map_err(|e| unreadable(thread, &format!("{what} {i}"), e))?;
            check_head(thread, what, i, head(&r))?;
            Ok(r)
        })
        .collect()
}

fn heads(thread: &str, what: &str, b: &[u8]) -> Result<Vec<Head>> {
    decode_seq(thread, what, 0, b, |h| h)
}

/// Items from the rows of one sequence: each parent's source id from its row.
fn items(thread: &str, what: &str, b: &[u8]) -> Result<Vec<Item>> {
    let rows: Vec<Row> = decode_seq(thread, what, 0, b, |r: &Row| &r.head)?;
    let ids: Vec<SourceId> = rows.iter().map(|r| r.head.source()).collect();
    Ok(rows
        .into_iter()
        .map(|r| Item {
            id: r.head.source(),
            parent: r.head.parent.map(|p| ids[p as usize].clone()),
            ts: r.head.ts,
            kind: r.kind,
            ends_turn: r.ends_turn,
        })
        .collect())
}

/// The file of one item sequence, and where each row of a run of it begins: for whoever reads an item by
/// itself, or those that were added, once its snapshot is gone.
#[derive(Debug, PartialEq)]
pub struct Rows {
    thread: String,
    /// What the sequence is called in an error.
    what: String,
    path: PathBuf,
    /// The number of the run's first row.
    first: u64,
    /// Where each row begins, and at the end where the last one ends.
    starts: Vec<u64>,
}

/// An item that was added to a sequence.
pub struct Later {
    pub seq: u64,
    /// The number of the item that it follows. The item itself has no parent here.
    pub parent: Option<u64>,
    pub item: Item,
}

impl Rows {
    /// The rows of `b`, all that was read from `path`.
    fn new(thread: &str, what: &str, path: PathBuf, b: &[u8]) -> Rows {
        let none = Rows {
            thread: thread.into(),
            what: what.into(),
            path,
            first: 0,
            starts: vec![0],
        };
        none.next(b)
    }

    /// The rows of `b`, which the file has after these.
    fn next(&self, b: &[u8]) -> Rows {
        let start = self.end();
        let ends = memchr::memchr_iter(b'\n', b).map(|i| start + i as u64 + 1);
        Rows {
            thread: self.thread.clone(),
            what: self.what.clone(),
            path: self.path.clone(),
            first: self.first + self.starts.len() as u64 - 1,
            starts: std::iter::once(start).chain(ends).collect(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Where the last of these rows ends in the file.
    fn end(&self) -> u64 {
        self.starts.last().copied().unwrap_or_default()
    }

    /// The items that the file has after these, and where each of them is. The rest of the file is not read,
    /// so the caller sees to it that it is still the file that these are from.
    pub fn later(&self) -> Result<(Vec<Later>, Rows)> {
        let mut file = fs::File::open(&self.path).at(&self.path)?;
        file.seek(SeekFrom::Start(self.end())).at(&self.path)?;
        let mut b = Vec::new();
        file.read_to_end(&mut b).at(&self.path)?;
        b.truncate(jsonl::complete(&b));
        let next = self.next(&b);
        let rows: Vec<Row> =
            decode_seq(&self.thread, &self.what, next.first, &b, |r: &Row| &r.head)?;
        let items = rows.into_iter().map(|r| Later {
            seq: r.head.seq,
            parent: r.head.parent,
            item: Item {
                id: r.head.source(),
                parent: None,
                ts: r.head.ts,
                kind: r.kind,
                ends_turn: r.ends_turn,
            },
        });
        Ok((items.collect(), next))
    }

    /// Item `seq` as the file has it now: whose it is, and what it says. Rows are only added, but a restore
    /// can put another file in the place of this one, so the caller sees by the id whether it is the item it
    /// was.
    pub fn read(&self, seq: u64) -> Result<(SourceId, Kind)> {
        let what = format!("{} {seq}", self.what);
        let start = |i: u64| self.starts.get(i as usize).copied();
        let place = seq.checked_sub(self.first);
        let Some((start, end)) = place.and_then(|i| start(i).zip(start(i + 1))) else {
            bail!("No {what}.");
        };
        let mut line = vec![0; (end - start) as usize];
        let mut file = fs::File::open(&self.path).at(&self.path)?;
        file.seek(SeekFrom::Start(start)).at(&self.path)?;
        file.read_exact(&mut line).at(&self.path)?;
        let row: Row = jsonl::decode(&line).map_err(|e| unreadable(&self.thread, &what, e))?;
        Ok((row.head.source(), row.kind))
    }
}

impl Snapshot {
    /// The state this snapshot reads.
    pub fn mark(&self) -> Mark {
        Mark {
            items: self.items.len() as u64,
            lines: self.lines.len() as u64,
            sessions: self.tracks.len() as u64,
        }
    }

    /// How many items the main tree holds.
    pub fn len(&self) -> Result<u64> {
        Ok(jsonl::count(&self.items))
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.items.is_empty())
    }

    /// The item a new session's branch hangs on: the newest; `None` while there is none.
    pub fn graft(&self) -> Result<Option<u64>> {
        Ok(self.len()?.checked_sub(1))
    }

    /// The heads of the main tree's items, in order: position is sequence number.
    pub fn heads(&self) -> Result<Vec<Head>> {
        heads(&self.name, "item", &self.items)
    }

    /// The items of the main tree, in order: position is sequence number.
    pub fn items(&self) -> Result<Vec<Item>> {
        items(&self.name, "item", &self.items)
    }

    /// Where each item of the main tree is in its file.
    pub fn rows(&self) -> Rows {
        Rows::new(&self.name, "item", self.dir.join(ITEMS), &self.items)
    }

    /// Whether each item of the main tree opens a turn, from its kind tag alone.
    fn opens(&self) -> Result<Vec<bool>> {
        jsonl::lines(&self.items)
            .enumerate()
            .map(|(i, l)| {
                let t: Tag = jsonl::decode(l)
                    .map_err(|e| unreadable(&self.name, &format!("item {i}"), e))?;
                Ok(t.opens())
            })
            .collect()
    }

    /// Item `seq` of the main tree.
    pub fn item(&self, seq: u64) -> Result<Item> {
        let row = |seq: u64| -> Result<Row> {
            let line = jsonl::lines(&self.items)
                .nth(seq as usize)
                .with_context(|| format!("No item {seq}."))?;
            let row: Row = jsonl::decode(line)
                .map_err(|e| unreadable(&self.name, &format!("item {seq}"), e))?;
            check_head(&self.name, "item", seq, &row.head)?;
            Ok(row)
        };
        let r = row(seq)?;
        let parent = r
            .head
            .parent
            .map(|p| row(p).map(|p| p.head.source()))
            .transpose()?;
        Ok(Item {
            id: r.head.source(),
            parent,
            ts: r.head.ts,
            kind: r.kind,
            ends_turn: r.ends_turn,
        })
    }

    /// The main tree: positions are sequence numbers.
    pub fn tree(&self) -> Result<Tree> {
        Ok(Tree::new(self.items()?))
    }

    /// The items of the main tree nothing follows, in order: the last is the newest item.
    pub fn tips(&self) -> Result<Vec<u64>> {
        Ok(tips(&self.heads()?))
    }

    /// The newest branch record of each session, by harness and session id; tips and grafts
    /// are checked against the items.
    fn tracks(&self) -> Result<BTreeMap<(String, String), Track>> {
        let n = self.len()?;
        let mut out = BTreeMap::new();
        for (i, l) in jsonl::lines(&self.tracks).enumerate() {
            let t: Track = jsonl::decode(l).with_context(|| {
                format!("Thread {}: session record {} is corrupt", self.name, i + 1)
            })?;
            for (what, seq) in [("tip", t.tip), ("graft", t.graft)] {
                if let Some(seq) = seq.filter(|&s| s >= n) {
                    bail!(
                        "Thread {}: session record {} is corrupt: {} {} has {what} {seq}, beyond its {n} items.",
                        self.name,
                        i + 1,
                        t.harness,
                        t.session
                    );
                }
            }
            out.insert((t.harness.clone(), t.session.clone()), t);
        }
        Ok(out)
    }

    /// Session `session`'s branch record in this thread, attached or not.
    pub(super) fn track(&self, harness: &str, session: &str) -> Result<Option<Track>> {
        Ok(self.tracks()?.remove(&(harness.into(), session.into())))
    }

    /// The changes of the attachments of sessions to this thread, in order.
    pub(super) fn events(&self) -> Result<Vec<Event>> {
        events(&self.name, &self.events)
    }

    /// The binding of `t`, from its session's attachment changes `events`: when it was last
    /// attached here, and detached if a change followed, with its transcript's path. `None`
    /// until an attachment to this thread is recorded.
    fn bind(&self, t: Track, events: &[&Event]) -> Result<Option<Binding>> {
        let Some(i) = events.iter().rposition(|e| e.state == State::Attached) else {
            return Ok(None);
        };
        Ok(Some(Binding {
            attached: events[i].at,
            detached: events.get(i + 1).map(|e| e.at),
            harness: t.harness,
            session: t.session,
            transcript: t.transcript,
            config: t.config,
            graft: t.graft,
            tip: t.tip,
        }))
    }

    /// Every session bound to this thread, attached or not, by harness and session id.
    pub fn bindings(&self) -> Result<Vec<Binding>> {
        let events = self.events()?;
        let mut by: HashMap<(&str, &str), Vec<&Event>> = HashMap::new();
        for e in &events {
            by.entry((&e.harness, &e.session)).or_default().push(e);
        }
        let mut out = Vec::new();
        for t in self.tracks()?.into_values() {
            let Some(events) = by.get(&(t.harness.as_str(), t.session.as_str())).cloned() else {
                continue;
            };
            out.extend(self.bind(t, &events)?);
        }
        Ok(out)
    }

    pub fn binding(&self, harness: &str, session: &str) -> Result<Option<Binding>> {
        let Some(t) = self.track(harness, session)? else {
            return Ok(None);
        };
        let events = self.events()?;
        let mine: Vec<&Event> = events
            .iter()
            .filter(|e| e.harness == harness && e.session == session)
            .collect();
        self.bind(t, &mine)
    }

    /// The newest tip of a session: the item of its transcript's newest entry.
    pub fn tip(&self, harness: &str, session: &str) -> Result<Option<u64>> {
        Ok(self.binding(harness, session)?.and_then(|b| b.tip))
    }

    /// Every subagent, by harness and agent id, as its newest record holds it.
    pub fn agents(&self) -> Result<Vec<Agent>> {
        let n = self.len()?;
        let mut out: BTreeMap<(String, String), Agent> = BTreeMap::new();
        for (i, l) in jsonl::lines(&self.agents).enumerate() {
            let a: Agent = jsonl::decode(l).with_context(|| {
                format!("Thread {}: agent record {} is corrupt", self.name, i + 1)
            })?;
            check_id(&a.harness, "harness")?;
            check_id(&a.agent, "agent")?;
            if let Some(call) = a.call.filter(|&c| c >= n) {
                bail!(
                    "Thread {}: agent record {} is corrupt: agent {} has call {call}, beyond its {n} items.",
                    self.name,
                    i + 1,
                    a.agent
                );
            }
            out.insert((a.harness.clone(), a.agent.clone()), a);
        }
        Ok(out.into_values().collect())
    }

    pub fn agent(&self, harness: &str, agent: &str) -> Result<Option<Agent>> {
        Ok(self
            .agents()?
            .into_iter()
            .find(|a| a.harness == harness && a.agent == agent))
    }

    fn agent_path(&self, harness: &str, agent: &str) -> Result<PathBuf> {
        let (h, a) = (check_id(harness, "harness")?, check_id(agent, "agent")?);
        Ok(self
            .dir
            .join(SUBAGENT_ITEMS)
            .join(h)
            .join(format!("{a}.jsonl")))
    }

    /// A subagent's items, in order; its roots follow its [`Agent::call`].
    pub fn agent_items(&self, harness: &str, agent: &str) -> Result<Vec<Item>> {
        Ok(self.agent_items_and_rows(harness, agent)?.0)
    }

    /// The same, and where each of them is in its file.
    pub fn agent_items_and_rows(&self, harness: &str, agent: &str) -> Result<(Vec<Item>, Rows)> {
        let path = self.agent_path(harness, agent)?;
        let b = jsonl::read(&path)?;
        let what = format!("agent {agent} item");
        let items = items(&self.name, &what, &b)?;
        Ok((items, Rows::new(&self.name, &what, path, &b)))
    }

    pub fn line(&self, key: Key) -> Result<Option<Line>> {
        Ok(self.all_lines()?.remove(&key))
    }

    /// Every line, by key.
    pub fn all_lines(&self) -> Result<BTreeMap<Key, Line>> {
        let n = self.len()?;
        let mut out = BTreeMap::new();
        for (i, l) in jsonl::lines(&self.lines).enumerate() {
            let op: LineOp = jsonl::decode(l)
                .map_err(|e| unreadable(&self.name, &format!("line record {}", i + 1), e))?;
            match op {
                LineOp::Put { key, line } => {
                    if key.last >= n {
                        bail!(
                            "Thread {}: line record {} is corrupt: line {key} is beyond its {n} items.",
                            self.name,
                            i + 1
                        );
                    }
                    out.entry(key).or_insert(line);
                }
                LineOp::Drop { keys } => {
                    for k in keys {
                        out.remove(&k);
                    }
                }
                LineOp::Clear => out.clear(),
            }
        }
        Ok(out)
    }

    /// Every line of `level`, by the last item it covers.
    pub fn lines(&self, level: u32) -> Result<Vec<(u64, Line)>> {
        Ok(self
            .all_lines()?
            .into_iter()
            .filter(|(k, _)| k.level == level)
            .map(|(k, l)| (k.last, l))
            .collect())
    }

    /// Every version of the session files this thread read, in the order each began.
    pub fn versions(&self) -> Result<Vec<Version>> {
        source::decode(&self.name, &self.sources)
    }

    /// The records of `t`'s files this thread lacks, for session `b` on this machine: a file
    /// that grew is recorded at its new length, and one that no longer begins with what the
    /// thread read begins a new version. Then a warning for each file that no longer holds
    /// what the thread read of it: one that no longer begins with it, unless the harness
    /// rewrites it by design, and one that is gone.
    fn point(&self, b: &Track, t: &Transcript) -> Result<(Vec<Pointer>, Vec<String>)> {
        const CHECK: &str = "`ai thread backup` tells whether the backup holds them";
        let host = backup::host()?;
        let at = Timestamp::now();
        let mine: Vec<Version> = self
            .versions()?
            .into_iter()
            .filter(|v| v.harness == b.harness && v.session == b.session && v.read.host == host)
            .collect();
        let live: BTreeMap<PathBuf, (&[u8], bool)> = t
            .files
            .iter()
            .map(|(rel, bytes)| {
                let rewritten = t.rewritten.contains(rel);
                (t.dir.join(rel), (bytes.as_slice(), rewritten))
            })
            .collect();
        let mut out = Vec::new();
        let mut unheld = Vec::new();
        for (path, (bytes, rewritten)) in &live {
            let newest = mine.iter().rfind(|v| v.read.path == *path);
            let (begins, sha256) = source::hashes(bytes, newest.map(|v| &v.read));
            let len = bytes.len() as u64;
            let from = match newest {
                Some(v) if begins && v.read.len == len => continue,
                Some(v) if begins => v.read.len,
                Some(_) if *rewritten => 0,
                Some(v) => {
                    unheld.push(format!(
                        "Thread {}: {} no longer begins with the {} this thread read of it. \
                         {CHECK}.",
                        self.name,
                        pretty(path),
                        human(v.read.len)
                    ));
                    0
                }
                None => 0,
            };
            out.push(Pointer {
                harness: b.harness.clone(),
                session: b.session.clone(),
                host: host.clone(),
                path: path.clone(),
                from,
                len,
                sha256,
                at,
            });
        }
        let gone: BTreeMap<&Path, &Version> = mine
            .iter()
            .filter(|v| v.read.len > 0 && !live.contains_key(&v.read.path))
            .map(|v| (v.read.path.as_path(), v))
            .collect();
        for (path, v) in gone {
            unheld.push(format!(
                "Thread {}: {} is gone; this thread read {} of it. {CHECK}.",
                self.name,
                pretty(path),
                human(v.read.len)
            ));
        }
        Ok((out, unheld))
    }

    /// The rows that add the items of `t` this thread lacks, for session `b`, and record its
    /// files: a root hangs on `b.graft`, `b.tip` moves to its newest entry. Entries are known by
    /// harness and entry id, and each tree takes its transcript's items in order ([`Append::take`]).
    /// The caller holds the thread's writer lock and read this snapshot under it.
    pub(super) fn ingest(&self, b: &mut Track, t: &Transcript) -> Result<Ingest> {
        check_id(&b.harness, "harness")?;
        check_id(&b.session, "session")?;
        let (sources, unheld) = self.point(b, t)?;
        let mut main = Append::new(self.heads()?);
        let first = main.len();
        main.take(&t.items, b.graft);
        if let Some(last) = t.items.last() {
            b.tip = main.seq(&last.id);
        }
        let mut agents = self.agents()?;
        let mut records = Vec::new();
        let mut agent_items = Vec::new();
        let mut n = 0;
        for sub in &t.agents {
            let call = sub
                .call
                .as_deref()
                .and_then(|c| {
                    t.items
                        .iter()
                        .find(|i| matches!(&i.kind, Kind::ToolCall { id, .. } if id == c))
                })
                .and_then(|i| main.seq(&i.id));
            let path = self.agent_path(&b.harness, &sub.agent)?;
            let what = format!("agent {} item", sub.agent);
            let mut items = Append::new(heads(&self.name, &what, &jsonl::read(&path)?)?);
            items.take(&sub.items, None);
            n += items.rows.len() as u64;
            if !items.rows.is_empty() {
                agent_items.push((path, items.rows));
            }
            let i = agents
                .iter()
                .position(|a| a.harness == b.harness && a.agent == sub.agent);
            let agent = Agent {
                harness: b.harness.clone(),
                agent: sub.agent.clone(),
                agent_type: sub.agent_type.clone(),
                description: sub.description.clone(),
                call: call.or_else(|| i.and_then(|i| agents[i].call)),
            };
            if i.map(|i| &agents[i]) != Some(&agent) {
                match i {
                    Some(i) => agents[i] = agent.clone(),
                    None => agents.push(agent.clone()),
                }
                records.push(agent);
            }
        }
        Ok(Ingest {
            added: Added {
                items: first..main.len(),
                agent_items: n,
                unheld,
            },
            sources,
            agent_items,
            items: main.rows,
            agents: records,
        })
    }
}

/// New rows of one item sequence (the main tree's, or a subagent's).
struct Append {
    held: u64,
    keys: HashMap<(String, String), u64>,
    rows: Vec<Row>,
}

impl Append {
    fn new(heads: Vec<Head>) -> Append {
        Append {
            held: heads.len() as u64,
            keys: heads
                .into_iter()
                .map(|h| ((h.harness, h.entry), h.seq))
                .collect(),
            rows: Vec::new(),
        }
    }

    fn len(&self) -> u64 {
        self.held + self.rows.len() as u64
    }

    /// Adds the items of a transcript, `items`, that come after the last one the sequence holds,
    /// each on its parent, else on `graft`. An item before one it holds is left out: an older
    /// reader dropped it, and added now it would hang off the branch as the newest item.
    fn take(&mut self, items: &[Item], graft: Option<u64>) {
        let held = items.iter().rposition(|i| self.seq(&i.id).is_some());
        for item in &items[held.map_or(0, |h| h + 1)..] {
            if self.seq(&item.id).is_none() {
                let parent = item.parent.as_ref().and_then(|p| self.seq(p));
                self.push(item, parent.or(graft));
            }
        }
    }

    /// The number of the item from `id`'s entry, if the sequence holds it.
    fn seq(&self, id: &SourceId) -> Option<u64> {
        self.keys.get(&key(id)).copied()
    }

    fn push(&mut self, item: &Item, parent: Option<u64>) {
        let seq = self.len();
        self.rows.push(Row {
            head: Head {
                seq,
                parent,
                harness: item.id.harness.clone(),
                session: item.id.session.clone(),
                entry: item.id.entry.clone(),
                ts: item.ts,
            },
            kind: item.kind.clone(),
            ends_turn: item.ends_turn,
        });
        self.keys.insert(key(&item.id), seq);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, thread, time::Duration};

    use crate::{
        repo,
        summariser::Who,
        thread::{
            model::turns,
            record::LineKind,
            testing::{
                create, homes, init, init_beside, mv, open, remove, rename, restore, waiting_for,
            },
            write::{Attach, Commit, DropLines, PutLines, When, commit_asked},
        },
    };

    #[test]
    fn turn_counts_match_the_tree() {
        // (parent, opens): a root that does not open, two branches, a second root that opens.
        let spec = [
            (None, false),
            (Some(0), true),
            (Some(1), false),
            (Some(2), true),
            (Some(0), true),
            (Some(4), false),
            (None, true),
        ];
        let heads: Vec<Head> = (0..)
            .zip(spec)
            .map(|(seq, (parent, _))| Head {
                seq,
                parent,
                harness: "test".into(),
                session: "s".into(),
                entry: seq.to_string(),
                ts: Timestamp::UNIX_EPOCH,
            })
            .collect();
        let opens: Vec<bool> = spec.iter().map(|s| s.1).collect();
        let tree = Tree::new(
            heads
                .iter()
                .zip(&opens)
                .map(|(h, &o)| Item {
                    id: h.source(),
                    parent: h.parent.map(|p| heads[p as usize].source()),
                    ts: h.ts,
                    kind: if o {
                        Kind::User(String::new())
                    } else {
                        Kind::Text(String::new())
                    },
                    ends_turn: false,
                })
                .collect(),
        );
        for tip in tips(&heads) {
            assert_eq!(
                count_turns(&heads, &opens, tip),
                turns(&tree.path(tip as usize)).len(),
                "tip {tip}"
            );
        }
    }

    /// Attaches session `session` to `name` with the plain fixture as its transcript.
    fn attach(s: &Store, dir: &Path, name: &str, session: &str) -> PathBuf {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude/plain.jsonl");
        let p = dir.join(format!("{session}.jsonl"));
        fs::copy(fixture, &p).unwrap();
        Attach {
            thread: name.into(),
            harness: "claude".into(),
            session: session.into(),
            transcript: Some(p.clone()),
        }
        .apply(s)
        .unwrap();
        p
    }

    fn names(s: &Store) -> Vec<String> {
        s.threads()
            .unwrap()
            .iter()
            .map(|t| t.name.clone())
            .collect()
    }

    fn err<T>(r: Result<T>) -> String {
        r.err().expect("an error").to_string()
    }

    fn quiet(t: &str) {
        panic!("waited for {t}'s compactor");
    }

    /// An event attaching `session` to `t`, written as attaching does, under its lock.
    fn attach_event(t: &Thread, session: &str) {
        let e = Event {
            harness: "claude".into(),
            session: session.into(),
            at: Timestamp::now(),
            state: State::Attached,
        };
        jsonl::append(&t.dir.join(ATTACHMENTS), &[e]).unwrap();
    }

    /// The name of `s`'s folder in `~/ai/projects`.
    fn folder(s: &Store) -> &str {
        s.dir().file_name().unwrap().to_str().unwrap()
    }

    #[test]
    fn named_opens_a_project_by_its_folder_without_a_checkout() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let b = init_beside(dir.path(), "b", &["main", "other"]);
        let elsewhere = tempfile::TempDir::new().unwrap();

        let named = Store::named(&homes(dir.path()), "b", elsewhere.path()).unwrap();
        assert_eq!(named.dir(), b.dir());
        assert_eq!(names(&named), ["main", "other"]);
        assert_eq!(named.address("main").unwrap(), "b.main");
        assert!(named.holds(&dir.path().join("b")));
        assert!(!named.holds(dir.path()));
        assert!(
            err(named.project()).ends_with("without a checkout of the project, which this needs.")
        );
        assert_eq!(
            named.thread("main").unwrap().local,
            b.thread("main").unwrap().local
        );

        let named = Store::named(&homes(dir.path()), folder(&s), elsewhere.path()).unwrap();
        assert_eq!(names(&named), ["dev"]);
        assert_eq!(
            named.thread("dev").unwrap().local,
            s.thread("dev").unwrap().local
        );
    }

    #[test]
    fn named_refuses_a_folder_without_a_project_and_a_store_it_cannot_read() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let homes = homes(dir.path());
        let projects = homes.repo.join(PROJECTS);
        let no = |f: &str| {
            format!(
                "No project {f} in {}. Run `ai init` in its checkout.",
                pretty(&projects)
            )
        };
        fs::create_dir(projects.join("bare")).unwrap();
        for f in ["nope", "bare", "", ".", "..", "../ai", "a b"] {
            assert_eq!(err(Store::named(&homes, f, dir.path())), no(f), "{f}");
        }

        fs::create_dir(s.dir().join(OLD_DIR)).unwrap();
        assert!(
            err(Store::named(&homes, folder(&s), dir.path()))
                .starts_with("The threads of project ")
        );
        fs::remove_dir(s.dir().join(OLD_DIR)).unwrap();
        fs::write(s.dir().join("format"), "99\n").unwrap();
        assert_eq!(
            err(Store::named(&homes, folder(&s), dir.path())),
            "This thread store is format 99; this ai reads up to 7. Upgrade ai."
        );
    }

    #[test]
    fn an_address_splits_at_its_first_dot() {
        assert_eq!(split_address("proofs.main").unwrap(), ("proofs", "main"));
        assert_eq!(split_address("a-b_c.dev_2").unwrap(), ("a-b_c", "dev_2"));
        assert_eq!(
            split_address("p.coding.pair").unwrap(),
            ("p", "coding.pair")
        );
        assert_eq!(
            err(split_address("main")),
            "'main' is not a thread's address: <project>.<thread>."
        );
        for bad in [".main", "a b.main", "..main"] {
            assert!(
                err(split_address(bad)).starts_with(&format!("'{bad}' is not a thread's address")),
                "{bad}"
            );
        }
        for (bad, name) in [
            ("proofs.", ""),
            ("a.b.c.d", "b.c.d"),
            ("p.coding.", "coding."),
        ] {
            assert_eq!(
                err(split_address(bad)),
                format!(
                    "'{name}' is not a thread name: letters, digits, '-' and '_'; \
                     <thread>.<child> for a child thread."
                )
            );
        }
    }

    #[test]
    fn rename_moves_the_thread_with_its_sessions_and_log() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev", "other"]);
        attach(&s, dir.path(), "dev", "s-1");
        let dev = s.thread("dev").unwrap();
        fs::write(dev.log_path(), "dev's log\n").unwrap();
        let items = dev.snapshot().unwrap().items().unwrap();

        let t = rename("dev", "reviewer").apply(&s, quiet).unwrap();
        assert_eq!(t.name(), "reviewer");
        assert_eq!(names(&s), ["other", "reviewer"]);
        assert!(!dev.exists().unwrap());
        assert_eq!(t.snapshot().unwrap().items().unwrap(), items);
        let (owner, b) = s.attached("claude", "s-1").unwrap().unwrap();
        assert_eq!(owner.name(), "reviewer");
        assert!(b.is_attached());
        assert_eq!(fs::read_to_string(t.log_path()).unwrap(), "dev's log\n");
        assert!(!dev.log_path().exists());
    }

    #[test]
    fn rename_refuses_a_missing_thread_a_taken_name_and_a_bad_one() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev", "two"]);
        assert_eq!(
            err(rename("nope", "x").apply(&s, quiet)),
            "No thread nope in this project. Create it: ai thread new nope"
        );
        assert_eq!(
            err(rename("dev", "dev").apply(&s, quiet)),
            "Thread dev is already called dev."
        );
        assert_eq!(
            err(rename("dev", "two").apply(&s, quiet)),
            "Thread two already exists in this project."
        );
        assert_eq!(
            err(rename("dev", "a b").apply(&s, quiet)),
            "'a b' is not a thread name: letters, digits, '-' and '_'; <thread>.<child> for a child thread."
        );
        assert_eq!(names(&s), ["dev", "two"]);
    }

    #[test]
    fn rename_never_replaces_a_thread_made_after_its_check() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let compacting = s.thread("dev").unwrap().lock().unwrap();
        let (heard, waited) = mpsc::channel();
        let path = dir.path().to_path_buf();
        let renaming = thread::spawn(move || {
            let s = open(&path);
            rename("dev", "late")
                .apply(&s, |t| heard.send(t.to_string()).unwrap())
                .map(|t| t.name)
        });
        // It checked the name before it waits for the compactor.
        assert_eq!(waited.recv_timeout(Duration::from_secs(60)).unwrap(), "dev");
        create("late").apply(&s).unwrap();
        drop(compacting);
        assert_eq!(
            err(renaming.join().unwrap()),
            "Thread late already exists in this project."
        );
        assert_eq!(names(&s), ["dev", "late"]);
    }

    #[test]
    fn a_thread_found_before_its_rename_is_never_written_or_remade() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        let stale = s.thread("dev").unwrap();
        rename("dev", "reviewer").apply(&s, quiet).unwrap();

        let gone = "Thread dev was renamed or removed while this ran.";
        assert_eq!(err(put_line(&s, "dev")), gone);
        let clear = DropLines {
            thread: "dev".into(),
        };
        assert_eq!(err(clear.apply(&s)), gone);
        assert_eq!(err(stale.try_lock()), gone);
        assert_eq!(err(stale.lock()), gone);
        assert_eq!(err(stale.lock_before(Instant::now())), gone);
        assert_eq!(err(stale.writer()), gone);
        assert!(stale.snapshot().unwrap().is_empty().unwrap());
        assert!(!stale.exists().unwrap());
        assert_eq!(names(&s), ["reviewer"]);
    }

    #[test]
    fn rename_waits_for_the_compactor_and_the_writer() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let dev = s.thread("dev").unwrap();
        let compacting = dev.lock().unwrap();
        let writing = dev.writer().unwrap();
        let (heard, waited) = mpsc::channel();
        let path = dir.path().to_path_buf();
        let renaming = thread::spawn(move || {
            let s = open(&path);
            rename("dev", "reviewer")
                .apply(&s, |t| heard.send(t.to_string()).unwrap())
                .map(|t| t.name)
        });
        assert_eq!(waited.recv_timeout(Duration::from_secs(60)).unwrap(), "dev");
        drop(compacting);
        waiting_for(&dev.writer_file(), 1);
        assert!(dev.exists().unwrap(), "it moved under the writer's lock");
        drop(writing);
        assert_eq!(renaming.join().unwrap().unwrap(), "reviewer");
        assert_eq!(names(&s), ["reviewer"]);
    }

    #[test]
    fn rename_waits_for_a_session_attached_while_it_waited() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let dev = s.thread("dev").unwrap();
        let writing = dev.writer().unwrap();
        let path = dir.path().to_path_buf();
        let renaming = thread::spawn(move || {
            let s = open(&path);
            rename("dev", "reviewer").apply(&s, quiet).map(|t| t.name)
        });
        waiting_for(&dev.writer_file(), 1);
        let session = s.session_lock("claude", "s-2").unwrap();
        attach_event(&dev, "s-2");
        drop(writing);
        waiting_for(&s.session_file("claude", "s-2"), 1);
        assert!(dev.exists().unwrap(), "it moved under the session's lock");
        drop(session);
        assert_eq!(renaming.join().unwrap().unwrap(), "reviewer");
        assert_eq!(
            s.owner("claude", "s-2").unwrap().as_deref(),
            Some("reviewer")
        );
    }

    /// Writes line 1@0 of thread `name`.
    fn put_line(s: &Store, name: &str) -> Result<Vec<Line>> {
        let line = Line {
            ts: Timestamp::now(),
            kind: LineKind::Turn,
            who: Who::default(),
            text: "x".into(),
        };
        PutLines {
            thread: name.into(),
            lines: vec![(Key { level: 1, last: 0 }, line)],
        }
        .apply(s)
    }

    fn no(_: &[(String, String)]) -> Result<()> {
        Ok(())
    }

    /// The files under `path` in commit `commit` of the repository at `dir`, with their bytes.
    fn committed(dir: &Path, commit: &str, path: &Path) -> BTreeMap<String, Vec<u8>> {
        let repo = gix::open(dir).unwrap();
        let id = gix::ObjectId::from_hex(commit.as_bytes()).unwrap();
        let tree = repo.find_commit(id).unwrap().tree().unwrap();
        let mut out = BTreeMap::new();
        for e in tree.traverse().breadthfirst.files().unwrap() {
            let p = e.filepath.to_string();
            if e.mode.is_blob() && p.starts_with(path.to_str().unwrap()) {
                out.insert(p, repo.find_blob(e.oid).unwrap().take_data());
            }
        }
        out
    }

    /// The files under `dir`, by their path relative to `repo`, with their bytes.
    fn on_disk(repo: &Path, dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        for e in ignore::WalkBuilder::new(dir)
            .standard_filters(false)
            .build()
        {
            let e = e.unwrap();
            if e.file_type().unwrap().is_file() {
                let rel = e.path().strip_prefix(repo).unwrap();
                out.insert(rel.to_str().unwrap().into(), fs::read(e.path()).unwrap());
            }
        }
        out
    }

    /// The removed logs of `t` on this machine, by their contents.
    fn retired(t: &Thread) -> Vec<String> {
        let mut logs: Vec<String> = fs::read_dir(&t.local)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with("compact.removed-")
            })
            .map(|p| fs::read_to_string(p).unwrap())
            .collect();
        logs.sort();
        logs
    }

    #[test]
    fn remove_takes_the_thread_out_and_a_commit_keeps_its_last_state() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev", "other"]);
        attach(&s, dir.path(), "dev", "s-1");
        let dev = s.thread("dev").unwrap();
        fs::write(dev.log_path(), "dev's log\n").unwrap();
        let repo = s.homes().repo.clone();
        let before = on_disk(&repo, &dev.dir);
        assert!(!before.is_empty());
        let seen = std::cell::RefCell::new(Vec::new());

        let removed = remove("dev")
            .apply(&s, quiet, |sessions| {
                seen.borrow_mut().extend_from_slice(sessions);
                Ok(())
            })
            .unwrap();
        assert_eq!(*seen.borrow(), [("claude".to_string(), "s-1".to_string())]);
        assert_eq!(names(&s), ["other"]);
        assert!(!dev.exists().unwrap());
        assert_eq!(s.owner("claude", "s-1").unwrap(), None);
        assert_eq!(
            repo.join(&removed.path),
            Store::root(s.homes(), s.project().unwrap())
                .unwrap()
                .join("threads/dev")
        );
        let commit = removed.commit.clone().unwrap();
        assert_eq!(committed(&repo, &commit, &removed.path), before);
        assert!(!dev.log_path().exists());
        assert_eq!(retired(&dev), ["dev's log\n"]);

        let copies = || {
            fs::read_dir(repo::git_dir(&repo))
                .unwrap()
                .filter(|e| {
                    let e = e.as_ref().unwrap();
                    e.file_name().to_str().unwrap().starts_with("ai-remove-")
                })
                .count()
        };
        assert_eq!(copies(), 1);
        removed.delete().unwrap();
        assert_eq!(copies(), 0);
        create("dev").apply(&s).unwrap();
        assert!(dev.snapshot().unwrap().is_empty().unwrap());
    }

    #[test]
    fn remove_stops_at_a_refusal_and_changes_nothing() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        let dev = s.thread("dev").unwrap();
        fs::write(dev.log_path(), "dev's log\n").unwrap();
        let repo = s.homes().repo.clone();
        let head = || gix::open(&repo).unwrap().head_id().ok().map(|i| i.detach());
        let was = head();

        let r = remove("dev").apply(&s, quiet, |_| bail!("It runs."));
        assert_eq!(err(r), "It runs.");
        assert_eq!(names(&s), ["dev"]);
        assert_eq!(head(), was);
        assert_eq!(fs::read_to_string(dev.log_path()).unwrap(), "dev's log\n");
        assert_eq!(s.owner("claude", "s-1").unwrap().as_deref(), Some("dev"));
        assert_eq!(
            err(remove("nope").apply(&s, quiet, no)),
            "No thread nope in this project. Create it: ai thread new nope"
        );
    }

    #[test]
    fn remove_of_a_thread_that_holds_no_file_names_no_commit() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let removed = remove("dev").apply(&s, quiet, no).unwrap();
        assert_eq!(removed.commit, None);
        assert!(names(&s).is_empty());
    }

    #[test]
    fn remove_refuses_a_thread_holding_a_file_git_leaves_out() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        let dev = s.thread("dev").unwrap();
        fs::write(s.homes().repo.join(".gitignore"), "*.tmp\n").unwrap();
        let kept = dev.dir.join("notes.tmp");
        fs::write(&kept, "mine\n").unwrap();
        let e = err(remove("dev").apply(&s, quiet, no));
        assert!(
            e.starts_with("Cannot remove thread dev: git leaves out ")
                && e.contains("notes.tmp")
                && e.ends_with("Move it out of the thread, then try again."),
            "{e}"
        );
        assert_eq!(fs::read_to_string(kept).unwrap(), "mine\n");
        assert_eq!(names(&s), ["dev"]);
    }

    #[test]
    fn a_thread_found_before_its_removal_is_never_written_or_remade() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        let stale = s.thread("dev").unwrap();
        remove("dev")
            .apply(&s, quiet, no)
            .unwrap()
            .delete()
            .unwrap();

        let gone = "Thread dev was renamed or removed while this ran.";
        assert_eq!(err(put_line(&s, "dev")), gone);
        assert_eq!(err(stale.lock()), gone);
        assert_eq!(err(stale.writer()), gone);
        assert!(!stale.exists().unwrap());
        assert!(names(&s).is_empty());
    }

    #[test]
    fn remove_waits_for_the_compactor_and_hears_a_session_attached_meanwhile() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let dev = s.thread("dev").unwrap();
        let compacting = dev.lock().unwrap();
        let writing = dev.writer().unwrap();
        let (heard, waited) = mpsc::channel();
        let (told, sessions) = mpsc::channel();
        let path = dir.path().to_path_buf();
        let removing = thread::spawn(move || {
            let s = open(&path);
            remove("dev")
                .apply(
                    &s,
                    |t| heard.send(t.to_string()).unwrap(),
                    |a| {
                        told.send(a.to_vec()).unwrap();
                        Ok(())
                    },
                )
                .map(|r| r.commit)
        });
        assert_eq!(waited.recv_timeout(Duration::from_secs(60)).unwrap(), "dev");
        drop(compacting);
        waiting_for(&dev.writer_file(), 1);
        let session = s.session_lock("claude", "s-2").unwrap();
        attach_event(&dev, "s-2");
        drop(writing);
        waiting_for(&s.session_file("claude", "s-2"), 1);
        assert!(dev.exists().unwrap(), "it went under the session's lock");
        drop(session);
        assert!(removing.join().unwrap().unwrap().is_some());
        assert_eq!(
            sessions.recv().unwrap(),
            [("claude".to_string(), "s-2".to_string())]
        );
        assert!(names(&s).is_empty());
    }

    #[test]
    fn each_removal_keeps_its_own_log() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let dev = s.thread("dev").unwrap();
        fs::write(dev.local_file(COMPACT_LOG).unwrap(), "first\n").unwrap();
        remove("dev")
            .apply(&s, quiet, no)
            .unwrap()
            .delete()
            .unwrap();
        create("dev").apply(&s).unwrap();
        fs::write(dev.local_file(COMPACT_LOG).unwrap(), "second\n").unwrap();
        remove("dev")
            .apply(&s, quiet, no)
            .unwrap()
            .delete()
            .unwrap();
        assert_eq!(retired(&dev), ["first\n", "second\n"]);
    }

    #[test]
    fn rename_moves_aside_a_log_left_under_the_new_name() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let (dev, reviewer) = (s.thread("dev").unwrap(), s.thread("reviewer").unwrap());
        fs::write(dev.local_file(COMPACT_LOG).unwrap(), "dev\n").unwrap();
        fs::write(
            reviewer.local_file(COMPACT_LOG).unwrap(),
            "an earlier reviewer\n",
        )
        .unwrap();
        rename("dev", "reviewer").apply(&s, quiet).unwrap();
        assert_eq!(fs::read_to_string(reviewer.log_path()).unwrap(), "dev\n");
        assert_eq!(retired(&reviewer), ["an earlier reviewer\n"]);
        assert!(!dev.log_path().exists());
    }

    #[test]
    fn a_new_thread_starts_its_own_log_whatever_its_name_left_behind() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        rename("dev", "reviewer").apply(&s, quiet).unwrap();
        let dev = s.thread("dev").unwrap();
        fs::write(
            dev.local_file(COMPACT_LOG).unwrap(),
            "a summariser of the renamed dev\n",
        )
        .unwrap();
        create("dev").apply(&s).unwrap();
        assert!(!dev.log_path().exists());
        assert_eq!(retired(&dev), ["a summariser of the renamed dev\n"]);

        fs::write(dev.log_path(), "dev's own\n").unwrap();
        assert!(err(create("dev").apply(&s)).contains("already exists"));
        assert_eq!(fs::read_to_string(dev.log_path()).unwrap(), "dev's own\n");
    }

    /// Runs `op` while `t`'s files on this machine can't be moved or made: its directory there
    /// allows no change, its lock files made first.
    fn with_fixed_local<T>(t: &Thread, op: impl FnOnce() -> T) -> T {
        use std::os::unix::fs::PermissionsExt;
        for lock in [COMPACT_LOCK, WRITE_LOCK] {
            fs::write(t.local_file(lock).unwrap(), "").unwrap();
        }
        fs::set_permissions(&t.local, fs::Permissions::from_mode(0o555)).unwrap();
        let out = op();
        fs::set_permissions(&t.local, fs::Permissions::from_mode(0o755)).unwrap();
        out
    }

    #[test]
    fn a_rename_stands_when_its_log_cannot_move() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let dev = s.thread("dev").unwrap();
        fs::write(dev.local_file(COMPACT_LOG).unwrap(), "dev\n").unwrap();
        let renamed = with_fixed_local(&dev, || rename("dev", "reviewer").apply(&s, quiet));
        assert_eq!(renamed.unwrap().name(), "reviewer");
        assert_eq!(names(&s), ["reviewer"]);
        assert_eq!(fs::read_to_string(dev.log_path()).unwrap(), "dev\n");
    }

    #[test]
    fn a_removal_stands_when_its_log_cannot_move() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        let dev = s.thread("dev").unwrap();
        fs::write(dev.local_file(COMPACT_LOG).unwrap(), "dev\n").unwrap();
        let removed = with_fixed_local(&dev, || remove("dev").apply(&s, quiet, no));
        assert!(removed.unwrap().commit.is_some());
        assert!(names(&s).is_empty());
        assert_eq!(fs::read_to_string(dev.log_path()).unwrap(), "dev\n");
    }

    #[test]
    fn a_removal_that_fails_keeps_the_log_in_place() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        let dev = s.thread("dev").unwrap();
        fs::write(dev.local_file(COMPACT_LOG).unwrap(), "dev\n").unwrap();
        Commit {
            msg: "everything so far".into(),
            when: When::Now,
        }
        .apply(&s)
        .unwrap();
        let git = repo::git_dir(&s.homes().repo);
        fs::set_permissions(&git, fs::Permissions::from_mode(0o555)).unwrap();
        let e = remove("dev").apply(&s, quiet, no).map(drop).unwrap_err();
        fs::set_permissions(&git, fs::Permissions::from_mode(0o755)).unwrap();
        let e = error::line(&e);
        assert!(e.contains("Permission denied"), "{e}");
        assert_eq!(names(&s), ["dev"]);
        assert_eq!(fs::read_to_string(dev.log_path()).unwrap(), "dev\n");
        assert!(retired(&dev).is_empty());
    }

    #[test]
    fn restore_brings_a_removed_thread_back_as_its_commit_holds_it() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev", "other"]);
        attach(&s, dir.path(), "dev", "s-1");
        let dev = s.thread("dev").unwrap();
        let repo = s.homes().repo.clone();
        let before = on_disk(&repo, &dev.dir);
        let removed = remove("dev").apply(&s, quiet, no).unwrap();
        let commit = removed.commit.clone().unwrap();
        removed.delete().unwrap();
        assert_eq!(names(&s), ["other"]);

        let restored = restore("dev", &commit).apply(&s).unwrap();
        assert_eq!(restored.detached, []);
        assert_eq!(on_disk(&repo, &dev.dir), before);
        let (owner, b) = s.attached("claude", "s-1").unwrap().unwrap();
        assert_eq!(owner.name(), "dev");
        assert!(b.is_attached());
        let left: Vec<_> = fs::read_dir(repo::git_dir(&repo))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|n| n.starts_with("ai-restore-"))
            .collect();
        assert_eq!(left, [""; 0]);
    }

    #[test]
    fn restore_never_replaces_a_thread_made_under_the_name_since() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        let removed = remove("dev").apply(&s, quiet, no).unwrap();
        let commit = removed.commit.clone().unwrap();
        removed.delete().unwrap();
        create("dev").apply(&s).unwrap();
        attach(&s, dir.path(), "dev", "s-2");
        let dev = s.thread("dev").unwrap();
        let repo = s.homes().repo.clone();
        let made = on_disk(&repo, &dev.dir);

        let e = err(restore("dev", &commit).apply(&s));
        assert_eq!(
            e,
            "Thread dev exists in this project, and restoring would replace it. Rename it first: \
             ai thread rename dev <new name>"
        );
        assert_eq!(on_disk(&repo, &dev.dir), made);

        rename("dev", "newer").apply(&s, quiet).unwrap();
        restore("dev", &commit).apply(&s).unwrap();
        assert_eq!(names(&s), ["dev", "newer"]);
        assert_eq!(s.owner("claude", "s-1").unwrap().as_deref(), Some("dev"));
        assert_eq!(s.owner("claude", "s-2").unwrap().as_deref(), Some("newer"));
    }

    #[test]
    fn restore_leaves_a_session_with_the_thread_that_holds_it_now() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev", "other"]);
        let transcript = attach(&s, dir.path(), "dev", "s-1");
        let removed = remove("dev").apply(&s, quiet, no).unwrap();
        let commit = removed.commit.clone().unwrap();
        removed.delete().unwrap();
        Attach {
            thread: "other".into(),
            harness: "claude".into(),
            session: "s-1".into(),
            transcript: Some(transcript.clone()),
        }
        .apply(&s)
        .unwrap();

        let restored = restore("dev", &commit).apply(&s).unwrap();
        assert_eq!(
            restored.detached,
            [("claude".into(), "s-1".into(), "other".into())]
        );
        assert_eq!(s.owner("claude", "s-1").unwrap().as_deref(), Some("other"));
        let b = s.thread("dev").unwrap().snapshot().unwrap();
        let b = b.binding("claude", "s-1").unwrap().unwrap();
        assert!(!b.is_attached());
    }

    #[test]
    fn restore_refuses_a_commit_that_holds_no_such_thread() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        let removed = remove("dev").apply(&s, quiet, no).unwrap();
        let commit = removed.commit.clone().unwrap();
        removed.delete().unwrap();
        Commit {
            msg: "the removal".into(),
            when: When::Now,
        }
        .apply(&s)
        .unwrap();
        let head = gix::open(&s.homes().repo)
            .unwrap()
            .head_id()
            .unwrap()
            .to_string();
        assert_ne!(head, commit);

        assert!(
            err(restore("dev", &head).apply(&s)).ends_with("holds no thread dev of this project.")
        );
        assert!(err(restore("dev", "abc").apply(&s)).contains("is not a commit's id"));
        let absent = "0".repeat(40);
        assert!(err(restore("dev", &absent).apply(&s)).contains("holds no commit"));
        assert!(names(&s).is_empty());
        restore("dev", &commit).apply(&s).unwrap();
        assert_eq!(names(&s), ["dev"]);
    }

    /// The store of project `folder` in the homes of the project at `dir`, opened by its folder's
    /// name.
    fn named(dir: &Path, folder: &str) -> Store {
        Store::named(&homes(dir), folder, dir).unwrap()
    }

    #[test]
    fn move_carries_the_thread_as_it_is_with_its_sessions_and_log() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev", "other"]);
        attach(&s, dir.path(), "dev", "s-1");
        let dev = s.thread("dev").unwrap();
        fs::write(dev.log_path(), "dev's log\n").unwrap();
        let before = on_disk(&dev.dir, &dev.dir);
        init_beside(dir.path(), "b", &[]);
        let to = named(dir.path(), "b");
        assert!(!to.dir().join("format").exists());

        let t = mv("dev", "main").apply(&s, &to, quiet, no).unwrap();
        assert_eq!(t.name(), "main");
        assert_eq!(names(&s), ["other"]);
        assert_eq!(names(&to), ["main"]);
        assert!(!dev.exists().unwrap());
        assert_eq!(on_disk(&t.dir, &t.dir), before, "moved byte for byte");
        assert_eq!(
            fs::read_to_string(to.dir().join("format")).unwrap(),
            format!("{FORMAT}\n")
        );
        assert_eq!(s.owner("claude", "s-1").unwrap(), None);
        let (owner, b) = to.attached("claude", "s-1").unwrap().unwrap();
        assert_eq!(owner.name(), "main");
        assert!(b.is_attached());
        assert!(t.log_path().starts_with(local(to.homes(), to.id())));
        assert_eq!(fs::read_to_string(t.log_path()).unwrap(), "dev's log\n");
        assert!(!dev.log_path().exists());
        assert!(dev.local.join(COMPACT_LOCK).exists() && dev.local.join(WRITE_LOCK).exists());
    }

    #[test]
    fn move_refuses_a_missing_thread_a_taken_name_a_bad_one_and_its_own_project() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        init_beside(dir.path(), "b", &["main"]);
        let to = named(dir.path(), "b");
        let a = folder(&s).to_string();
        assert_eq!(
            err(mv("nope", "x").apply(&s, &to, quiet, no)),
            format!("No thread {a}.nope.")
        );
        assert_eq!(
            err(mv("dev", "main").apply(&s, &to, quiet, no)),
            "Thread b.main already exists."
        );
        assert_eq!(
            err(mv("dev", "a b").apply(&s, &to, quiet, no)),
            "'a b' is not a thread name: letters, digits, '-' and '_'; <thread>.<child> for a child thread."
        );
        let same = named(dir.path(), &a);
        assert_eq!(
            err(mv("dev", "x").apply(&s, &same, quiet, no)),
            format!(
                "{a}.dev and {a}.x are threads of one project. To rename it: ai thread rename dev x"
            )
        );
        assert_eq!(names(&s), ["dev"]);
        assert_eq!(names(&to), ["main"]);
    }

    #[test]
    fn move_stops_at_a_refusal_or_a_session_attached_in_the_other_project_and_changes_nothing() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let transcript = attach(&s, dir.path(), "dev", "s-1");
        let dev = s.thread("dev").unwrap();
        fs::write(dev.log_path(), "dev's log\n").unwrap();
        let b = init_beside(dir.path(), "b", &[]);
        let to = named(dir.path(), "b");
        let queue = repo::git_dir(&s.homes().repo).join("ai-queue");
        let asks = || fs::read_dir(&queue).map_or(0, |d| d.count());
        let unchanged = || {
            assert_eq!(names(&s), ["dev"]);
            assert_eq!(s.owner("claude", "s-1").unwrap().as_deref(), Some("dev"));
            assert_eq!(fs::read_to_string(dev.log_path()).unwrap(), "dev's log\n");
            assert_eq!(asks(), 0);
        };

        let seen = std::cell::RefCell::new(Vec::new());
        let r = mv("dev", "dev").apply(&s, &to, quiet, |sessions| {
            seen.borrow_mut().extend_from_slice(sessions);
            bail!("It runs.")
        });
        assert_eq!(err(r), "It runs.");
        assert_eq!(*seen.borrow(), [("claude".to_string(), "s-1".to_string())]);
        unchanged();
        assert!(!to.dir().join("format").exists() && !to.dir().join(THREADS).exists());

        create("main").apply(&b).unwrap();
        Attach {
            thread: "main".into(),
            harness: "claude".into(),
            session: "s-1".into(),
            transcript: Some(transcript),
        }
        .apply(&b)
        .unwrap();
        let a = folder(&s);
        assert_eq!(
            err(mv("dev", "dev").apply(&s, &to, quiet, no)),
            format!(
                "Cannot move {a}.dev: its session claude s-1 is attached to b.main too, and would \
                 be attached to two threads there. Detach it from one of them first: ai thread \
                 detach --harness claude --session s-1, run in that thread's project."
            )
        );
        unchanged();
        assert_eq!(names(&to), ["main"]);
        assert_eq!(to.owner("claude", "s-1").unwrap().as_deref(), Some("main"));
    }

    #[test]
    fn move_never_replaces_a_thread_made_after_its_check() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        let b = init_beside(dir.path(), "b", &[]);
        let compacting = s.thread("dev").unwrap().lock().unwrap();
        let (heard, waited) = mpsc::channel();
        let path = dir.path().to_path_buf();
        let moving = thread::spawn(move || {
            mv("dev", "late")
                .apply(
                    &open(&path),
                    &named(&path, "b"),
                    |t| heard.send(t.to_string()).unwrap(),
                    no,
                )
                .map(|t| t.name)
        });
        // It checked the name before it waits for the compactor.
        assert_eq!(waited.recv_timeout(Duration::from_secs(60)).unwrap(), "dev");
        create("late").apply(&b).unwrap();
        drop(compacting);
        assert_eq!(err(moving.join().unwrap()), "Thread b.late already exists.");
        assert_eq!(names(&s), ["dev"]);
        assert_eq!(names(&b), ["late"]);
    }

    #[test]
    fn a_thread_found_before_its_move_is_never_written_or_remade() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        init_beside(dir.path(), "b", &[]);
        let to = named(dir.path(), "b");
        let stale = s.thread("dev").unwrap();
        mv("dev", "dev").apply(&s, &to, quiet, no).unwrap();

        let gone = "Thread dev was renamed or removed while this ran.";
        assert_eq!(err(put_line(&s, "dev")), gone);
        let clear = DropLines {
            thread: "dev".into(),
        };
        assert_eq!(err(clear.apply(&s)), gone);
        assert_eq!(err(stale.try_lock()), gone);
        assert_eq!(err(stale.lock()), gone);
        assert_eq!(err(stale.lock_before(Instant::now())), gone);
        assert_eq!(err(stale.writer()), gone);
        assert!(stale.snapshot().unwrap().is_empty().unwrap());
        assert!(!stale.exists().unwrap());
        assert!(names(&s).is_empty());
        assert_eq!(names(&to), ["dev"]);
    }

    #[test]
    fn move_waits_for_both_compactors_and_writers() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        init_beside(dir.path(), "b", &[]);
        let to = named(dir.path(), "b");
        let (dev, moved) = (s.thread("dev").unwrap(), to.thread("moved").unwrap());
        let lock = |t: &Thread, name| file::lock(&t.local_file(name).unwrap()).unwrap();
        let compacting = lock(&dev, COMPACT_LOCK);
        let compacting_there = lock(&moved, COMPACT_LOCK);
        let writing_there = lock(&moved, WRITE_LOCK);
        let (heard, waited) = mpsc::channel();
        let path = dir.path().to_path_buf();
        let moving = thread::spawn(move || {
            mv("dev", "moved")
                .apply(
                    &open(&path),
                    &named(&path, "b"),
                    |t| heard.send(t.to_string()).unwrap(),
                    no,
                )
                .map(|t| t.name)
        });
        let wait = || waited.recv_timeout(Duration::from_secs(60)).unwrap();
        assert_eq!(wait(), "dev");
        drop(compacting);
        assert_eq!(wait(), "moved");
        drop(compacting_there);
        waiting_for(&moved.writer_file(), 1);
        assert!(dev.exists().unwrap(), "it moved under the writer's lock");
        drop(writing_there);
        assert_eq!(moving.join().unwrap().unwrap(), "moved");
        assert_eq!(names(&to), ["moved"]);
    }

    #[test]
    fn move_waits_for_the_sessions_locks_in_both_projects() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        init_beside(dir.path(), "b", &[]);
        let to = named(dir.path(), "b");
        let dev = s.thread("dev").unwrap();
        let there = to.session_lock("claude", "s-1").unwrap();
        let writing = dev.writer().unwrap();
        let path = dir.path().to_path_buf();
        let moving = thread::spawn(move || {
            mv("dev", "dev")
                .apply(&open(&path), &named(&path, "b"), quiet, no)
                .map(|t| t.name)
        });
        // Of its sessions' locks, it waits for the one held in the other project, whichever of
        // the projects it takes first.
        let held_there = to.session_file("claude", "s-1");
        waiting_for(&held_there, 1);
        let session = s.session_lock("claude", "s-2").unwrap();
        attach_event(&dev, "s-2");
        drop(writing);
        waiting_for(&held_there, 1);
        assert!(dev.exists().unwrap(), "it moved under a session's lock");
        drop(session);
        waiting_for(&held_there, 1);
        assert!(dev.exists().unwrap(), "it moved under a session's lock");
        drop(there);
        assert_eq!(moving.join().unwrap().unwrap(), "dev");
        for session in ["s-1", "s-2"] {
            assert_eq!(to.owner("claude", session).unwrap().as_deref(), Some("dev"));
        }
    }

    #[test]
    fn move_moves_aside_a_log_left_under_the_new_name() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        init_beside(dir.path(), "b", &[]);
        let to = named(dir.path(), "b");
        let (dev, there) = (s.thread("dev").unwrap(), to.thread("dev").unwrap());
        fs::write(dev.local_file(COMPACT_LOG).unwrap(), "dev\n").unwrap();
        fs::write(
            there.local_file(COMPACT_LOG).unwrap(),
            "an earlier dev of b\n",
        )
        .unwrap();
        mv("dev", "dev").apply(&s, &to, quiet, no).unwrap();
        assert_eq!(fs::read_to_string(there.log_path()).unwrap(), "dev\n");
        assert_eq!(retired(&there), ["an earlier dev of b\n"]);
        assert!(!dev.log_path().exists());
    }

    #[test]
    fn a_move_stands_when_its_log_cannot_move() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        init_beside(dir.path(), "b", &[]);
        let to = named(dir.path(), "b");
        let dev = s.thread("dev").unwrap();
        fs::write(dev.local_file(COMPACT_LOG).unwrap(), "dev\n").unwrap();
        let moved = with_fixed_local(&dev, || mv("dev", "dev").apply(&s, &to, quiet, no));
        assert_eq!(moved.unwrap().name(), "dev");
        assert!(names(&s).is_empty());
        assert_eq!(names(&to), ["dev"]);
        assert_eq!(fs::read_to_string(dev.log_path()).unwrap(), "dev\n");
    }

    #[test]
    fn a_move_cut_short_before_its_commit_is_committed_whole_by_the_next() {
        let dir = tempfile::TempDir::new().unwrap();
        let s = init(dir.path(), &["dev"]);
        attach(&s, dir.path(), "dev", "s-1");
        init_beside(dir.path(), "b", &[]);
        let to = named(dir.path(), "b");
        Commit {
            msg: "before".into(),
            when: When::Now,
        }
        .apply(&s)
        .unwrap();
        let repo = s.homes().repo.clone();
        let head = || gix::open(&repo).unwrap().head_id().unwrap().detach();
        let was = head();
        let from = s.path_in_repo(&s.thread("dev").unwrap());
        assert!(!committed(&repo, &was.to_string(), &from).is_empty());

        let t = mv("dev", "dev").apply(&s, &to, quiet, no).unwrap();
        assert_eq!(head(), was, "the move commits nothing itself");
        // Cut short here, the move is in the next commit of ~/ai, as `ai commit` makes it.
        assert_eq!(commit_asked(to.homes(), &to.settings()).unwrap(), 2);
        let now = head();
        let repository = gix::open(&repo).unwrap();
        let commit = repository.find_commit(now).unwrap();
        assert_eq!(commit.parent_ids().collect::<Vec<_>>(), [was]);
        assert_eq!(
            commit.message_raw_sloppy().to_string().trim(),
            format!("ai thread move {}.dev b.dev", folder(&s))
        );
        assert!(committed(&repo, &now.to_string(), &from).is_empty());
        let there = to.path_in_repo(&t);
        assert_eq!(
            committed(&repo, &now.to_string(), &there),
            on_disk(&repo, &t.dir)
        );
        assert_eq!(
            committed(&repo, &now.to_string(), Path::new("projects/b/format")).len(),
            1
        );
    }
}

#[cfg(test)]
mod unknown {
    use super::*;

    /// An item row of kind `kind` and content `content`, as its line.
    fn row(kind: &str, content: &str) -> Vec<u8> {
        let head = r#""seq":0,"parent":null,"harness":"pi","session":"s","entry":"e""#;
        let ts = r#""ts":"2026-12-14T10:00:00Z""#;
        format!("{{{head},{ts},\"kind\":\"{kind}\",\"content\":{content}}}\n").into_bytes()
    }

    /// A kind or marker this ai does not know is told as one a newer ai may have written, or a
    /// corrupt record holds.
    #[test]
    fn an_item_of_a_kind_this_ai_does_not_know_is_told_as_a_newer_ais() {
        let said = |line: Vec<u8>| error::line(&items("dev", "item", &line).unwrap_err());
        assert_eq!(
            said(row("marker", r#"{"rewound":"x"}"#)),
            "Thread dev: item 0 holds 'rewound', which this ai does not know: a newer ai may \
             have written it, or the record is corrupt."
        );
        assert_eq!(
            said(row("picture", r#""x""#)),
            "Thread dev: item 0 holds 'picture', which this ai does not know: a newer ai may \
             have written it, or the record is corrupt."
        );
        let corrupt = said(row("marker", "7"));
        assert!(
            corrupt.starts_with("Thread dev: item 0 is corrupt: "),
            "{corrupt}"
        );
    }

    /// So is an attachment of a state this ai does not know.
    #[test]
    fn an_attachment_of_a_state_this_ai_does_not_know_is_told_as_a_newer_ais() {
        let line = r#"{"harness":"pi","session":"s","at":"2026-12-14T10:00:00Z","state":"paused"}"#;
        assert_eq!(
            error::line(&events("dev", line.as_bytes()).unwrap_err()),
            "Thread dev: the attachments file holds 'paused', which this ai does not know: a \
             newer ai may have written it, or the record is corrupt."
        );
    }
}
