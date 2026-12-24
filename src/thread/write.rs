//! Every write to a project's thread store: each kind of write is a value, applied to the
//! [`Store`] it writes.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Context, Result, anyhow, bail};
use jiff::Timestamp;
use serde::Serialize;

use crate::{
    error,
    file::{self, AtPath, pretty},
    jsonl,
    project::Claim,
    repo::{self, Gc},
    settings::Settings,
    settings_file::Homes,
    store::Table,
    tell::tell,
    thread::{
        model::Transcript,
        record::{Event, Key, Line, LineOp, State, Track, check_id, parent},
        source,
        store::{
            ATTACHMENTS, Added, FORMAT, ITEMS, LINES, SESSIONS, SOURCES, SUBAGENTS, Snapshot,
            Store, THREADS, Thread,
        },
        sync::{self, config_of},
    },
};

/// Writes the lines of thread `thread` that are not built yet, under its writer's lock. A key
/// beyond the thread's items is an error, and then nothing is written.
#[derive(Clone, Debug)]
pub struct PutLines {
    pub thread: String,
    pub lines: Vec<(Key, Line)>,
}

impl PutLines {
    /// Returns the line stored under each key, in the order given: the one written, or the one
    /// built before.
    pub fn apply(self, s: &Store) -> Result<Vec<Line>> {
        let t = s.thread(&self.thread)?;
        let _w = t.writer()?;
        let snap = t.snapshot()?;
        let n = snap.len()?;
        let mut built = snap.all_lines()?;
        let mut ops = Vec::new();
        let mut stored = Vec::with_capacity(self.lines.len());
        for (key, line) in self.lines {
            if let Some(l) = built.get(&key) {
                stored.push(l.clone());
                continue;
            }
            if key.last >= n {
                bail!("Line {key} is beyond the thread: it holds {n} items.");
            }
            built.insert(key, line.clone());
            stored.push(line.clone());
            ops.push(LineOp::Put { key, line });
        }
        append(&t, LINES, &ops)?;
        Ok(stored)
    }
}

/// Drops every line of thread `thread`.
#[derive(Clone, Debug)]
pub struct DropLines {
    pub thread: String,
}

impl DropLines {
    /// Returns how many lines it dropped.
    pub fn apply(self, s: &Store) -> Result<usize> {
        let t = s.thread(&self.thread)?;
        let _w = t.writer()?;
        let n = t.snapshot()?.all_lines()?.len();
        if n > 0 {
            append(&t, LINES, &[LineOp::Clear])?;
        }
        Ok(n)
    }
}

/// Drops the lines among `keys` of thread `thread` that are built.
#[derive(Clone, Debug)]
pub struct DropKeys {
    pub thread: String,
    pub keys: Vec<Key>,
}

impl DropKeys {
    /// Returns how many lines it dropped.
    pub fn apply(self, s: &Store) -> Result<usize> {
        let t = s.thread(&self.thread)?;
        let _w = t.writer()?;
        let lines = t.snapshot()?.all_lines()?;
        let keys: Vec<Key> = self
            .keys
            .into_iter()
            .filter(|k| lines.contains_key(k))
            .collect();
        if !keys.is_empty() {
            append(&t, LINES, &[LineOp::Drop { keys: keys.clone() }])?;
        }
        Ok(keys.len())
    }
}

/// The outcome of [`Sync`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Synced {
    /// The session is attached to no thread of the project.
    NotAttached,
    Attached {
        thread: String,
        added: Added,
    },
}

/// The outcome of [`Attach`] and [`Carry`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attached {
    pub thread: String,
    pub added: Added,
}

/// Ingests the new entries of a session attached to a thread of the project, from `transcript`
/// or the path its binding holds.
#[derive(Clone, Debug)]
pub struct Sync {
    pub harness: String,
    pub session: String,
    pub transcript: Option<PathBuf>,
}

impl Sync {
    /// Returns the thread and what it added, none if nothing is new; [`Synced::NotAttached`]
    /// for a session attached to no thread.
    pub fn apply(self, s: &Store) -> Result<Synced> {
        self.apply_with(s, sync::read)
    }

    fn apply_with(
        self,
        s: &Store,
        read: impl FnOnce(&str, &str, Option<&Path>) -> Result<Transcript>,
    ) -> Result<Synced> {
        check_id(&self.harness, "harness")?;
        check_id(&self.session, "session")?;
        let _lock = s.session_lock(&self.harness, &self.session)?;
        let Some(name) = s.owner(&self.harness, &self.session)? else {
            return Ok(Synced::NotAttached);
        };
        let added = catch_up(
            s,
            &name,
            &self.harness,
            &self.session,
            self.transcript.as_deref(),
            read,
        )?;
        Ok(Synced::Attached {
            thread: name,
            added,
        })
    }
}

/// Attaches a session to thread `thread` and ingests its whole history. A new binding grafts
/// the session's roots onto the thread's newest item; a session attached to another thread must
/// be detached explicitly first.
#[derive(Clone, Debug)]
pub struct Attach {
    pub thread: String,
    pub harness: String,
    pub session: String,
    pub transcript: Option<PathBuf>,
}

impl Attach {
    /// Returns the thread and what it added.
    pub fn apply(self, s: &Store) -> Result<Attached> {
        self.apply_with(s, sync::read)
    }

    fn apply_with(
        self,
        s: &Store,
        read: impl FnOnce(&str, &str, Option<&Path>) -> Result<Transcript>,
    ) -> Result<Attached> {
        self.apply_after(s, None, read)
    }

    /// Attaches as [`Attach::apply`] does; a new binding grafts onto the newest item of session
    /// `after`'s branch when one is given, the session it goes on from. The attachment is
    /// recorded under the writer's lock that the session's entries are written under, so a
    /// rename or removal of the thread, which waits for that lock, finds the session attached.
    fn apply_after(
        self,
        s: &Store,
        after: Option<&str>,
        read: impl FnOnce(&str, &str, Option<&Path>) -> Result<Transcript>,
    ) -> Result<Attached> {
        let (name, harness, session) = (self.thread.as_str(), &self.harness, &self.session);
        let transcript = self.transcript.as_deref();
        check_id(harness, "harness")?;
        check_id(session, "session")?;
        let target = s.existing(name)?;
        let _lock = s.session_lock(harness, session)?;
        let owner = s.owner(harness, session)?;
        if let Some(current) = owner.as_deref().filter(|&o| o != name) {
            bail!(
                "Session {harness} {session} is attached to {current}. Run ai thread detach --harness {harness} --session {session} before attaching to {name}."
            );
        }
        let bound = target.snapshot()?.track(harness, session)?;
        let recorded = bound.as_ref().and_then(|b| b.transcript.clone());
        let transcript = given(transcript, recorded.as_deref());
        let path: Option<PathBuf> = transcript.map(source::real).or(recorded);
        let t = read(harness, session, path.as_deref())?;
        let config = transcript
            .map(|p| config_of(harness, p))
            .transpose()?
            .flatten();
        let _w = target.writer()?;
        let snap = target.snapshot()?;
        let mut b = match bound.clone() {
            Some(b) => Track {
                transcript: path.or(b.transcript),
                config: config.or(b.config),
                ..b
            },
            None => Track {
                harness: harness.clone(),
                session: session.clone(),
                transcript: path,
                config,
                graft: match after {
                    Some(a) => snap.track(harness, a)?.and_then(|t| t.tip.or(t.graft)),
                    None => snap.graft()?,
                },
                tip: None,
            },
        };
        let added = ingest(&target, &snap, &mut b, &t)?;
        tell_unheld(&added);
        if bound.as_ref() != Some(&b) {
            put_track(&target, &b)?;
        }
        if owner.is_none() {
            put_event(&target, harness, session, State::Attached)?;
        }
        Ok(Attached {
            thread: self.thread,
            added,
        })
    }
}

/// Detaches a session from each thread it is attached to, after ingesting its new entries
/// there, so nothing written since the last sync is left out. A session is attached to one
/// thread, and to several only where a merge of `~/ai` left it so: detaching is what clears
/// that. A failed catch-up still detaches, then reports the failure.
#[derive(Clone, Debug)]
pub struct Detach {
    pub harness: String,
    pub session: String,
}

impl Detach {
    /// Returns the threads it was detached from, none if it was attached to none.
    pub fn apply(self, s: &Store) -> Result<Vec<String>> {
        self.apply_with(s, sync::read)
    }

    fn apply_with(
        self,
        s: &Store,
        read: impl Fn(&str, &str, Option<&Path>) -> Result<Transcript>,
    ) -> Result<Vec<String>> {
        let Detach { harness, session } = self;
        check_id(&harness, "harness")?;
        check_id(&session, "session")?;
        let _lock = s.session_lock(&harness, &session)?;
        let names = s.owners(&harness, &session)?;
        let mut failed = Ok(());
        for name in &names {
            let caught = catch_up(s, name, &harness, &session, None, &read);
            record(&s.thread(name)?, &harness, &session, State::Detached)?;
            failed = failed.and(
                caught
                    .map(drop)
                    .with_context(|| format!("Detached from {name} without its newest entries")),
            );
        }
        failed?;
        Ok(names)
    }
}

/// Attaches session `to` to the thread session `from` is attached to, after ingesting `from`'s
/// new entries: `to` goes on from `from`, as the session a `/clear` starts does, so its roots
/// graft onto the newest item of `from`'s branch. `from` stays attached. A failed catch-up
/// still attaches, then reports the failure.
#[derive(Clone, Debug)]
pub struct Carry {
    pub harness: String,
    pub from: String,
    pub to: String,
    /// `to`'s transcript.
    pub transcript: Option<PathBuf>,
}

impl Carry {
    /// Returns the thread and what `to` added to it; none if `from` is attached to no thread.
    pub fn apply(self, s: &Store) -> Result<Option<Attached>> {
        self.apply_with(s, sync::read)
    }

    fn apply_with(
        self,
        s: &Store,
        read_from: impl FnOnce(&str, &str, Option<&Path>) -> Result<Transcript>,
    ) -> Result<Option<Attached>> {
        let Carry {
            harness,
            from,
            to,
            transcript,
        } = self;
        check_id(&harness, "harness")?;
        check_id(&from, "session")?;
        if from == to {
            bail!("Session {harness} {to} cannot go on from itself.");
        }
        let _lock = s.session_lock(&harness, &from)?;
        let Some(name) = s.owner(&harness, &from)? else {
            return Ok(None);
        };
        let caught = catch_up(s, &name, &harness, &from, None, read_from);
        let attached = Attach {
            thread: name.clone(),
            harness,
            session: to,
            transcript,
        }
        .apply_after(s, Some(&from), sync::read)?;
        caught.with_context(|| {
            format!("Attached to {name} without the newest entries of session {from}")
        })?;
        Ok(Some(attached))
    }
}

/// Ingests the new entries of a session attached to thread `name`, from `transcript` or the path
/// its binding holds; the caller holds the session's lock.
fn catch_up(
    s: &Store,
    name: &str,
    harness: &str,
    session: &str,
    transcript: Option<&Path>,
    read: impl FnOnce(&str, &str, Option<&Path>) -> Result<Transcript>,
) -> Result<Added> {
    let thread = s.thread(name)?;
    let old = thread
        .snapshot()?
        .track(harness, session)?
        .unwrap_or(Track {
            harness: harness.into(),
            session: session.into(),
            transcript: None,
            config: None,
            graft: None,
            tip: None,
        });
    let transcript = given(transcript, old.transcript.as_deref());
    let path = transcript
        .map(source::real)
        .or_else(|| old.transcript.clone());
    let t = read(harness, session, path.as_deref())?;
    let config = transcript
        .map(|p| config_of(harness, p))
        .transpose()?
        .flatten();
    let mut b = Track {
        transcript: path,
        config: config.or_else(|| old.config.clone()),
        ..old.clone()
    };
    let _w = thread.writer()?;
    let added = ingest(&thread, &thread.snapshot()?, &mut b, &t)?;
    tell_unheld(&added);
    if b != old {
        put_track(&thread, &b)?;
    }
    Ok(added)
}

/// The transcript a session's harness gave, `given`, unless it names no file while the one its
/// thread records, `recorded`, does: resumed from another directory, Claude Code names at the
/// session's start the file the session would have in that directory's folder, while it goes on
/// writing the one it ran in. `None` keeps the recorded one.
fn given<'a>(given: Option<&'a Path>, recorded: Option<&Path>) -> Option<&'a Path> {
    given.filter(|p| p.is_file() || !recorded.is_some_and(Path::is_file))
}

/// Appends to `thread` the rows [`Snapshot::ingest`] finds in `t` for session `b`, from `snap`:
/// the records of its files, each subagent's items, the main tree's items, then the subagents.
/// The caller holds `thread`'s writer lock and read `snap` under it.
fn ingest(thread: &Thread, snap: &Snapshot, b: &mut Track, t: &Transcript) -> Result<Added> {
    let i = snap.ingest(b, t)?;
    append(thread, SOURCES, &i.sources)?;
    for (path, rows) in &i.agent_items {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).at(dir)?;
        }
        jsonl::append(path, rows)?;
    }
    append(thread, ITEMS, &i.items)?;
    append(thread, SUBAGENTS, &i.agents)?;
    Ok(i.added)
}

/// Tells ([`tell`]) each warning of `added`, that a file no longer holds what a thread read of
/// it.
fn tell_unheld(added: &Added) {
    for l in &added.unheld {
        tell(l);
    }
}

/// Records a session's branch in `t`; the caller holds the writer's lock.
fn put_track(t: &Thread, track: &Track) -> Result<()> {
    append(t, SESSIONS, std::slice::from_ref(track))
}

/// Records a change of a session's attachment to `t`; the caller holds the session's lock.
fn record(t: &Thread, harness: &str, session: &str, state: State) -> Result<()> {
    let _w = t.writer()?;
    put_event(t, harness, session, state)
}

/// Appends a change of a session's attachment to `t`; the caller holds the session's lock and
/// the writer's.
fn put_event(t: &Thread, harness: &str, session: &str, state: State) -> Result<()> {
    let event = Event {
        harness: harness.into(),
        session: session.into(),
        at: Timestamp::now(),
        state,
    };
    append(t, ATTACHMENTS, &[event])
}

/// Appends `rows` to `t`'s file `file`.
fn append<T: Serialize>(t: &Thread, file: &str, rows: &[T]) -> Result<()> {
    jsonl::append(&t.dir().join(file), rows)
}

/// Creates thread `thread`, empty; an error if it exists, or if it is a child thread whose parent
/// the store has not ([`orphan`]). The store's first write claims the project's folder
/// ([`Claim`]) and makes the store's format file there. A summariser's log left on this machine
/// under the name, a former thread's, first moves aside, so the new thread starts a log of its
/// own. The thread is made under `~/ai`'s commit lock, which every rename and removal of a
/// thread holds, so its parent is still there when it is.
#[derive(Clone, Debug)]
pub struct Create {
    pub thread: String,
}

impl Create {
    /// Returns the thread.
    pub fn apply(self, s: &Store) -> Result<Thread> {
        let name = &self.thread;
        let t = s.thread(name)?;
        orphan(s, name)?;
        ensure(s)?;
        let threads = s.dir().join(THREADS);
        fs::create_dir_all(&threads).at(&threads)?;
        if !t.exists()? {
            retire_log(&t)?;
        }
        let _commits = repo::lock(&s.homes().repo)?;
        orphan(s, name)?;
        match fs::create_dir(t.dir()) {
            Ok(()) => Ok(t),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                bail!("Thread {name} already exists in this project.")
            }
            Err(e) => Err(e).at(t.dir()),
        }
    }
}

/// Refuses `name` in `s` while it names a child thread, `<thread>.<child>`, whose parent `s` has
/// not: a child belongs to its parent, so it is made, or renamed, moved or restored to its name,
/// only beside it.
fn orphan(s: &Store, name: &str) -> Result<()> {
    match parent(name) {
        Some(p) if !s.thread(p)?.exists()? => bail!(
            "Thread {name} would be a child of thread {p}, which this project does not have. \
             Create {p} first: ai thread new {p}"
        ),
        _ => Ok(()),
    }
}

/// Refuses to `doing` thread `name` of `s` while it has child threads, which would be left
/// without it; the refusal names them. Its children are never carried along.
fn refuse_parent(s: &Store, name: &str, doing: &str) -> Result<()> {
    let children = s.children(name)?;
    let (threads, them) = match children.len() {
        0 => return Ok(()),
        1 => ("thread", "it, or rename it to a name of its own,"),
        _ => ("threads", "them, or rename each to a name of its own,"),
    };
    bail!(
        "Cannot {doing}: its child {threads} {} would be left without it. Remove {them} first.",
        children.join(", ")
    )
}

/// Claims the project's folder and makes the store's format file there, before the store's first
/// write. Refused when the folder claimed is not the one `s` was opened in, as when another process
/// has claimed one of another name since: no command would find what is written in `s`'s.
fn ensure(s: &Store) -> Result<()> {
    let folder = Claim {
        project: s.project()?.clone(),
    }
    .apply(s.homes())?;
    if folder != s.dir() {
        bail!(
            "The folder of this project is now {}, no longer {}: another command claimed or \
             renamed it meanwhile. Run the command again.",
            pretty(&folder),
            pretty(s.dir())
        );
    }
    file::ensure_format(&repo::git_dir(&s.homes().repo), s.dir(), FORMAT)?;
    Ok(())
}

/// Renames thread `old` to `new`, a name no thread has: it moves to `threads/<new>`, and its
/// sessions stay attached, since a thread holds its sessions' attachments. A thread with child
/// threads is refused ([`refuse_parent`]), and so is a child's name whose parent the store has not
/// ([`orphan`]), or would not have once `old` is renamed; both are checked again under the commit
/// lock.
///
/// Both threads are [still](Store::still) meanwhile. The move is one rename that never replaces,
/// under `~/ai`'s commit lock, so a crash leaves the thread whole under one name. This machine's
/// compactor log then follows it; the thread is renamed whether or not the log could move, which
/// a warning tells. `old`'s lock files stay where they are: a process may still wait on one, and
/// a new file in its place would let a second process hold it.
#[derive(Clone, Debug)]
pub struct Rename {
    pub old: String,
    pub new: String,
}

impl Rename {
    /// Returns the thread under its new name. `waiting` hears the name of each compactor it
    /// waits for.
    pub fn apply(self, s: &Store, waiting: impl Fn(&str)) -> Result<Thread> {
        let (old, new) = (self.old.as_str(), self.new.as_str());
        let from = s.existing(old)?;
        let to = s.thread(new)?;
        if old == new {
            bail!("Thread {old} is already called {new}.");
        }
        let taken = format!("Thread {new} already exists in this project.");
        if to.exists()? {
            bail!(taken);
        }
        let belongs = || {
            refuse_parent(s, old, &format!("rename thread {old}"))?;
            if parent(new) == Some(old) {
                bail!("Thread {old} cannot become a child of itself: {new}.");
            }
            orphan(s, new)
        };
        belongs()?;
        let _still = s.still(&from, Some(&to), None, waiting)?;
        relocate(s.homes(), (&from, old), (&to, new), &taken, belongs)?;
        Ok(to)
    }
}

/// Moves thread `old` of the project of one store to thread `new` of another's, a name no
/// thread there has: its directory moves as it is to the other project's `threads/<new>`, and
/// its sessions stay attached, since a thread holds its sessions' attachments. No record is
/// rewritten and no session detached. A thread with child threads is refused
/// ([`refuse_parent`]), and so is a child's name whose parent the other project has not; both are
/// checked again under the commit lock.
///
/// Both threads are [still](Store::still) meanwhile, with the locks of `old`'s sessions taken in
/// both projects. A session attached to a thread of the other project too stops the move, since
/// it would leave the session attached to two threads there. The other project's folder gets the
/// store's format file and `threads/` if it lacks them. The move is one rename that never
/// replaces, under `~/ai`'s commit lock, once a commit of both projects' folders is asked for
/// ([`repo::ask`]): a crash leaves the thread whole in one of them, and the next commit of
/// `~/ai` holds both. This machine's compactor log follows it, as a [`Rename`] moves it; the lock
/// files stay, as there. The caller makes the commit.
#[derive(Clone, Debug)]
pub struct Move {
    pub old: String,
    pub new: String,
}

impl Move {
    /// Returns the thread in `to`, moved from `from`: two projects' stores in one `~/ai`.
    /// `waiting` hears the name of each compactor it waits for; `refuse` gets the sessions
    /// attached to the thread, by harness and session id, and stops the move with its error.
    /// Both run under the threads' locks.
    pub fn apply(
        self,
        from: &Store,
        to: &Store,
        waiting: impl Fn(&str),
        refuse: impl Fn(&[(String, String)]) -> Result<()>,
    ) -> Result<Thread> {
        let (old, new) = (self.old.as_str(), self.new.as_str());
        let (was, is) = (from.address(old)?, to.address(new)?);
        if from.id() == to.id() {
            bail!(
                "{was} and {is} are threads of one project. To rename it: ai thread rename {old} \
                 {new}"
            );
        }
        let source = from.thread(old)?;
        if !source.exists()? {
            bail!("No thread {was}.");
        }
        let target = to.thread(new)?;
        let taken = format!("Thread {is} already exists.");
        if target.exists()? {
            bail!(taken);
        }
        let belongs = || {
            refuse_parent(from, old, &format!("move {was}"))?;
            match parent(new) {
                Some(p) if !to.thread(p)?.exists()? => bail!(
                    "Thread {is} would be a child of thread {}, which does not exist. Create it \
                     first: ai thread new {p}, run in that project.",
                    to.address(p)?
                ),
                _ => Ok(()),
            }
        };
        belongs()?;
        let still = from.still(&source, Some(&target), Some(to), waiting)?;
        for (harness, session) in &still.attached {
            if let Some(owner) = to.owners(harness, session)?.first() {
                bail!(
                    "Cannot move {was}: its session {harness} {session} is attached to {} too, \
                     and would be attached to two threads there. Detach it from one of them \
                     first: ai thread detach --harness {harness} --session {session}, run in \
                     that thread's project.",
                    to.address(owner)?
                );
            }
        }
        refuse(&still.attached)?;
        file::ensure_format(&repo::git_dir(&to.homes().repo), to.dir(), FORMAT)?;
        let threads = to.dir().join(THREADS);
        fs::create_dir_all(&threads).at(&threads)?;
        let msg = format!("ai thread move {was} {is}");
        relocate(
            from.homes(),
            (&source, &was),
            (&target, &is),
            &taken,
            || {
                belongs()?;
                for s in [from, to] {
                    let rel = s
                        .dir()
                        .strip_prefix(&s.homes().repo)
                        .expect("a project's folder is in the user's repository");
                    repo::ask(&s.homes().repo, rel, &msg)?;
                }
                Ok(())
            },
        )?;
        Ok(target)
    }
}

/// Moves thread `from`, named `old`, to `to`, named `new`, in one rename that never replaces,
/// under `~/ai`'s commit lock, once `ask` has run under it; `taken` is the error when `to`
/// exists. Then moves this machine's compactor log of it, which a warning tells if it cannot:
/// the thread is moved either way. The caller holds both threads [still](Store::still).
fn relocate(
    homes: &Homes,
    (from, old): (&Thread, &str),
    (to, new): (&Thread, &str),
    taken: &str,
    ask: impl FnOnce() -> Result<()>,
) -> Result<()> {
    {
        let _commits = repo::lock(&homes.repo)?;
        ask()?;
        match file::rename_new(from.dir(), to.dir()) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => bail!("{taken}"),
            r => r.at(from.dir())?,
        }
    }
    if let Err(e) = move_log(from, to) {
        eprintln!(
            "Thread {old} is now {new}, but its summariser's log stayed at {}: {}",
            pretty(&from.log_path()),
            error::line(&e)
        );
    }
    Ok(())
}

/// Removes thread `thread`: it leaves the store and `~/ai`'s history keeps it. A thread with
/// child threads is refused ([`refuse_parent`]), before anything is done and again under the
/// commit lock.
///
/// The thread is [still](Store::still) meanwhile. The project's folder is committed first
/// ([`When::Now`]): that commit holds every turn the thread has. A file under the thread that git
/// leaves out stops it before. The thread then moves into `~/ai`'s git directory in one rename,
/// under the commit lock, so no lookup and no commit sees it half gone; [`Removed::delete`]
/// deletes it there. This machine's compactor log moves aside last, so a thread made later under
/// the name starts a log of its own; the thread is removed whether or not the log could move,
/// which a warning tells. The lock files stay, as a rename leaves them.
#[derive(Clone, Debug)]
pub struct Remove {
    pub thread: String,
}

impl Remove {
    /// Returns the removed thread, still to be deleted. `waiting` hears the name of the
    /// compactor it waits for; `refuse` gets the sessions attached to the thread, by harness and
    /// session id, and stops the removal with its error. Both run under the thread's locks.
    pub fn apply(
        self,
        s: &Store,
        waiting: impl Fn(&str),
        refuse: impl Fn(&[(String, String)]) -> Result<()>,
    ) -> Result<Removed> {
        let name = &self.thread;
        let t = s.existing(name)?;
        let belongs = || refuse_parent(s, name, &format!("remove thread {name}"));
        belongs()?;
        let still = s.still(&t, None, None, waiting)?;
        refuse(&still.attached)?;
        let path = s.path_in_repo(&t);
        if let Some(f) = repo::left_out(&s.homes().repo, &path)?.first() {
            bail!(
                "Cannot remove thread {name}: git leaves out {}, so ~/ai's history could not \
                 keep it. Move it out of the thread, then try again.",
                pretty(f)
            );
        }
        Commit {
            msg: format!("ai thread remove {name}: its last state"),
            when: When::Now,
        }
        .apply(s)?;
        let _commits = repo::lock(&s.homes().repo)?;
        belongs()?;
        let commit = repo::head_holding(&s.homes().repo, &path)?;
        let copy = tempfile::Builder::new()
            .prefix("ai-remove-")
            .tempdir_in(repo::git_dir(&s.homes().repo))
            .context("Cannot make a directory to remove the thread in.")?;
        file::rename_new(t.dir(), &copy.path().join(name)).at(t.dir())?;
        if let Err(e) = retire_log(&t) {
            eprintln!(
                "Thread {name} is removed, but its summariser's log stayed at {}: {}",
                pretty(&t.log_path()),
                error::line(&e)
            );
        }
        Ok(Removed {
            commit: commit.map(|c| c.to_string()),
            path,
            copy,
        })
    }
}

/// A thread [`Remove`] took out of the store, waiting in `~/ai`'s git directory to be
/// [deleted](Removed::delete); dropped, it is deleted quietly.
pub struct Removed {
    /// The commit of `~/ai` that holds the thread's last state; `None` when git never recorded
    /// it, as it held no file.
    pub commit: Option<String>,
    /// The thread's path in `~/ai`.
    pub path: PathBuf,
    copy: tempfile::TempDir,
}

impl Removed {
    /// Deletes the thread's files from `~/ai`'s git directory.
    pub fn delete(self) -> Result<()> {
        let at = self.copy.path().to_path_buf();
        self.copy.close().map_err(|e| {
            anyhow!(
                "Cannot delete the removed thread's files in {}: {e}. Delete them yourself.",
                pretty(&at)
            )
        })
    }
}

/// Restores thread `thread` as commit `commit` of `~/ai` holds it, the id [`Remove`] gave; an
/// error if a thread has the name, so one made since is never replaced. A session the thread held
/// attached that another thread holds attached now is detached from the restored one, and named
/// in [`Restored::detached`]. A child thread whose parent the store has not is refused
/// ([`orphan`]), before anything is done and again under the commit lock.
///
/// The thread is written in `~/ai`'s git directory, then moved into place in one rename that
/// never replaces, under the commit lock, with the locks of its attached sessions held.
#[derive(Clone, Debug)]
pub struct Restore {
    pub thread: String,
    pub commit: String,
}

impl Restore {
    /// Returns what it did beyond putting the thread back.
    pub fn apply(self, s: &Store) -> Result<Restored> {
        let (name, commit) = (self.thread.as_str(), self.commit.as_str());
        let t = s.thread(name)?;
        let taken = || {
            anyhow!(
                "Thread {name} exists in this project, and restoring would replace it. Rename it \
                 first: ai thread rename {name} <new name>"
            )
        };
        if t.exists()? {
            return Err(taken());
        }
        orphan(s, name)?;
        ensure(s)?;
        let threads = s.dir().join(THREADS);
        fs::create_dir_all(&threads).at(&threads)?;
        let copy = tempfile::Builder::new()
            .prefix("ai-restore-")
            .tempdir_in(repo::git_dir(&s.homes().repo))
            .context("Cannot make a directory to restore the thread in.")?;
        let staged = t.staged(copy.path().join(name));
        if !repo::checkout(&s.homes().repo, commit, &s.path_in_repo(&t), staged.dir())? {
            bail!(
                "Commit {commit} of {} holds no thread {name} of this project.",
                pretty(&s.homes().repo)
            );
        }
        let attached = staged.attached()?;
        let _sessions = attached
            .iter()
            .map(|(harness, session)| s.session_lock(harness, session))
            .collect::<Result<Vec<_>>>()?;
        let mut detached = Vec::new();
        for (harness, session) in attached {
            let owners = s.owners(&harness, &session)?;
            if let Some(owner) = owners.into_iter().next() {
                put_event(&staged, &harness, &session, State::Detached)?;
                detached.push((harness, session, owner));
            }
        }
        retire_log(&t)?;
        let _commits = repo::lock(&s.homes().repo)?;
        orphan(s, name)?;
        match file::rename_new(staged.dir(), t.dir()) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(taken()),
            r => r.at(t.dir())?,
        }
        Ok(Restored { detached })
    }
}

/// What [`Restore`] did beyond putting the thread back.
#[derive(Debug, PartialEq, Eq)]
pub struct Restored {
    /// Each session the restored thread no longer holds attached, by harness and session id,
    /// with the thread that holds it attached now.
    pub detached: Vec<(String, String, String)>,
}

/// Moves this machine's compactor log of `from` to `to`'s. A log already there is a former
/// thread's of that name, and first moves aside as [`retire_log`] moves it. The caller holds both
/// threads' compactor locks.
fn move_log(from: &Thread, to: &Thread) -> Result<()> {
    retire_log(to)?;
    let path = from.log_path();
    match file::rename_new(&path, &to.log_path()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r.at(&path),
    }
}

/// Moves this machine's compactor log of `t` aside, to `compact.removed-<time>.log` beside it,
/// numbered `-2`, … after the time when that name is taken; the caller holds the compactor's
/// lock.
fn retire_log(t: &Thread) -> Result<()> {
    let from = t.log_path();
    let stamp = Timestamp::now().strftime("%Y%m%dT%H%M%S").to_string();
    for n in 1.. {
        let suffix = match n {
            1 => String::new(),
            n => format!("-{n}"),
        };
        let to = from.with_file_name(format!("compact.removed-{stamp}{suffix}.log"));
        match file::rename_new(&from, &to) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            r => return r.at(&from),
        }
    }
    unreachable!("a free name comes before the numbers run out")
}

/// When a [`Commit`] is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Before [`Commit::apply`] returns, with whatever else the queue holds ([`commit_asked`],
    /// with what `ai.toml` sets where the store was found), waiting for a commit under way: what
    /// a person runs, which tells them of a failure at once.
    Now,
    /// By a committer of its own, started unless one is running ([`repo::commit_later`]),
    /// without waiting for it: what Claude Code's hooks run. Claude Code ends a hook that
    /// outlasts its bound, SIGKILL included, so a commit made in a hook's process can be cut
    /// short with git's lock left behind; the committer is outside the hook's processes once the
    /// hook exits.
    Later,
}

/// Commits the project's folder of `~/ai` as `msg`, `when` it says, leaving the rest of the
/// repository as it is; nothing of the folder if nothing in it changed or it does not exist.
#[derive(Clone, Debug)]
pub struct Commit {
    pub msg: String,
    pub when: When,
}

impl Commit {
    /// Asks for the commit, and with [`When::Now`] makes it.
    pub fn apply(self, s: &Store) -> Result<()> {
        let rel = folder(s)?;
        match self.when {
            When::Now => {
                if let Some(rel) = rel {
                    repo::ask(&s.homes().repo, &rel, &self.msg)?;
                }
                commit_asked(s.homes(), &s.settings())?;
                Ok(())
            }
            When::Later => match rel {
                Some(rel) => repo::commit_later(s.homes(), s.cwd(), &rel, &self.msg),
                None => Ok(()),
            },
        }
    }
}

/// The project's folder, relative to `~/ai`; `None` while it does not exist.
fn folder(s: &Store) -> Result<Option<PathBuf>> {
    let homes = s.homes();
    let folder = s.project()?.folder(homes)?;
    if !folder.exists() {
        return Ok(None);
    }
    let rel = folder
        .strip_prefix(&homes.repo)
        .expect("a project's folder is in the user's repository");
    Ok(Some(rel.to_path_buf()))
}

/// Makes every commit `~/ai`'s queue holds ([`repo::commit_queued`]), waiting for a commit under
/// way, then starts `git gc` if `settings` say it is due ([`pack`]); how many asks it committed.
pub(super) fn commit_asked(homes: &Homes, settings: &Settings) -> Result<usize> {
    let n = repo::commit_queued(&homes.repo, "ai")?;
    pack(homes, settings);
    Ok(n)
}

/// After a commit to `~/ai`, starts `git gc` on it once the loose objects written since the last
/// one pass `[store] gc-threshold` as `settings` read it ([`repo::gc`]). The commit stands
/// whatever happens here, so a problem is only told: a bad `[store]` table each time, a missing
/// `git` once per process.
fn pack(homes: &Homes, settings: &Settings) {
    static NO_GIT: AtomicBool = AtomicBool::new(false);
    let limit = match Table::read(settings) {
        Ok(t) => t.gc_threshold(),
        Err(e) => {
            eprintln!("Cannot pack {}: {}", pretty(&homes.repo), error::line(&e));
            return;
        }
    };
    match repo::gc(&homes.repo, limit) {
        Ok(Gc::Within | Gc::Started) => {}
        Ok(Gc::NoGit) => {
            if !NO_GIT.swap(true, Ordering::Relaxed) {
                eprintln!(
                    "Cannot pack {}: no git program on PATH. Install git: ai runs git gc on it \
                     once more than [store] gc-threshold of loose objects have been written \
                     since its last one.",
                    pretty(&homes.repo)
                );
            }
        }
        Err(e) => eprintln!("Cannot pack {}: {}", pretty(&homes.repo), error::line(&e)),
    }
}

#[cfg(test)]
mod tests {
    use std::{io::Write, sync::mpsc, thread, time::Duration};

    use super::*;
    use crate::thread::{
        sync::read,
        testing::{
            attach, carry, create, detach, homes, init, init_beside, mv, open, remove, rename,
            sync, waiting_for,
        },
    };

    fn plain() -> String {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude/plain.jsonl");
        fs::read_to_string(fixture).unwrap()
    }

    #[test]
    fn a_newer_sync_waits_for_an_older_one_and_the_thread_keeps_its_progress() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &["dev"]);
        let all = plain();
        let prefix: String = all.split_inclusive('\n').take(3).collect();
        let transcript = dir.path().join("s-1.jsonl");
        fs::write(&transcript, &prefix).unwrap();
        attach("dev", "claude", "s-1", Some(&transcript))
            .apply(&store)
            .unwrap();
        let (captured, observed) = mpsc::channel();
        let (resume, resumed) = mpsc::channel::<()>();
        let path = dir.path().to_path_buf();
        let older = thread::spawn(move || {
            let store = open(&path);
            sync("claude", "s-1", None)
                .apply_with(&store, |harness, session, path| {
                    let transcript = read(harness, session, path)?;
                    captured.send(()).unwrap();
                    resumed.recv_timeout(Duration::from_secs(60)).unwrap();
                    Ok(transcript)
                })
                .unwrap()
        });
        observed.recv_timeout(Duration::from_secs(60)).unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(&transcript)
            .unwrap()
            .write_all(&all.as_bytes()[prefix.len()..])
            .unwrap();
        let path = dir.path().to_path_buf();
        let newer = thread::spawn(move || {
            let store = open(&path);
            sync("claude", "s-1", None).apply(&store).unwrap()
        });
        // The newer sync waits for the session's lock, which the older holds while it reads: the
        // older cannot finish after it and set the session back to what it read.
        waiting_for(&store.session_file("claude", "s-1"), 1);
        resume.send(()).unwrap();
        older.join().unwrap();
        newer.join().unwrap();

        let fresh = tempfile::TempDir::new().unwrap();
        let whole = init(fresh.path(), &["dev"]);
        attach("dev", "claude", "s-1", Some(&transcript))
            .apply(&whole)
            .unwrap();
        let expected = whole.thread("dev").unwrap().snapshot().unwrap();
        let after = store.thread("dev").unwrap().snapshot().unwrap();
        assert_eq!(after.items().unwrap(), expected.items().unwrap());
        assert_eq!(
            after.tip("claude", "s-1").unwrap(),
            expected.tip("claude", "s-1").unwrap()
        );
    }

    #[test]
    fn a_sync_under_way_finishes_into_its_thread_before_the_thread_is_renamed() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &["dev"]);
        let all = plain();
        let prefix: String = all.split_inclusive('\n').take(3).collect();
        let transcript = dir.path().join("s-1.jsonl");
        fs::write(&transcript, &prefix).unwrap();
        attach("dev", "claude", "s-1", Some(&transcript))
            .apply(&store)
            .unwrap();
        fs::write(&transcript, &all).unwrap();
        let (paused, observed) = mpsc::channel();
        let (resume, resumed) = mpsc::channel::<()>();
        let path = dir.path().to_path_buf();
        let syncing = thread::spawn(move || {
            sync("claude", "s-1", None).apply_with(&open(&path), |harness, session, path| {
                let transcript = read(harness, session, path)?;
                paused.send(()).unwrap();
                resumed.recv_timeout(Duration::from_secs(60)).unwrap();
                Ok(transcript)
            })
        });
        observed.recv_timeout(Duration::from_secs(60)).unwrap();
        let path = dir.path().to_path_buf();
        let renaming = thread::spawn(move || {
            rename("dev", "reviewer")
                .apply(&open(&path), |_| {})
                .map(|t| t.name().to_string())
        });
        waiting_for(&store.session_file("claude", "s-1"), 1);
        assert!(store.thread("dev").unwrap().exists().unwrap());
        resume.send(()).unwrap();
        let synced = syncing.join().unwrap().unwrap();
        assert!(matches!(synced, Synced::Attached { thread, .. } if thread == "dev"));
        assert_eq!(renaming.join().unwrap().unwrap(), "reviewer");

        let fresh = tempfile::TempDir::new().unwrap();
        let whole = init(fresh.path(), &["dev"]);
        attach("dev", "claude", "s-1", Some(&transcript))
            .apply(&whole)
            .unwrap();
        let expected = whole.thread("dev").unwrap().snapshot().unwrap();
        let after = store.thread("reviewer").unwrap().snapshot().unwrap();
        assert_eq!(after.items().unwrap(), expected.items().unwrap());
        let again = sync("claude", "s-1", None).apply(&store).unwrap();
        assert!(
            matches!(&again, Synced::Attached { thread, added } if thread == "reviewer" && added.is_empty()),
            "{again:?}"
        );
    }

    #[test]
    fn concurrent_attachments_have_one_owner_and_detach_clears_it() {
        let dir = tempfile::TempDir::new().unwrap();
        init(dir.path(), &["one", "two"]);
        let start = std::sync::Arc::new(std::sync::Barrier::new(3));
        let mut workers = Vec::new();
        for name in ["one", "two"] {
            let path = dir.path().to_path_buf();
            let start = start.clone();
            workers.push(thread::spawn(move || {
                let store = open(&path);
                start.wait();
                attach(name, "claude", "s-1", None).apply(&store)
            }));
        }
        start.wait();
        let results: Vec<_> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        let error = results.into_iter().find_map(Result::err).unwrap();
        assert!(error.to_string().contains("Run ai thread detach"));

        let store = open(dir.path());
        let (owner, binding) = store.attached("claude", "s-1").unwrap().unwrap();
        assert!(binding.is_attached());
        assert_eq!(
            detach("claude", "s-1").apply(&store).unwrap(),
            [owner.name()]
        );
        assert!(store.attached("claude", "s-1").unwrap().is_none());
        assert!(detach("claude", "s-1").apply(&store).unwrap().is_empty());
        let b = owner.snapshot().unwrap().binding("claude", "s-1").unwrap();
        assert!(b.is_some_and(|b| !b.is_attached()));
    }

    #[test]
    fn recorded_source_and_projection_use_the_same_captured_bytes() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &["dev"]);
        let all = plain();
        let original: String = all.split_inclusive('\n').take(3).collect();
        let path = dir.path().join("s-1.jsonl");
        fs::write(&path, &original).unwrap();

        attach("dev", "claude", "s-1", Some(&path))
            .apply_with(&store, |harness, session, path| {
                let captured = read(harness, session, path)?;
                fs::write(path.unwrap(), &all).unwrap();
                Ok(captured)
            })
            .unwrap();

        let snapshot = store.thread("dev").unwrap().snapshot().unwrap();
        assert_eq!(snapshot.len().unwrap(), 1);
        let versions = snapshot.versions().unwrap();
        let v = versions
            .iter()
            .find(|v| v.read.path == source::real(&path))
            .unwrap();
        assert_eq!(
            (v.read.len, v.read.sha256.as_str()),
            (
                original.len() as u64,
                crate::file::sha256(original.as_bytes()).as_str()
            ),
            "the recorded bytes must be the parsed observation's"
        );
        assert!(!store.dir().join("threads/dev/sources").exists());
        assert_ne!(fs::read(path).unwrap(), original.as_bytes());
    }

    #[test]
    fn detach_keeps_entries_written_since_the_last_sync() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &["dev"]);
        let all = plain();
        let transcript = dir.path().join("s-1.jsonl");
        let prefix: String = all.split_inclusive('\n').take(3).collect();
        fs::write(&transcript, prefix).unwrap();
        attach("dev", "claude", "s-1", Some(&transcript))
            .apply(&store)
            .unwrap();
        let len = |c: &Store| c.thread("dev").unwrap().snapshot().unwrap().len().unwrap();
        let before = len(&store);
        fs::write(&transcript, &all).unwrap();
        assert_eq!(detach("claude", "s-1").apply(&store).unwrap(), ["dev"]);
        assert!(len(&store) > before);
        assert!(store.attached("claude", "s-1").unwrap().is_none());
    }

    #[test]
    fn only_create_makes_a_thread() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &[]);
        let e = attach("dev", "claude", "s-1", None)
            .apply(&store)
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            "No thread dev in this project. Create it: ai thread new dev"
        );
        assert!(store.threads().unwrap().is_empty());
        assert!(store.attached("claude", "s-1").unwrap().is_none());
        create("dev").apply(&store).unwrap();
        let Err(e) = create("dev").apply(&store) else {
            panic!("created twice")
        };
        assert_eq!(e.to_string(), "Thread dev already exists in this project.");
        attach("dev", "claude", "s-1", None).apply(&store).unwrap();
    }

    /// Two checkouts of one project, named by their directories, open its threads before any
    /// folder is claimed for it: once one has claimed a folder under its name, the other makes no
    /// thread in a folder under its own, which would hold no id and be found by no command.
    #[test]
    fn a_thread_is_made_in_no_folder_but_the_one_claimed() {
        let dir = tempfile::TempDir::new().unwrap();
        let homes = homes(dir.path());
        let [one, two] = ["one", "two"].map(|name| {
            let at = dir.path().join(name);
            fs::create_dir(&at).unwrap();
            let toml = "[project]\nid = \"project_01h455vb4pex5vsknk084sn02q\"\n";
            fs::write(at.join("ai.toml"), toml).unwrap();
            Store::find_in(&homes, &at).unwrap().unwrap()
        });
        create("dev").apply(&one).unwrap();
        let Err(e) = create("docs").apply(&two) else {
            panic!("a thread is made in a folder that holds no id");
        };
        let e = e.to_string();
        assert!(
            e.contains("projects/one") && e.contains("Run the command again"),
            "{e}"
        );
        assert!(!two.dir().exists());

        let two = Store::find_in(&homes, &dir.path().join("two"))
            .unwrap()
            .unwrap();
        create("docs").apply(&two).unwrap();
        assert!(one.thread("docs").unwrap().exists().unwrap());
    }

    #[test]
    fn a_failed_catch_up_still_detaches() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &["dev"]);
        attach("dev", "claude", "s-1", None).apply(&store).unwrap();
        let e = detach("claude", "s-1")
            .apply_with(&store, |_, _, _| bail!("unreadable"))
            .unwrap_err();
        let e = crate::error::line(&e);
        assert!(
            e.contains("Detached from dev without its newest entries"),
            "{e}"
        );
        assert!(store.attached("claude", "s-1").unwrap().is_none());
    }

    #[test]
    fn a_failed_catch_up_still_carries() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &["dev"]);
        let transcript = dir.path().join("s-1.jsonl");
        fs::write(&transcript, plain()).unwrap();
        attach("dev", "claude", "s-1", Some(&transcript))
            .apply(&store)
            .unwrap();
        let tip = |s: &str| {
            let snap = store.thread("dev").unwrap().snapshot().unwrap();
            snap.binding("claude", s).unwrap().map(|b| (b.graft, b.tip))
        };
        let e = carry("claude", "s-1", "s-2", None)
            .apply_with(&store, |_, _, _| bail!("unreadable"))
            .unwrap_err();
        let e = crate::error::line(&e);
        assert!(
            e.contains("Attached to dev without the newest entries of session s-1: unreadable"),
            "{e}"
        );
        let from = tip("s-1").unwrap().1;
        assert!(from.is_some());
        assert_eq!(tip("s-2"), Some((from, None)));
        assert_eq!(
            carry("claude", "s-9", "s-3", None).apply(&store).unwrap(),
            None
        );
        assert_eq!(tip("s-3"), None);
    }

    /// Starts an attach of `s-1` to `dev` and `other`, a rename, move or removal of `dev`, so both
    /// wait for `dev`'s writer's lock, then lets them go; returns the attach's outcome.
    fn attach_beside(dir: &Path, other: impl FnOnce(Store) + Send + 'static) -> Result<Attached> {
        let store = open(dir);
        let transcript = dir.join("s-1.jsonl");
        fs::write(&transcript, plain()).unwrap();
        let dev = store.thread("dev").unwrap();
        let writing = dev.writer().unwrap();
        let (read_done, observed) = mpsc::channel();
        let path = dir.to_path_buf();
        let attaching = thread::spawn(move || {
            attach("dev", "claude", "s-1", Some(&transcript)).apply_with(&open(&path), |h, s, p| {
                let t = read(h, s, p)?;
                read_done.send(()).unwrap();
                Ok(t)
            })
        });
        observed.recv_timeout(Duration::from_secs(60)).unwrap();
        let path = dir.to_path_buf();
        let moving = thread::spawn(move || other(open(&path)));
        waiting_for(&dev.writer_file(), 2);
        drop(writing);
        let attached = attaching.join().unwrap();
        moving.join().unwrap();
        attached
    }

    #[test]
    fn an_attach_beside_a_rename_ends_attached_to_the_renamed_thread_or_writes_nothing() {
        for _ in 0..10 {
            let dir = tempfile::TempDir::new().unwrap();
            init(dir.path(), &["dev"]);
            let attached = attach_beside(dir.path(), |s| {
                rename("dev", "reviewer").apply(&s, |_| {}).unwrap();
            });
            let store = open(dir.path());
            let owner = store.owner("claude", "s-1").unwrap();
            let snap = store.thread("reviewer").unwrap().snapshot().unwrap();
            match attached {
                Ok(a) => {
                    assert_eq!(a.thread, "dev");
                    assert_eq!(owner.as_deref(), Some("reviewer"));
                    assert!(snap.len().unwrap() > 0);
                }
                Err(e) => {
                    assert!(e.to_string().contains("renamed or removed"), "{e:#}");
                    assert_eq!(owner, None);
                    assert_eq!(snap.track("claude", "s-1").unwrap(), None);
                    assert_eq!(snap.len().unwrap(), 0);
                }
            }
        }
    }

    #[test]
    fn an_attach_beside_a_move_ends_attached_to_the_moved_thread_or_writes_nothing() {
        for _ in 0..10 {
            let dir = tempfile::TempDir::new().unwrap();
            init(dir.path(), &["dev"]);
            init_beside(dir.path(), "b", &[]);
            let named = |dir: &Path| Store::named(&homes(dir), "b", dir).unwrap();
            let path = dir.path().to_path_buf();
            let attached = attach_beside(dir.path(), move |s| {
                mv("dev", "moved")
                    .apply(&s, &named(&path), |_| {}, |_| Ok(()))
                    .unwrap();
            });
            let (from, to) = (open(dir.path()), named(dir.path()));
            assert_eq!(from.owner("claude", "s-1").unwrap(), None);
            let owner = to.owner("claude", "s-1").unwrap();
            let snap = to.thread("moved").unwrap().snapshot().unwrap();
            match attached {
                Ok(a) => {
                    assert_eq!(a.thread, "dev");
                    assert_eq!(owner.as_deref(), Some("moved"));
                    assert!(snap.len().unwrap() > 0);
                }
                Err(e) => {
                    assert!(e.to_string().contains("renamed or removed"), "{e:#}");
                    assert_eq!(owner, None);
                    assert_eq!(snap.track("claude", "s-1").unwrap(), None);
                    assert_eq!(snap.len().unwrap(), 0);
                }
            }
        }
    }

    #[test]
    fn an_attach_beside_a_removal_is_heard_by_it_or_writes_nothing() {
        for _ in 0..10 {
            let dir = tempfile::TempDir::new().unwrap();
            init(dir.path(), &["dev"]);
            let (heard, hearing) = mpsc::channel();
            let attached = attach_beside(dir.path(), move |s| {
                let removed = remove("dev").apply(
                    &s,
                    |_| {},
                    |sessions| match sessions {
                        [] => Ok(()),
                        _ => bail!("attached"),
                    },
                );
                heard.send(removed.map(|r| r.commit).ok()).unwrap();
            });
            let removed = hearing.recv().unwrap();
            let store = open(dir.path());
            match attached {
                Ok(_) => {
                    assert_eq!(removed, None, "the removal missed the attached session");
                    assert_eq!(
                        store.owner("claude", "s-1").unwrap().as_deref(),
                        Some("dev")
                    );
                }
                Err(e) => {
                    assert!(e.to_string().contains("renamed or removed"), "{e:#}");
                    assert_eq!(removed, Some(None), "the removed thread held something");
                    assert!(!store.thread("dev").unwrap().exists().unwrap());
                }
            }
        }
    }

    #[test]
    fn detach_clears_a_session_attached_to_two_threads() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &["one", "two"]);
        let transcript = dir.path().join("s-1.jsonl");
        fs::write(&transcript, plain()).unwrap();
        attach("one", "claude", "s-1", Some(&transcript))
            .apply(&store)
            .unwrap();
        let two = store.thread("two").unwrap();
        put_event(&two, "claude", "s-1", State::Attached).unwrap();

        let told = "Session claude s-1 is attached to one and two. Detach it, which detaches it \
                    from each (ai thread detach --harness claude --session s-1), then attach it \
                    to one.";
        assert_eq!(
            sync("claude", "s-1", None)
                .apply(&store)
                .unwrap_err()
                .to_string(),
            told
        );
        let e = attach("two", "claude", "s-1", None)
            .apply(&store)
            .unwrap_err();
        assert_eq!(e.to_string(), told);

        assert_eq!(
            detach("claude", "s-1").apply(&store).unwrap(),
            ["one", "two"]
        );
        assert!(store.attached("claude", "s-1").unwrap().is_none());
        assert_eq!(
            sync("claude", "s-1", None).apply(&store).unwrap(),
            Synced::NotAttached
        );
        attach("two", "claude", "s-1", None).apply(&store).unwrap();
        let (owner, _) = store.attached("claude", "s-1").unwrap().unwrap();
        assert_eq!(owner.name(), "two");
    }

    #[test]
    fn a_transcript_path_that_names_no_file_never_replaces_one_that_does() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &["dev"]);
        let transcript = |s: &str| {
            let snap = store.thread("dev").unwrap().snapshot().unwrap();
            snap.binding("claude", s).unwrap().unwrap().transcript
        };
        let ran = dir.path().join("ran/projects/-repo");
        fs::create_dir_all(&ran).unwrap();
        let real = ran.join("s-1.jsonl");
        fs::write(&real, plain()).unwrap();
        attach("dev", "claude", "s-1", Some(&real))
            .apply(&store)
            .unwrap();
        // Claude Code names the file a resumed session would have in the folder of the directory
        // it now runs in, while it goes on writing the one it ran in.
        let elsewhere = dir.path().join("ran/projects/-repo-worktree");
        fs::create_dir_all(&elsewhere).unwrap();
        let absent = elsewhere.join("s-1.jsonl");

        let synced = sync("claude", "s-1", Some(&absent)).apply(&store).unwrap();
        assert!(
            matches!(&synced, Synced::Attached { thread, added }
                if thread == "dev" && added.is_empty() && added.unheld.is_empty()),
            "nothing is new, and nothing the thread read is gone: {synced:?}"
        );
        assert_eq!(transcript("s-1"), Some(source::real(&real)));
        attach("dev", "claude", "s-1", Some(&absent))
            .apply(&store)
            .unwrap();
        assert_eq!(transcript("s-1"), Some(source::real(&real)));
        let mut more = plain();
        more.push_str(&plain().replace("\"uuid\":\"", "\"uuid\":\"more-"));
        fs::write(&real, more).unwrap();
        let synced = sync("claude", "s-1", Some(&absent)).apply(&store).unwrap();
        assert!(
            matches!(&synced, Synced::Attached { added, .. } if !added.items.is_empty()),
            "the recorded transcript is read: {synced:?}"
        );

        let gone = ran.join("s-2.jsonl");
        attach("dev", "claude", "s-2", Some(&gone))
            .apply(&store)
            .unwrap();
        assert_eq!(transcript("s-2"), Some(source::real(&gone)));
        sync("claude", "s-2", Some(&absent)).apply(&store).unwrap();
        assert_eq!(
            transcript("s-2"),
            Some(source::real(&absent)),
            "where neither names a file, the path given is recorded, as before"
        );
    }

    #[test]
    fn a_session_keeps_the_configuration_directory_its_transcript_names() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &["dev"]);
        let config = |s: &str| {
            let snap = store.thread("dev").unwrap().snapshot().unwrap();
            snap.binding("claude", s).unwrap().unwrap().config
        };
        let work = dir.path().join("work");
        let project = work.join("projects/-repo");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("s-1.jsonl"), plain()).unwrap();
        attach("dev", "claude", "s-1", Some(&project.join("s-1.jsonl")))
            .apply(&store)
            .unwrap();
        assert_eq!(config("s-1"), Some(work.clone()));
        sync("claude", "s-1", None).apply(&store).unwrap();
        assert_eq!(config("s-1"), Some(work.clone()));

        let loose = dir.path().join("s-2.jsonl");
        fs::write(&loose, plain()).unwrap();
        attach("dev", "claude", "s-2", Some(&loose))
            .apply(&store)
            .unwrap();
        assert_eq!(config("s-2"), None);
        let moved = dir.path().join("other/projects/-repo");
        fs::create_dir_all(&moved).unwrap();
        fs::copy(&loose, moved.join("s-2.jsonl")).unwrap();
        sync("claude", "s-2", Some(&moved.join("s-2.jsonl")))
            .apply(&store)
            .unwrap();
        assert_eq!(config("s-2"), Some(dir.path().join("other")));
    }

    #[test]
    fn a_session_of_a_harness_ai_does_not_know_is_not_attached_with_a_transcript() {
        let dir = tempfile::TempDir::new().unwrap();
        let store = init(dir.path(), &["dev"]);
        let path = dir.path().join("work/projects/-repo/p-1.jsonl");
        let e = attach("dev", "gemini", "p-1", Some(&path))
            .apply_with(&store, |_, _, _| Ok(Transcript::default()))
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            "'gemini' is not a harness ai knows: claude, codex or pi.",
            "its configuration folder is unknown, even where its transcript reads"
        );
        let snap = store.thread("dev").unwrap().snapshot().unwrap();
        assert_eq!(snap.binding("gemini", "p-1").unwrap(), None);
    }
}
