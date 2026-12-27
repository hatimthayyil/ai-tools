//! The git repositories the stores are kept in, `~/ai` and the notes' folder: making them,
//! committing to them, packing them, and reading files back from their commits. It writes git
//! directories, which are no store's, outside the stores' operations; a store's files it writes
//! only into the folder [`checkout`] is given.

use std::{
    collections::HashSet,
    env, fs,
    io::{self, Write},
    os::unix::{fs::OpenOptionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use gix::{
    ObjectId,
    bstr::{BStr, ByteSlice},
};
use ignore::WalkBuilder;
use serde::{Deserialize, Serialize};

use crate::{
    error,
    file::{self, AtPath, pretty},
    git, log,
    settings_file::Homes,
    tell::tell,
    text::{quote, word},
};

const GIT: &str = ".git";
const LOCK: &str = "ai-commit.lock";
/// In the git directory: a file for each commit [`ask`] queued and none has made yet.
const QUEUE: &str = "ai-queue";
/// In the git directory: held by the process making the commits [`ask`] queued.
const COMMITTER: &str = "ai-committer.lock";
/// In the git directory: why the last commit of the queue failed; gone once one succeeds.
const FAILED: &str = "ai-commit-failed";
/// In the git directory: what a committer [`spawn_committer`] started printed.
const COMMITTER_LOG: &str = "ai-committer.log";
/// In the git directory: the newest modification time among the loose objects [`gc`] counted when
/// it last started `git gc`, in nanoseconds since the epoch.
const GC_MARK: &str = "ai-gc";
/// In the git config: the name of the hook that refuses a commit by hand ([`guard`]).
const GUARD: &str = "ai-guard";
/// The events [`GUARD`] runs on: the commits of `git commit` and of `git merge`.
const GUARD_EVENTS: [&str; 2] = ["pre-commit", "pre-merge-commit"];
/// What [`GUARD`] runs, with no `ai` on PATH.
const GUARD_COMMAND: &str = "echo '~/ai is committed by ai, not by hand.' >&2; exit 1";
/// In the git config: which of the files git writes it syncs to disk before it goes on ([`sync`]).
const FSYNC: &str = "core.fsync";
/// The [`FSYNC`] that syncs every one of them: a commit's objects, the index and the refs.
const FSYNC_ALL: &str = "all";
/// The `git commit` of `ai`'s own commits: it skips the hooks [`GUARD`] is one of, and signs
/// nothing.
const COMMIT: [&str; 4] = ["commit", "--quiet", "--no-verify", "--no-gpg-sign"];

/// Whether `dir` is a git repository: it holds a `.git` directory.
pub fn exists(dir: &Path) -> bool {
    git_dir(dir).is_dir()
}

/// The git directory of the repository at `dir`.
pub fn git_dir(dir: &Path) -> PathBuf {
    dir.join(GIT)
}

/// The lock [`commit_paths`] takes: holding it keeps every commit `ai` makes in `dir` waiting.
/// git knows nothing of it; git's own locks keep `ai` and git apart.
pub fn lock(dir: &Path) -> Result<file::Lock> {
    file::lock(&git_dir(dir).join(LOCK))
}

/// A commit [`ask`] queued: what is under `path`, relative to the repository, as `msg`.
#[derive(Serialize, Deserialize)]
struct Ask {
    path: String,
    msg: String,
}

/// Asks for what is under `rel`, relative to the repository at `dir`, to be committed as `msg`,
/// by queueing it for [`commit_queued`] in the git directory. Each ask is a file of its own,
/// named by when it was made and written whole before one rename shows it, so none is read half
/// written and none replaces another.
pub fn ask(dir: &Path, rel: &Path, msg: &str) -> Result<()> {
    let queue = git_dir(dir).join(QUEUE);
    fs::create_dir_all(&queue).at(&queue)?;
    let path = rel
        .to_str()
        .with_context(|| format!("{} is not UTF-8.", pretty(rel)))?
        .trim_end_matches('/')
        .to_string();
    let mut f = tempfile::Builder::new()
        .prefix(".")
        .tempfile_in(&queue)
        .at(&queue)?;
    let ask = Ask {
        path,
        msg: msg.into(),
    };
    serde_json::to_writer(&mut f, &ask)?;
    let made = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let suffix = f.path().file_name().and_then(|n| n.to_str()).unwrap_or("");
    let to = queue.join(format!("{made:020}{suffix}"));
    f.persist_noclobber(&to).map_err(|e| e.error).at(&to)?;
    Ok(())
}

/// The files of the asks queued in the repository at `dir`, in no order: those [`ask`] has
/// shown, not one still being written.
fn queued(dir: &Path) -> Result<Vec<PathBuf>> {
    let queue = git_dir(dir).join(QUEUE);
    let mut found = Vec::new();
    for e in read_dir_if(&queue)? {
        let p = e.at(&queue)?.path();
        if p.file_name()
            .is_some_and(|n| !n.as_encoded_bytes().starts_with(b"."))
        {
            found.push(p);
        }
    }
    Ok(found)
}

/// The asks queued in the repository at `dir`, oldest first, each with its file. One whose file
/// a committer removed meanwhile is left out: it is committed.
fn asked(dir: &Path) -> Result<Vec<(PathBuf, Ask)>> {
    let mut found = Vec::new();
    for p in queued(dir)? {
        let bytes = match fs::read(&p) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e).at(&p),
        };
        let ask = serde_json::from_slice(&bytes)
            .with_context(|| format!("{} is not an ask ai wrote.", pretty(&p)))?;
        found.push((p, ask));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

/// Whether a process holds the lock [`commit_queued`] commits under: one that will look at the
/// queue again before it ends.
pub fn committing(dir: &Path) -> Result<bool> {
    file::held(&git_dir(dir).join(COMMITTER))
}

/// Makes the commits [`ask`] queued in the repository at `dir`, by the user's git identity,
/// else `me`: every ask found as one [`commit_paths`] of their paths, its message theirs in the
/// order they were asked, then again until none is left; how many asks it committed. It commits
/// holding the committer lock, waiting for another committer to let go of it first. An ask's
/// file goes only once its commit is made, so a committer cut short leaves its asks for the
/// next.
///
/// It guards the repository ([`guard`]) before it commits. An ask queued while the lock is held
/// may start no committer of its own ([`committing`]), so once this lets go of the lock, it looks
/// at the queue again. A failure is recorded for [`failed`] and stops it, leaving what it failed
/// on queued; a success clears the record.
pub fn commit_queued(dir: &Path, me: &str) -> Result<usize> {
    let mut n = 0;
    loop {
        let held = file::lock(&git_dir(dir).join(COMMITTER))?;
        let done = guard(dir).and_then(|()| commit_queue(dir, me));
        record(dir, done.as_ref().err())?;
        n += done?;
        drop(held);
        if queued(dir)?.is_empty() {
            return Ok(n);
        }
    }
}

/// [`commit_queued`]'s commits, under its lock.
fn commit_queue(dir: &Path, me: &str) -> Result<usize> {
    let mut n = 0;
    loop {
        let asks = asked(dir)?;
        if asks.is_empty() {
            return Ok(n);
        }
        let mut paths: Vec<&str> = Vec::new();
        let mut msgs: Vec<&str> = Vec::new();
        for (_, a) in &asks {
            if !paths.contains(&a.path.as_str()) {
                paths.push(&a.path);
            }
            if !msgs.contains(&a.msg.as_str()) {
                msgs.push(&a.msg);
            }
        }
        let rels: Vec<&Path> = paths.iter().map(Path::new).collect();
        commit_paths(dir, &rels, me, &msgs.join("; ")).with_context(|| {
            let names: Vec<String> = paths.iter().map(|p| pretty(&dir.join(p))).collect();
            format!("Cannot commit {}", names.join(", "))
        })?;
        for (p, _) in &asks {
            fs::remove_file(p).at(p)?;
        }
        n += asks.len();
    }
}

/// Records why [`commit_queued`] failed for [`failed`]; with no error, clears the record.
fn record(dir: &Path, failure: Option<&anyhow::Error>) -> Result<()> {
    let path = git_dir(dir).join(FAILED);
    let Some(e) = failure else {
        return match fs::remove_file(&path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e).at(&path),
            _ => Ok(()),
        };
    };
    file::replace(&path, format!("{}\n", error::line(e)).as_bytes())
}

/// Why the last commit of the queue of the repository at `dir` failed, unless one has
/// succeeded since: what it asked for waits there, uncommitted.
pub fn failed(dir: &Path) -> Result<Option<String>> {
    let path = git_dir(dir).join(FAILED);
    match fs::read_to_string(&path) {
        Ok(why) => Ok(Some(why.trim_end().to_string())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).at(&path),
    }
}

/// Tells ([`tell`]) why the last commit of `~/ai` failed, while no commit has succeeded since:
/// what the store's events wrote since waits uncommitted.
pub fn tell_failed(homes: &Homes) {
    match failed(&homes.repo) {
        Ok(None) => {}
        Ok(Some(why)) => tell(format!(
            "The last commit of ~/ai failed, so what ai wrote since waits uncommitted: {why} \
             Once that is fixed, the next event commits it, or run: ai commit"
        )),
        Err(e) => tell(format!(
            "Cannot read whether the last commit of ~/ai failed: {}",
            error::line(&e)
        )),
    }
}

/// Asks for `rel`, a path of `~/ai` relative to it, to be committed as `msg` by a committer of
/// its own, started in `cwd` unless one is running ([`spawn_committer`]), and returns without
/// waiting for it.
pub fn commit_later(homes: &Homes, cwd: &Path, rel: &Path, msg: &str) -> Result<()> {
    ask(&homes.repo, rel, msg)?;
    if !committing(&homes.repo)? {
        spawn_committer(homes, cwd)?;
    }
    Ok(())
}

/// Starts `ai commit` on `homes` in `cwd`, detached: in a session and process group of its own,
/// with no stdin or stdout and stderr appended to `~/ai/.git/ai-committer.log`, so it holds none
/// of the caller's pipes and outlives it. It reads `ai.toml` from `cwd`.
fn spawn_committer(homes: &Homes, cwd: &Path) -> Result<()> {
    let exe = env::current_exe().context("Cannot find this ai to start a commit.")?;
    let log = git_dir(&homes.repo).join(COMMITTER_LOG);
    let mut c = Command::new(exe);
    homes
        .name_to(&mut c)
        .arg("commit")
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log::open(&log)?);
    // SAFETY: setsid is async-signal-safe, and the closure touches no other state.
    unsafe {
        c.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    c.spawn().context("Cannot start a commit of ~/ai.")?;
    Ok(())
}

/// Makes `dir` a git repository unless it is one. `.git` is made beside `dir` and renamed in,
/// so parallel callers never see half a repository.
pub fn create(dir: &Path) -> Result<()> {
    create_as(dir, |_| Ok(()))
}

/// Makes `dir` a git repository unless it is one, as [`create`] does; `set_up` is given the new
/// repository, in its temporary directory, before its `.git` is renamed in, so that no caller
/// ever sees it without what `set_up` does.
fn create_as(dir: &Path, set_up: fn(&Path) -> Result<()>) -> Result<()> {
    if exists(dir) {
        return Ok(());
    }
    fs::create_dir_all(dir).at(dir)?;
    let up = dir.parent().filter(|p| !p.as_os_str().is_empty());
    let tmp = tempfile::Builder::new()
        .prefix(".ai-init")
        .tempdir_in(up.unwrap_or(Path::new(".")))
        .context("Cannot create a temporary directory.")?;
    gix::init(tmp.path())?;
    set_up(tmp.path())?;
    let git = dir.join(GIT);
    match fs::rename(tmp.path().join(GIT), &git) {
        Err(_) if exists(dir) => Ok(()),
        r => r.at(&git),
    }
}

/// Whether [`ensure`] would make `dir` a git repository or find it one: an error for a directory
/// holding files but no repository, since what it holds is someone's.
pub fn ensurable(dir: &Path) -> Result<()> {
    if exists(dir) {
        return Ok(());
    }
    ensurable_missing(dir)
}

/// Whether `dir`, where [`exists`] has just found no git repository, may become one: an error
/// for a directory holding files. Another process may have made the repository since, and its
/// `.git` is then among those files: the repository is looked for again, after the directory is
/// read, since a repository once made stays ([`create`] renames its `.git` in whole).
fn ensurable_missing(dir: &Path) -> Result<()> {
    match fs::read_dir(dir).map(|mut entries| entries.next().is_some()) {
        Ok(true) if exists(dir) => Ok(()),
        Ok(true) => bail!(
            "{} holds files but is not a git repository. Make it one (git init {}) or move it \
             aside: ai keeps its memory and threads there.",
            pretty(dir),
            dir.display()
        ),
        Ok(false) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).at(dir),
    }
}

/// Makes `dir` a git repository unless it is one, guards it ([`guard`]) and has git sync what it
/// writes there ([`sync`]). An absent or empty directory becomes one; a directory holding files
/// but no repository is refused ([`ensurable`]).
pub fn ensure(dir: &Path) -> Result<()> {
    ensurable(dir)?;
    make(dir)?;
    guard(dir)?;
    sync(dir)
}

/// Makes `dir` a git repository unless it is one, as [`ensure`] does before it configures it.
/// A repository it makes is guarded and synced before its `.git` is renamed in, so that parallel
/// first uses find it configured and none of them waits on the lock of its config, which
/// configuring takes and git waits only a moment for.
fn make(dir: &Path) -> Result<()> {
    create_as(dir, |new| {
        guard(new)?;
        sync(new)
    })
}

/// Writes [`GUARD`] into the git config of the repository at `dir`, unless the config holds it
/// as written, so that git refuses a commit by hand there; `--no-verify` still makes one, as
/// `ai`'s own does ([`COMMIT`]). Of the config, only the `hook.ai-guard` entries change.
fn guard(dir: &Path) -> Result<()> {
    configure(dir, guarded, |config| {
        // A `git commit` beside ai's writes back the index it read before ai's commit, so its
        // retry takes ai's newest changes out of HEAD.
        while config.remove_section("hook", GUARD).is_some() {}
        let mut hook = config.new_section("hook", GUARD)?;
        for event in GUARD_EVENTS {
            hook.push("event", event)?;
        }
        hook.push("command", GUARD_COMMAND)?;
        Ok(())
    })
}

/// Sets [`FSYNC`] to [`FSYNC_ALL`] in the git config of the repository at `dir`, unless it is
/// that, so that every git command there, `ai`'s commits among them, has what it wrote on disk
/// before it says it is done. Of the config, only that entry changes.
fn sync(dir: &Path) -> Result<()> {
    configure(dir, synced, |config| {
        config
            .set_raw_value(FSYNC, FSYNC_ALL)
            .map_err(gix::Error::from)?;
        Ok(())
    })
}

/// Has the git config of the repository at `dir` hold what `holds` looks for, by `edit`, unless
/// it does. It writes under git's `config.lock`, so that it and a `git config` run meanwhile
/// lose none of each other's changes, and syncs the new config to disk before it replaces the
/// old.
fn configure(
    dir: &Path,
    holds: fn(&gix::config::File) -> bool,
    edit: fn(&mut gix::config::File) -> Result<()>,
) -> Result<()> {
    let path = git_dir(dir).join("config");
    if holds(&read_config(&path)?) {
        return Ok(());
    }
    let mut locked = git::lock(&gix::open(dir)?, &path).map_err(gix::Error::from)?;
    let mut config = read_config(&path)?;
    if holds(&config) {
        return Ok(());
    }
    edit(&mut config)?;
    config.write_to(&mut locked).at(&path)?;
    locked.with_mut(|f| f.sync_all()).at(&path)?;
    locked.commit().map_err(|e| e.error).at(&path)?;
    Ok(())
}

/// Whether `config` holds [`GUARD`] as [`guard`] writes it, and no other `hook.ai-guard` entry.
fn guarded(config: &gix::config::File) -> bool {
    let mut ours = config
        .sections_by_name("hook")
        .into_iter()
        .flatten()
        .filter(|s| s.header().subsection_name() == Some(GUARD.into()));
    let (Some(hook), None) = (ours.next(), ours.next()) else {
        return false;
    };
    hook.body().num_values() == GUARD_EVENTS.len() + 1
        && hook.values("event") == GUARD_EVENTS
        && hook.values("command") == [GUARD_COMMAND]
}

/// Whether `config` sets [`FSYNC`] to [`FSYNC_ALL`].
fn synced(config: &gix::config::File) -> bool {
    config.string(FSYNC).is_some_and(|v| v == FSYNC_ALL)
}

/// The git config file at `path`, its includes unread; an empty one when there is no file.
fn read_config(path: &Path) -> Result<gix::config::File> {
    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e).at(path),
    };
    let meta = gix::config::file::Metadata::from(gix::config::Source::Local);
    Ok(gix::config::File::from_bytes_no_includes(
        &bytes,
        meta,
        Default::default(),
    )?)
}

/// What [`gc`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Gc {
    /// The loose objects were within the limit, so nothing started.
    Within,
    /// `git gc` started.
    Started,
    /// No `git` program could be started.
    NoGit,
}

/// The variables that would point git at objects or an index other than the repository's own.
const GIT_ENV: [&str; 5] = [
    "GIT_DIR",
    "GIT_COMMON_DIR",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// `git` run on the git directory `git_dir`, whatever repository its environment names. Of git's
/// settings it reads the repository's alone: no config, ignore file or attributes of the user's
/// or the system's, so none of their hooks, templates, signing or filters.
pub fn git(git_dir: &Path) -> Command {
    let mut c = Command::new("git");
    for k in GIT_ENV {
        c.env_remove(k);
    }
    c.arg("--git-dir")
        .arg(git_dir)
        .args(["-c", "core.excludesFile=/dev/null"])
        .args(["-c", "core.attributesFile=/dev/null"])
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env_remove("GIT_CONFIG_COUNT")
        .env_remove("GIT_CONFIG_PARAMETERS");
    c
}

/// Starts `git gc` on the repository at `dir` once the loose objects written since it last
/// started one pass `limit` bytes, and returns without waiting for it. A commit writes each
/// object whole and loose, so a file that grows is stored whole again by every commit until
/// `git gc` packs it against its earlier versions. git's own `gc --auto` counts loose objects,
/// not their bytes, so it would wait for hundreds of commits. The gc keeps git's default grace
/// before pruning, so objects a commit writes while it runs stay; git's `gc.pid` keeps a second
/// gc from starting meanwhile.
///
/// Objects a gc leaves loose (unreferenced ones a git without cruft packs keeps until they age
/// out, or all of them when it was killed) are older than its start, so they count for nothing
/// and cannot start one gc after another; the next gc takes them with it.
pub fn gc(dir: &Path, limit: u64) -> Result<Gc> {
    let loose = loose(dir, gc_mark(dir)?)?;
    if loose.bytes <= limit {
        return Ok(Gc::Within);
    }
    let child = git(&git_dir(dir))
        .args(["gc", "--quiet"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn();
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
            if let Some(newest) = loose.newest {
                set_gc_mark(dir, newest)?;
            }
            Ok(Gc::Started)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Gc::NoGit),
        Err(e) => Err(e).context("Cannot start git gc."),
    }
}

/// The bytes the repository at `dir` holds in loose objects. A gc running meanwhile may remove
/// what this counts; what it removed counts as nothing.
pub fn loose_bytes(dir: &Path) -> Result<u64> {
    Ok(loose(dir, None)?.bytes)
}

/// What [`loose`] found.
struct Loose {
    /// The bytes of the loose objects modified after the given time, of all of them without one.
    bytes: u64,
    /// The newest modification time among all the loose objects.
    newest: Option<SystemTime>,
}

/// The loose objects of the repository at `dir`, counting those modified after `since`.
fn loose(dir: &Path, since: Option<SystemTime>) -> Result<Loose> {
    let objects = git_dir(dir).join("objects");
    let mut found = Loose {
        bytes: 0,
        newest: None,
    };
    for e in read_dir_if(&objects)? {
        let e = e.at(&objects)?;
        let hex = e
            .file_name()
            .to_str()
            .is_some_and(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        if !hex {
            continue;
        }
        let sub = e.path();
        for o in read_dir_if(&sub)? {
            let o = o.at(&sub)?;
            let m = match o.metadata() {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e).at(&o.path()),
            };
            let at = m.modified().at(&o.path())?;
            if since.is_none_or(|s| at > s) {
                found.bytes += m.len();
            }
            found.newest = found.newest.max(Some(at));
        }
    }
    Ok(found)
}

/// The time [`gc`] last recorded for the repository at `dir`. None when it recorded none, and
/// when the record cannot be a time it wrote (not a number, or later than now, as after the
/// clock was set back): every loose object then counts, and the next gc records anew.
fn gc_mark(dir: &Path) -> Result<Option<SystemTime>> {
    let path = git_dir(dir).join(GC_MARK);
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::InvalidData => return Ok(None),
        Err(e) => return Err(e).at(&path),
    };
    Ok(text
        .trim()
        .parse()
        .ok()
        .and_then(|n| UNIX_EPOCH.checked_add(Duration::from_nanos(n)))
        .filter(|t| *t <= SystemTime::now()))
}

/// Records `newest` as the time [`gc_mark`] returns for the repository at `dir`.
fn set_gc_mark(dir: &Path, newest: SystemTime) -> Result<()> {
    let path = git_dir(dir).join(GC_MARK);
    let nanos = newest
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    fs::write(&path, format!("{nanos}\n")).at(&path)
}

/// The entries of `dir`; none if it does not exist.
fn read_dir_if(dir: &Path) -> Result<Vec<io::Result<fs::DirEntry>>> {
    match fs::read_dir(dir) {
        Ok(d) => Ok(d.collect()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(e).at(dir),
    }
}

/// Commits what is under each of `paths`, relative to the repository at `dir`, as one commit
/// `msg` by the user's git identity, else `me`: the files there now, new, changed and deleted
/// ones alike, as `git add` stages them and `git commit` commits them. Whatever else the index
/// holds stays staged and uncommitted. Paths whose files are as HEAD has them make no commit.
///
/// It holds [`lock`] meanwhile, and has git sync the commit to disk ([`sync`]): once this
/// returns, the commit's objects and the ref moved to it are there. git takes its own locks, so a
/// git command run by hand meanwhile makes this fail or fails itself; any git command that fails
/// fails the commit, leaving in the index what was staged by then.
pub fn commit_paths(dir: &Path, paths: &[&Path], me: &str, msg: &str) -> Result<()> {
    let _held = lock(dir)?;
    sync(dir)?;
    let who = identity(dir, me)?;
    let git = |args: &[&str]| {
        let mut c = git_apart(dir, &who);
        c.args(args);
        c
    };
    // git refuses to add a path that is neither on disk nor in the index.
    let (there, gone): (Vec<&Path>, Vec<&Path>) = paths
        .iter()
        .partition(|p| dir.join(p).symlink_metadata().is_ok());
    if !there.is_empty() {
        run("add", git(&["add", "--all", "--"]).args(&there))?;
    }
    if !gone.is_empty() {
        let rm = ["rm", "-r", "--cached", "--ignore-unmatch", "--quiet", "--"];
        run("rm", git(&rm).args(&gone))?;
    }
    // git refuses to commit a path it holds no file under, and a commit that changes nothing.
    let mut staged = Vec::new();
    for p in paths {
        let out = output(git(&["diff", "--cached", "--quiet", "--"]).arg(p))?;
        match out.status.code() {
            Some(0) => {}
            Some(1) => staged.push(p),
            _ => return Err(failure("diff", &out)),
        }
    }
    if staged.is_empty() {
        return Ok(());
    }
    run("commit", git(&COMMIT).args(["-m", msg, "--"]).args(staged))
}

/// Commits every file of `dir` its `.gitignore` keeps, as one commit `msg` by the user's git
/// identity, else `me`; nothing when they are as HEAD has them. It commits as [`commit_paths`].
pub fn commit(dir: &Path, me: &str, msg: &str) -> Result<()> {
    commit_paths(dir, &[Path::new(".")], me, msg)
}

/// The name and the email commits in the repository at `dir` are made by: the user's git
/// identity, else `me`'s.
fn identity(dir: &Path, me: &str) -> Result<(String, String)> {
    let mut repo = gix::open(dir)?;
    repo.committer_or_set_fallback(me, "ai@localhost")?;
    let who = repo.committer().context("No committer.")??;
    Ok((who.name.to_string(), who.email.to_string()))
}

/// `git` for a commit by `who`, a name and an email, in the repository at `dir`: run there, with
/// each path taken as written, not as a pattern, and as [`git`], none of the user's or the
/// system's settings. It starts no maintenance of git's own after a commit: [`gc`] is what packs
/// the repository.
fn git_apart(dir: &Path, who: &(String, String)) -> Command {
    let mut c = git(&git_dir(dir));
    c.arg("--work-tree")
        .arg(dir)
        .arg("--literal-pathspecs")
        .args(["-c", "maintenance.auto=false"])
        .current_dir(dir);
    for role in ["AUTHOR", "COMMITTER"] {
        c.env(format!("GIT_{role}_NAME"), &who.0)
            .env(format!("GIT_{role}_EMAIL"), &who.1);
    }
    c
}

/// Runs `c`, the git command `name`, which must succeed.
fn run(name: &str, c: &mut Command) -> Result<()> {
    let out = output(c)?;
    match out.status.success() {
        true => Ok(()),
        false => Err(failure(name, &out)),
    }
}

/// What the git command `c` gave, run with no stdin.
fn output(c: &mut Command) -> Result<Output> {
    c.stdin(Stdio::null()).output().map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => {
            anyhow!("No git program on PATH. Install git: ai commits with it.")
        }
        _ => anyhow!(e).context("Cannot run git."),
    })
}

/// The error of the git command `name` that gave `out`: how it ended and what it said, on one
/// line.
fn failure(name: &str, out: &Output) -> anyhow::Error {
    let said = [&out.stderr, &out.stdout].map(|b| String::from_utf8_lossy(b).into_owned());
    let mut said = said
        .iter()
        .flat_map(|s| s.lines())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if !said.ends_with(['.', '!', '?']) {
        said.push('.');
    }
    anyhow!("git {name} failed ({}): {said}", out.status)
}

/// HEAD's commit of the repository at `dir` when its tree holds `rel`, relative to `dir`; `None`
/// when it does not, or there is no commit.
pub fn head_holding(dir: &Path, rel: &Path) -> Result<Option<ObjectId>> {
    let repo = gix::open(dir)?;
    let Some(id) = repo.head()?.id() else {
        return Ok(None);
    };
    let rel = rel
        .to_str()
        .with_context(|| format!("{} is not UTF-8.", pretty(rel)))?;
    let tree = repo.find_commit(id)?.tree()?;
    Ok(tree.lookup_entry_by_path(rel)?.map(|_| id.detach()))
}

/// The command, for a shell, by which the user commits by hand what they did with a project's
/// folders of the repository at `dir`: that `kept`, one they changed or renamed, is as it is now,
/// and that each of `gone`, which they removed or renamed, is no more. `ai` never commits the
/// removal of a folder by itself: one that is missing may only be not here yet, or for now. The
/// command names those paths alone, so nothing else that waits there is committed with them; a path
/// of `gone` the last commit does not hold is left out, since git refuses it.
pub(crate) fn by_hand(dir: &Path, kept: &Path, gone: &[&Path], msg: &str) -> String {
    let paths: Vec<String> = gone
        .iter()
        .filter(|p| matches!(head_holding(dir, p), Ok(Some(_))))
        .chain([&kept])
        .map(|p| word(&p.to_string_lossy()))
        .collect();
    let (git, paths) = (format!("git -C {}", pretty(dir)), paths.join(" "));
    format!(
        "{git} add --all -- {paths} && {git} commit --no-verify -m {} -- {paths}",
        quote(msg)
    )
}

/// Writes the files commit `commit` of the repository at `dir` holds under the directory `rel`,
/// relative to `dir`, into the new directory `to`; `false`, with nothing written, when the
/// commit holds no such directory. `commit` is a commit's whole id.
pub fn checkout(dir: &Path, commit: &str, rel: &Path, to: &Path) -> Result<bool> {
    let repo = gix::open(dir)?;
    let Ok(id) = ObjectId::from_hex(commit.as_bytes()) else {
        bail!("'{commit}' is not a commit's id: give every digit of it.");
    };
    let tree = repo
        .find_commit(id)
        .with_context(|| format!("{} holds no commit {commit}.", pretty(dir)))?
        .tree()?;
    let path = rel
        .to_str()
        .with_context(|| format!("{} is not UTF-8.", pretty(rel)))?;
    let Some(entry) = tree
        .lookup_entry_by_path(path)?
        .filter(|e| e.mode().is_tree())
    else {
        return Ok(false);
    };
    fs::create_dir(to).at(to)?;
    for e in entry
        .object()?
        .into_tree()
        .traverse()
        .breadthfirst
        .files()?
    {
        if e.mode.is_tree() {
            continue;
        }
        let name = path_str(e.filepath.as_ref());
        if !e.mode.is_blob() {
            bail!("{path}/{name} in commit {commit} is not a plain file.");
        }
        let p = to.join(&name);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).at(parent)?;
        }
        let mode = if e.mode.is_executable() { 0o777 } else { 0o666 };
        fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&p)
            .at(&p)?
            .write_all(&repo.find_blob(e.oid)?.data)
            .at(&p)?;
    }
    Ok(true)
}

/// Every path under `rel`, relative to the repository at `dir`, that no commit would hold: what
/// its ignore files leave out, and what is neither a file nor a directory.
pub fn left_out(dir: &Path, rel: &Path) -> Result<Vec<PathBuf>> {
    let kept: HashSet<PathBuf> = files_under(dir, rel)?
        .into_iter()
        .map(|(_, abs)| abs)
        .collect();
    let root = dir.join(rel);
    if !root.exists() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for e in WalkBuilder::new(&root).standard_filters(false).build() {
        let e = e?;
        if e.file_type().is_some_and(|t| t.is_dir()) || kept.contains(e.path()) {
            continue;
        }
        out.push(e.path().to_path_buf());
    }
    out.sort();
    Ok(out)
}

fn path_str(p: &BStr) -> String {
    p.to_str_lossy().into_owned()
}

/// Every file under `rel` in the repository at `dir` that its ignore files keep, by its path
/// relative to `dir`; none if `rel` does not exist.
fn files_under(dir: &Path, rel: &Path) -> Result<Vec<(String, PathBuf)>> {
    let root = dir.join(rel);
    if !root.exists() {
        return Ok(Vec::new());
    }
    let walker = WalkBuilder::new(&root)
        .standard_filters(false)
        .git_ignore(true)
        .git_exclude(true)
        .parents(true)
        .require_git(false)
        .filter_entry(|e| e.file_name() != GIT)
        .build();
    let mut out = Vec::new();
    for e in walker {
        let e = e?;
        if !e.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let rel = e.path().strip_prefix(dir).expect("under the walk's root");
        if let Some(rel) = rel.to_str() {
            out.push((rel.to_string(), e.path().to_path_buf()));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::{
        io::Write,
        os::unix::fs::{MetadataExt, PermissionsExt},
    };

    use super::*;

    /// HEAD's subject and the blob at `path` in its tree.
    fn head(dir: &Path, path: &str) -> (String, String) {
        let repo = gix::open(dir).unwrap();
        let c = repo.head_commit().unwrap();
        let msg = c.message().unwrap().summary().to_string();
        let tree = c.tree().unwrap();
        let id = tree
            .lookup_entry_by_path(path)
            .unwrap()
            .unwrap()
            .object_id();
        let blob = repo.find_blob(id).unwrap().take_data();
        (msg, String::from_utf8(blob).unwrap())
    }

    /// `git args` in the repository at `dir`, which must succeed; its output.
    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("--git-dir")
            .arg(git_dir(dir))
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    /// Waits until the repository at `dir` holds a pack, up to a minute.
    fn packed(dir: &Path) {
        let pack = git_dir(dir).join("objects/pack");
        for _ in 0..600 {
            let found = fs::read_dir(&pack).is_ok_and(|d| {
                d.flatten()
                    .any(|e| e.path().extension().is_some_and(|x| x == "pack"))
            });
            if found {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("no pack in {}", pack.display());
    }

    /// Appends `n` bytes of one line to `p`.
    fn grow(p: &Path, n: usize, tag: usize) {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(p)
            .unwrap();
        writeln!(f, "{tag} {}", "x".repeat(n)).unwrap();
    }

    #[test]
    fn gc_starts_only_once_the_loose_objects_pass_the_limit() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        assert_eq!(loose_bytes(&dir).unwrap(), 0);
        grow(&dir.join("a.jsonl"), 1000, 0);
        commit(&dir, "ai", "one").unwrap();
        let loose = loose_bytes(&dir).unwrap();
        assert!(loose > 0);
        assert_eq!(gc(&dir, loose).unwrap(), Gc::Within);
        assert_eq!(gc(&dir, loose - 1).unwrap(), Gc::Started);
        packed(&dir);
    }

    /// `n` bytes zlib cannot shrink, differing by `seed`.
    fn noise(n: usize, seed: u64) -> Vec<u8> {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 32) as u8
            })
            .collect()
    }

    /// A repository whose gc has run and left loose objects of more than `limit` bytes that no
    /// commit holds, as a git without cruft packs leaves them: the folder to drop, the
    /// repository, and those bytes.
    fn with_leftovers(limit: u64) -> (tempfile::TempDir, PathBuf, u64) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        git(&dir, &["config", "gc.cruftPacks", "false"]);
        grow(&dir.join("a.jsonl"), 1000, 0);
        commit(&dir, "ai", "one").unwrap();
        let held = loose_bytes(&dir).unwrap();
        let stray = tmp.path().join("stray");
        fs::write(&stray, noise(2 * limit as usize, 1)).unwrap();
        git(&dir, &["hash-object", "-w", stray.to_str().unwrap()]);
        let left = loose_bytes(&dir).unwrap() - held;
        assert!(left > limit);

        assert_eq!(gc(&dir, limit).unwrap(), Gc::Started);
        settled(&dir, left);
        (tmp, dir, left)
    }

    /// Waits until a gc has left the repository at `dir` exactly `left` loose bytes and has ended,
    /// so its `gc.pid` turns no later gc away, up to a minute.
    fn settled(dir: &Path, left: u64) {
        for _ in 0..600 {
            if loose_bytes(dir).unwrap() == left && !git_dir(dir).join("gc.pid").exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        panic!("the gc left {} loose bytes", loose_bytes(dir).unwrap());
    }

    /// Commits `n` new bytes zlib cannot shrink to the repository at `dir`, late enough that
    /// their objects are newer than any before them.
    fn commit_noise(dir: &Path, n: usize, seed: u64) {
        std::thread::sleep(Duration::from_millis(50));
        fs::write(dir.join(format!("n{seed}")), noise(n, seed)).unwrap();
        commit(dir, "ai", &format!("n{seed}")).unwrap();
    }

    /// Another process makes the repository after this one finds none and before this one lists
    /// the directory: that `.git` is not someone's files.
    #[test]
    fn a_repository_made_since_the_check_is_ensurable() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ai");
        create(&dir).unwrap();
        ensurable_missing(&dir).unwrap();
    }

    #[test]
    fn a_directory_holding_files_but_no_repository_is_not_ensured() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ai");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("x"), "").unwrap();
        let e = ensure(&dir).unwrap_err().to_string();
        assert!(e.contains("holds files but is not a git repository"), "{e}");
        assert!(!exists(&dir));
    }

    /// Another process's ensure makes the repository and then holds the lock of its config, as
    /// it does while it configures it: an ensure meanwhile finds it configured, and waits on no
    /// lock that could outlast git's wait.
    #[test]
    fn a_repository_another_ensure_made_is_ensured_while_its_config_is_locked() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("ai");
        make(&dir).unwrap();
        let config = git_dir(&dir).join("config");
        let _held = git::lock(&gix::open(&dir).unwrap(), &config).unwrap();
        ensure(&dir).unwrap();
    }

    #[test]
    fn loose_objects_a_gc_left_start_no_second_gc() {
        let limit = 50_000;
        let (_tmp, dir, left) = with_leftovers(limit);
        assert_eq!(gc(&dir, limit).unwrap(), Gc::Within);
        for seed in 2..5 {
            commit_noise(&dir, 1000, seed);
            assert!(loose_bytes(&dir).unwrap() > left);
            assert_eq!(gc(&dir, limit).unwrap(), Gc::Within);
        }
    }

    #[test]
    fn loose_objects_written_since_the_last_gc_start_the_next_past_the_limit() {
        let limit = 50_000;
        let (_tmp, dir, left) = with_leftovers(limit);
        commit_noise(&dir, limit as usize / 2, 2);
        assert_eq!(gc(&dir, limit).unwrap(), Gc::Within);
        commit_noise(&dir, limit as usize, 3);
        assert_eq!(gc(&dir, limit).unwrap(), Gc::Started);
        settled(&dir, left);
        git(&dir, &["fsck", "--strict", "--no-dangling"]);
        assert_eq!(gc(&dir, limit).unwrap(), Gc::Within);
    }

    #[test]
    fn without_a_usable_record_of_the_last_gc_every_loose_object_counts() {
        let limit = 50_000;
        let (_tmp, dir, left) = with_leftovers(limit);
        let mark = git_dir(&dir).join(GC_MARK);
        let recorded = fs::read_to_string(&mark).unwrap();
        assert_eq!(gc(&dir, limit).unwrap(), Gc::Within);

        let later = SystemTime::now() + Duration::from_secs(3600);
        let later = later.duration_since(UNIX_EPOCH).unwrap().as_nanos();
        for bad in ["", "soon\n", &format!("{later}\n")] {
            fs::write(&mark, bad).unwrap();
            assert_eq!(gc_mark(&dir).unwrap(), None, "{bad:?}");
        }
        fs::write(&mark, &recorded).unwrap();
        assert!(gc_mark(&dir).unwrap().is_some());

        commit_noise(&dir, 1000, 2);
        assert_eq!(gc(&dir, limit).unwrap(), Gc::Within);
        fs::remove_file(&mark).unwrap();
        assert_eq!(gc(&dir, limit).unwrap(), Gc::Started);
        assert_ne!(fs::read_to_string(&mark).unwrap(), recorded);
        settled(&dir, left);
    }

    /// A gc reads none of the user's attributes: an attributes file of theirs it cannot read
    /// would make git warn. The run leaves out the attributes file cargo sets for every test, as
    /// the user's environment has none.
    #[test]
    fn gc_reads_none_of_the_users_attributes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        fs::write(dir.join("a"), "a\n").unwrap();
        commit_paths(&dir, &[Path::new("a")], "ai", "a").unwrap();
        let config = tmp.path().join("config");
        let attributes = config.join("git/attributes");
        fs::create_dir_all(attributes.parent().unwrap()).unwrap();
        fs::write(&attributes, "* filter=broken\n").unwrap();
        fs::set_permissions(&attributes, fs::Permissions::from_mode(0o000)).unwrap();
        let out = super::git(&git_dir(&dir))
            .args(["gc", "--quiet"])
            .env("XDG_CONFIG_HOME", &config)
            .env_remove("GIT_CONFIG_COUNT")
            .output()
            .unwrap();
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn commits_made_while_gc_runs_keep_every_object() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        let file = dir.join("t/items.jsonl");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        let t = Path::new("t");
        for i in 0..40 {
            grow(&file, 20_000, i);
            commit_paths(&dir, &[t], "ai", &format!("c{i}")).unwrap();
        }
        let started = Command::new("git")
            .arg("--git-dir")
            .arg(git_dir(&dir))
            .args(["gc", "--quiet"])
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .spawn()
            .unwrap();
        let mut gc = started;
        let mut i = 40;
        loop {
            grow(&file, 20_000, i);
            commit_paths(&dir, &[t], "ai", &format!("c{i}")).unwrap();
            i += 1;
            if gc.try_wait().unwrap().is_some() && i >= 50 {
                break;
            }
        }
        assert!(gc.wait().unwrap().success());
        git(&dir, &["fsck", "--strict", "--no-dangling"]);
        assert_eq!(
            git(&dir, &["rev-list", "--count", "HEAD"]).trim(),
            i.to_string()
        );
        let (msg, text) = head(&dir, "t/items.jsonl");
        assert_eq!(msg, format!("c{}", i - 1));
        assert_eq!(text, fs::read_to_string(&file).unwrap());
    }

    #[test]
    fn a_commit_takes_what_changed_leaves_out_what_is_ignored_and_none_when_nothing_did() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        fs::write(dir.join(".gitignore"), "*.lock\n").unwrap();
        fs::write(dir.join("a.jsonl"), "1\n").unwrap();
        fs::write(dir.join("a.lock"), "").unwrap();
        commit(&dir, "ai", "one").unwrap();
        assert_eq!(head(&dir, "a.jsonl"), ("one".into(), "1\n".into()));

        let mut f = fs::OpenOptions::new()
            .append(true)
            .open(dir.join("a.jsonl"))
            .unwrap();
        f.write_all(b"2\n").unwrap();
        commit(&dir, "ai", "two").unwrap();
        assert_eq!(head(&dir, "a.jsonl"), ("two".into(), "1\n2\n".into()));

        commit(&dir, "ai", "three").unwrap();
        assert_eq!(head(&dir, "a.jsonl").0, "two");
        let repo = gix::open(&dir).unwrap();
        let tree = repo.head_commit().unwrap().tree().unwrap();
        assert!(tree.lookup_entry_by_path("a.lock").unwrap().is_none());
    }

    /// `git args` run by hand in the work tree of the repository at `dir`.
    fn by_hand(dir: &Path, args: &[&str]) -> Output {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Hand", "-c", "user.email=hand@localhost"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    }

    /// What `git status` tells of the repository at `dir`, a line for each path not as HEAD has
    /// it.
    fn status(dir: &Path) -> String {
        let out = by_hand(dir, &["status", "--porcelain"]);
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    }

    #[test]
    fn a_commit_of_paths_holds_their_new_changed_and_deleted_files_and_nothing_else() {
        let (_tmp, dir) = first_commit();
        put(&dir, "t/kept", "1\n");
        put(&dir, "t/changed", "1\n");
        put(&dir, "t/sub/deleted", "1\n");
        put(&dir, "u/gone", "1\n");
        let paths = ["t", "u", "never there"].map(Path::new);
        commit_paths(&dir, &paths, "ai", "one").unwrap();
        assert_eq!(status(&dir), "");

        put(&dir, "t/changed", "2\n");
        put(&dir, "t/new/we[ird]*", "3\n");
        fs::remove_dir_all(dir.join("t/sub")).unwrap();
        fs::remove_dir_all(dir.join("u")).unwrap();
        put(&dir, "elsewhere", "staged by hand\n");
        assert!(by_hand(&dir, &["add", "elsewhere"]).status.success());
        fs::create_dir(dir.join("empty")).unwrap();
        let paths = ["t", "u", "never there", "empty"].map(Path::new);
        commit_paths(&dir, &paths, "ai", "two").unwrap();
        assert_eq!(subjects(&dir), "two\none\nfirst\n");
        assert_eq!(
            git(&dir, &["ls-tree", "-r", "--name-only", "-z", "HEAD"]),
            "first\0t/changed\0t/kept\0t/new/we[ird]*\0"
        );
        assert_eq!(head(&dir, "t/changed").1, "2\n");
        assert_eq!(head(&dir, "t/new/we[ird]*").1, "3\n");
        assert_eq!(status(&dir), "A  elsewhere\n");

        commit_paths(&dir, &paths, "ai", "three").unwrap();
        assert_eq!(subjects(&dir), "two\none\nfirst\n", "nothing changed");
    }

    #[test]
    fn commits_made_at_once_all_land() {
        let (_tmp, dir) = first_commit();
        let n = 8;
        std::thread::scope(|s| {
            for i in 0..n {
                let dir = &dir;
                s.spawn(move || {
                    let path = format!("p{i}");
                    put(dir, &format!("{path}/x"), &format!("{i}\n"));
                    commit_paths(dir, &[Path::new(&path)], "ai", &path).unwrap();
                });
            }
        });
        let mut made: Vec<String> = subjects(&dir).lines().map(String::from).collect();
        made.sort();
        let mut want: Vec<String> = (0..n).map(|i| format!("p{i}")).collect();
        want.insert(0, "first".into());
        assert_eq!(made, want);
        for i in 0..n {
            assert_eq!(head(&dir, &format!("p{i}/x")).1, format!("{i}\n"));
        }
        assert_eq!(status(&dir), "");
        git(&dir, &["fsck", "--strict"]);
    }

    #[test]
    fn git_is_set_to_sync_what_it_writes_by_ensure_and_again_by_the_next_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        guard(&dir).unwrap();
        let config = git_dir(&dir).join("config");
        let guarded = fs::read_to_string(&config).unwrap();
        let fsync = || git(&dir, &["config", "--get-all", FSYNC]);
        ensure(&dir).unwrap();
        assert_eq!(fsync(), "all\n");
        let written = fs::read_to_string(&config).unwrap();
        assert_eq!(written.replace("\tfsync = all\n", ""), guarded);

        let inode = || fs::metadata(&config).unwrap().ino();
        let before = inode();
        ensure(&dir).unwrap();
        assert_eq!(inode(), before, "not written again");

        git(&dir, &["config", "--unset", FSYNC]);
        put(&dir, "a/x", "1\n");
        ask(&dir, Path::new("a"), "one").unwrap();
        assert_eq!(commit_queued(&dir, "ai").unwrap(), 1);
        assert_eq!(fsync(), "all\n");

        git(&dir, &["config", FSYNC, "none"]);
        ensure(&dir).unwrap();
        assert_eq!(fsync(), "all\n");
        assert!(!git_dir(&dir).join("config.lock").exists());
    }

    #[test]
    fn ai_s_commit_passes_the_guard_and_one_by_hand_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        ensure(&dir).unwrap();
        put(&dir, "a/x", "1\n");
        ask(&dir, Path::new("a"), "one").unwrap();
        assert_eq!(commit_queued(&dir, "ai").unwrap(), 1);
        assert_eq!(subjects(&dir), "one\n");

        put(&dir, "a/x", "2\n");
        let hand = by_hand(&dir, &["commit", "--all", "--message", "by hand"]);
        assert!(!hand.status.success());
        assert_eq!(
            String::from_utf8_lossy(&hand.stderr),
            "~/ai is committed by ai, not by hand.\n"
        );
        assert_eq!(subjects(&dir), "one\n");

        ask(&dir, Path::new("a"), "two").unwrap();
        assert_eq!(commit_queued(&dir, "ai").unwrap(), 1);
        assert_eq!(subjects(&dir), "two\none\n");
        assert_eq!(head(&dir, "a/x").1, "2\n");
    }

    #[test]
    fn a_left_over_index_lock_fails_each_commit_naming_it_until_it_is_removed() {
        let (_tmp, dir) = first_commit();
        let left = git_dir(&dir).join("index.lock");
        fs::write(&left, "").unwrap();
        put(&dir, "a/x", "1\n");
        ask(&dir, Path::new("a"), "one").unwrap();
        for _ in 0..2 {
            let e = error::line(&commit_queued(&dir, "ai").unwrap_err());
            let began = format!("Cannot commit {}: git add failed ", pretty(&dir.join("a")));
            assert!(e.starts_with(&began), "{e}");
            assert!(e.contains(&left.display().to_string()), "{e}");
            assert_eq!(e.lines().count(), 1, "{e}");
            assert_eq!(failed(&dir).unwrap().as_deref(), Some(e.as_str()));
            assert!(left.exists(), "the lock is left alone");
            assert_eq!(asked(&dir).unwrap().len(), 1, "what failed stays queued");
        }
        fs::remove_file(&left).unwrap();
        assert_eq!(commit_queued(&dir, "ai").unwrap(), 1);
        assert_eq!(failed(&dir).unwrap(), None);
        assert_eq!(subjects(&dir), "one\nfirst\n");
    }

    #[test]
    fn head_holding_names_the_commit_only_while_its_tree_holds_the_path() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        let t = Path::new("t");
        assert_eq!(head_holding(&dir, t).unwrap(), None);
        fs::create_dir_all(dir.join("t")).unwrap();
        fs::write(dir.join("t/a"), "1\n").unwrap();
        commit_paths(&dir, &[t], "ai", "one").unwrap();
        let one = gix::open(&dir).unwrap().head_id().unwrap().detach();
        assert_eq!(head_holding(&dir, t).unwrap(), Some(one));
        assert_eq!(head_holding(&dir, Path::new("u")).unwrap(), None);
        fs::remove_dir_all(dir.join("t")).unwrap();
        commit_paths(&dir, &[t], "ai", "two").unwrap();
        assert_eq!(head_holding(&dir, t).unwrap(), None);
    }

    #[test]
    fn checkout_writes_the_files_of_every_folder_and_refuses_what_is_no_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        fs::create_dir_all(dir.join("t/sub/deep")).unwrap();
        fs::write(dir.join("t/a"), "1\n").unwrap();
        fs::write(dir.join("t/sub/deep/b"), "2\n").unwrap();
        commit_paths(&dir, &[Path::new("t")], "ai", "one").unwrap();
        let one = git(&dir, &["rev-parse", "HEAD"]);
        let one = one.trim_end();

        let to = tmp.path().join("out");
        assert!(checkout(&dir, one, Path::new("t"), &to).unwrap());
        assert_eq!(fs::read_to_string(to.join("a")).unwrap(), "1\n");
        assert_eq!(fs::read_to_string(to.join("sub/deep/b")).unwrap(), "2\n");
        assert!(!checkout(&dir, one, Path::new("u"), &tmp.path().join("none")).unwrap());

        let blob = git(&dir, &["hash-object", "-w", "--stdin"]);
        for (mode, id, kind) in [
            ("120000", blob.trim_end(), "symlink"),
            ("160000", one, "submodule"),
        ] {
            git(&dir, &["read-tree", one]);
            let entry = format!("{mode},{id},t/sub/{kind}");
            git(&dir, &["update-index", "--add", "--cacheinfo", &entry]);
            let tree = git(&dir, &["write-tree"]);
            let commit = git(
                &dir,
                &[
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "commit-tree",
                    tree.trim_end(),
                    "-m",
                    kind,
                ],
            );
            let commit = commit.trim_end();
            let to = tmp.path().join(kind);
            let e = checkout(&dir, commit, Path::new("t"), &to).unwrap_err();
            assert_eq!(
                e.to_string(),
                format!("t/sub/{kind} in commit {commit} is not a plain file.")
            );
        }
    }

    #[test]
    fn left_out_names_what_ignore_files_drop_and_what_is_no_file() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        fs::write(dir.join(".gitignore"), "*.tmp\n").unwrap();
        let t = dir.join("t");
        fs::create_dir_all(t.join("sub")).unwrap();
        fs::write(t.join("a"), "").unwrap();
        fs::write(t.join(".hidden"), "").unwrap();
        assert!(left_out(&dir, Path::new("t")).unwrap().is_empty());
        fs::write(t.join("sub/b.tmp"), "").unwrap();
        std::os::unix::fs::symlink(t.join("a"), t.join("link")).unwrap();
        assert_eq!(
            left_out(&dir, Path::new("t")).unwrap(),
            [t.join("link"), t.join("sub/b.tmp")]
        );
        assert!(left_out(&dir, Path::new("none")).unwrap().is_empty());
    }

    #[test]
    fn the_guard_replaces_only_its_own_entries_and_is_written_once() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        let config = git_dir(&dir).join("config");
        let made = fs::read_to_string(&config).unwrap();
        let old = "[hook \"ai-guard\"]\n\tevent = pre-push\n\tcommand = true\n";
        let theirs = "# the user's\n[hook \"lint\"]\n\tevent = pre-commit\n\tcommand = lint\n";
        fs::write(&config, format!("{made}{theirs}{old}[user]\n\tname = U\n")).unwrap();
        guard(&dir).unwrap();
        let written = fs::read_to_string(&config).unwrap();
        assert_eq!(
            written,
            format!(
                "{made}{theirs}[user]\n\tname = U\n[hook \"ai-guard\"]\n\tevent = pre-commit\n\t\
                 event = pre-merge-commit\n\tcommand = \"{GUARD_COMMAND}\"\n"
            )
        );
        assert_eq!(
            git(&dir, &["config", "--get-all", "hook.ai-guard.event"]),
            "pre-commit\npre-merge-commit\n"
        );
        assert_eq!(
            git(&dir, &["config", "hook.ai-guard.command"]),
            format!("{GUARD_COMMAND}\n")
        );

        let inode = || fs::metadata(&config).unwrap().ino();
        let before = inode();
        guard(&dir).unwrap();
        assert_eq!(fs::read_to_string(&config).unwrap(), written);
        assert_eq!(inode(), before, "not written again");
        assert!(!git_dir(&dir).join("config.lock").exists());
    }

    /// A repository at `store` in a new temporary directory, with a first commit.
    fn first_commit() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("store");
        create(&dir).unwrap();
        fs::write(dir.join("first"), "").unwrap();
        commit(&dir, "ai", "first").unwrap();
        (tmp, dir)
    }

    /// Writes `text` to `rel` in `dir`, making its directory.
    fn put(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn subjects(dir: &Path) -> String {
        git(dir, &["log", "--format=%s"])
    }

    #[test]
    fn the_asks_waiting_are_committed_as_one_commit_in_the_order_asked() {
        let (_tmp, dir) = first_commit();
        assert_eq!(commit_queued(&dir, "ai").unwrap(), 0, "nothing waits");
        put(&dir, "a/x", "1\n");
        put(&dir, "b/y", "2\n");
        ask(&dir, Path::new("a"), "one").unwrap();
        ask(&dir, Path::new("b/"), "two").unwrap();
        ask(&dir, Path::new("a"), "one").unwrap();
        ask(&dir, Path::new("a"), "three").unwrap();
        assert_eq!(commit_queued(&dir, "ai").unwrap(), 4);
        assert_eq!(subjects(&dir), "one; two; three\nfirst\n");
        assert_eq!(head(&dir, "b/y").1, "2\n");
        assert!(asked(&dir).unwrap().is_empty());
        assert_eq!(commit_queued(&dir, "ai").unwrap(), 0);
        assert_eq!(subjects(&dir), "one; two; three\nfirst\n");
    }

    #[test]
    fn an_ask_made_while_a_commit_waits_on_git_is_committed_by_that_committer() {
        let (_tmp, dir) = first_commit();
        let mut config = fs::OpenOptions::new()
            .append(true)
            .open(git_dir(&dir).join("config"))
            .unwrap();
        writeln!(config, "[core]\n\tfilesRefLockTimeout = 60000").unwrap();
        let branch = gix::open(&dir).unwrap().head_name().unwrap().unwrap();
        let held = git_dir(&dir).join(format!("{}.lock", branch.as_bstr()));
        fs::write(&held, "").unwrap();
        put(&dir, "a/x", "1\n");
        ask(&dir, Path::new("a"), "one").unwrap();
        let committer = {
            let dir = dir.clone();
            std::thread::spawn(move || commit_queued(&dir, "ai"))
        };
        let started = std::time::Instant::now();
        while !git_dir(&dir).join("HEAD.lock").exists() {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "no commit began"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(committing(&dir).unwrap());
        put(&dir, "b/y", "2\n");
        ask(&dir, Path::new("b"), "two").unwrap();
        fs::remove_file(&held).unwrap();
        assert_eq!(committer.join().unwrap().unwrap(), 2);
        assert_eq!(subjects(&dir), "two\none\nfirst\n");
        assert_eq!(head(&dir, "b/y").1, "2\n");
        assert!(!committing(&dir).unwrap());
    }

    #[test]
    fn a_failed_commit_is_recorded_and_keeps_its_asks_until_one_succeeds() {
        let (_tmp, dir) = first_commit();
        let branch = gix::open(&dir).unwrap().head_name().unwrap().unwrap();
        let stale = git_dir(&dir).join(format!("{}.lock", branch.as_bstr()));
        fs::write(&stale, "").unwrap();
        put(&dir, "a/x", "1\n");
        ask(&dir, Path::new("a"), "one").unwrap();
        let e = error::line(&commit_queued(&dir, "ai").unwrap_err());
        assert!(e.starts_with("Cannot commit "), "{e}");
        assert!(e.contains(".lock"), "{e}");
        assert_eq!(failed(&dir).unwrap().as_deref(), Some(e.as_str()));
        put(&dir, "b/y", "2\n");
        ask(&dir, Path::new("b"), "two").unwrap();
        assert!(commit_queued(&dir, "ai").is_err());
        assert_eq!(asked(&dir).unwrap().len(), 2, "what failed stays queued");

        fs::remove_file(&stale).unwrap();
        assert_eq!(commit_queued(&dir, "ai").unwrap(), 2);
        assert_eq!(failed(&dir).unwrap(), None);
        assert_eq!(subjects(&dir), "one; two\nfirst\n");
    }
}
