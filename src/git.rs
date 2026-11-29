//! git as `ai` meets it in a repository the user also runs git in: refs read as git reads them,
//! git's locks taken as git takes them, and the leftovers of an `ai` cut short told from git's.

use std::{
    cell::Cell,
    fs,
    io::{self, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use anyhow::{Result, bail};
use gix::{ObjectId, actor::SignatureRef, lock::acquire::Fail, refs::store::WriteReflog};

use crate::file::{self, AtPath, pretty};

/// The sha1 blob id of `input`: the id git gives a file holding it.
pub fn hash(input: &str) -> Result<String> {
    let id = gix::objs::compute_hash(
        gix::hash::Kind::Sha1,
        gix::objs::Kind::Blob,
        input.as_bytes(),
    )?;
    Ok(id.to_string())
}

/// How long a lock is waited for where `core.filesRefLockTimeout` gives no time: git's own wait
/// for a ref's.
const LOCK_WAIT: Duration = Duration::from_millis(100);
/// How often taking a ref's lock starts over when a directory above it goes.
const RETAKES: usize = 32;
/// The refs git makes a reflog for where `core.logAllRefUpdates` is `true`, as git's
/// `should_autocreate_reflog` names them, besides HEAD.
const LOGGED: [&str; 3] = ["refs/heads/", "refs/remotes/", "refs/notes/"];

/// The file the ref `name`, one under `refs/`, has to itself in `repo` until git packs it.
fn loose(repo: &gix::Repository, name: &str) -> PathBuf {
    repo.refs.common_dir_resolved().join(name)
}

/// The commit the ref `name`, one under `refs/`, names in `repo`; `None` without the ref.
///
/// It is read as git reads it: the ref's own file, and only without one a `packed-refs` opened
/// for this read. gix looks in the `packed-refs` it last read, then at the ref's file, so a ref
/// git packs between the two reads as it was before, or as absent.
pub fn tip(repo: &gix::Repository, name: &str) -> Result<Option<ObjectId>> {
    let path = loose(repo, name);
    match fs::read(&path) {
        Ok(text) => match ObjectId::from_hex(text.trim_ascii_end()) {
            Ok(id) => Ok(Some(id)),
            Err(_) => bail!("{} names no commit.", pretty(&path)),
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound || path.is_dir() => {
            let Some(packed) = repo.refs.open_packed_buffer().map_err(gix::Error::from)? else {
                return Ok(None);
            };
            let found = packed.try_find(name).map_err(gix::Error::from)?;
            Ok(found.map(|r| r.target()))
        }
        Err(e) => Err(e).at(&path),
    }
}

/// How long `repo`'s git waits for a ref's lock: `core.filesRefLockTimeout` milliseconds, for
/// ever when negative.
fn wait(repo: &gix::Repository) -> Fail {
    match repo.config_snapshot().integer("core.filesRefLockTimeout") {
        None => LOCK_WAIT.into(),
        Some(ms) if ms < 0 => Fail::AfterDurationWithBackoff(Duration::from_secs(u64::MAX)),
        Some(ms) => Duration::from_millis(ms.unsigned_abs()).into(),
    }
}

/// The lock git takes to rewrite the file at `path`: `<path>.lock`, made only where there is
/// none, with mode 0666 less the umask as git makes it, and with the directories up to
/// `boundary`; waited for as long as `repo`'s git waits for a ref's lock. Dropped, it goes,
/// and so does every directory it made; a signal that ends `ai` takes it too.
pub fn lock(
    repo: &gix::Repository,
    path: &Path,
    boundary: Option<PathBuf>,
) -> gix::ExnResult<gix::lock::File> {
    let wait = wait(repo);
    retaking(|| {
        gix::lock::File::acquire_to_update_resource_with_permissions(
            path,
            wait,
            boundary.clone(),
            || fs::Permissions::from_mode(0o666),
        )
    })
}

/// The git locks `ai` makes while it holds one of its own flocks, recorded in a file only that
/// flock's holder writes, so that a lock `ai` was cut short holding can be told from git's.
///
/// Each line names a lock by its file's device, inode and birth time, then its path. A new holder
/// of the flock knows that no live `ai` holds any lock the record names: one still at its path as
/// the same file is a leftover of `ai`'s, and goes. Any other file there is git's lock, or one
/// `ai` died holding before it recorded it, and is waited for and refused by name, never removed.
/// A file made later has a later birth time even on a reused inode, so a lock git takes never
/// matches. Without birth times on the file system, no lock is recorded. Dropped, it empties a
/// record it wrote to, so it goes before the flock does: its holder has let every lock go by then.
pub struct Owned {
    record: PathBuf,
    noted: Cell<bool>,
}

impl Owned {
    /// The record at `record`, which `_held` guards, with the leftovers it names removed, each
    /// said on stderr, and nothing left in it.
    pub fn claim(record: PathBuf, _held: &file::Lock) -> Result<Owned> {
        let text = match fs::read_to_string(&record) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e).at(&record),
        };
        for line in text.lines() {
            let mut fields = line.splitn(4, ' ');
            let (Some(dev), Some(ino), Some(born), Some(path)) =
                (fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let path = Path::new(path);
            match identity(path) {
                Ok(Some(now)) if now == format!("{dev} {ino} {born}") => {
                    fs::remove_file(path).at(path)?;
                    eprintln!("Removed {}: an ai cut short left it.", pretty(path));
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).at(path),
            }
        }
        if !text.is_empty() {
            fs::File::create(&record).at(&record)?;
        }
        Ok(Owned {
            record,
            noted: Cell::new(false),
        })
    }

    /// git's lock of the file at `path`, as [`lock`] takes it, recorded once made.
    pub fn lock(
        &self,
        repo: &gix::Repository,
        path: &Path,
        boundary: Option<PathBuf>,
    ) -> Result<gix::lock::File> {
        let lock = lock(repo, path, boundary).map_err(gix::Error::from)?;
        let at = lock.lock_path();
        if let (Some(id), Some(p)) = (identity(at).at(at)?, at.to_str())
            && !p.contains('\n')
        {
            let mut f = fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&self.record)
                .at(&self.record)?;
            writeln!(f, "{id} {p}").at(&self.record)?;
            f.sync_data().at(&self.record)?;
            self.noted.set(true);
        }
        Ok(lock)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if self.noted.get() {
            // Left full, the record names only locks gone by now, which the next holder passes by.
            let _ = fs::File::create(&self.record);
        }
    }
}

/// The file at `path` as no file made there later is: its device, inode and birth time in
/// nanoseconds; `None` where the file system keeps no birth time.
fn identity(path: &Path) -> io::Result<Option<String>> {
    let m = fs::symlink_metadata(path)?;
    let Ok(born) = m.created() else {
        return Ok(None);
    };
    let ns = born
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    Ok(Some(format!("{} {} {ns}", m.dev(), m.ino())))
}

/// The lock of the ref `name`, one under `refs/`: `<ref>.lock` beside the ref's file.
fn ref_lock(repo: &gix::Repository, name: &str, owned: &Owned) -> Result<gix::lock::File> {
    let refs = repo.refs.common_dir_resolved().join("refs");
    owned.lock(repo, &loose(repo, name), Some(refs))
}

/// The lock of the ref `name`, one under `refs/`, while it names `from`; `None` once it names
/// another commit. The ref is read under the lock, which every writer of the ref takes, and git
/// too before it removes the file of a ref it packed: the value read there stands until the
/// lock goes.
fn ref_lock_at(
    repo: &gix::Repository,
    name: &str,
    from: Option<ObjectId>,
    owned: &Owned,
) -> Result<Option<gix::lock::File>> {
    let lock = match ref_lock(repo, name, owned) {
        Ok(lock) => lock,
        Err(_) if tip(repo, name)? != from => return Ok(None),
        Err(e) => return Err(e),
    };
    Ok((tip(repo, name)? == from).then_some(lock))
}

/// Writes `to` into `lock`, a ref's or a detached HEAD's, and renames it over the file it locks.
fn put(mut lock: gix::lock::File, to: ObjectId) -> Result<()> {
    lock.with_mut(|f| writeln!(f, "{to}"))
        .at(lock.lock_path())?;
    let path = lock.resource_path();
    match lock.commit() {
        Ok(_) => Ok(()),
        // Empty directories where the ref's file belongs: what is left of refs once under its name.
        Err(e) if path.is_dir() => {
            gix::tempfile::remove_dir::empty_depth_first(path.clone()).at(&path)?;
            let moved = e.instance.commit().map(|_| ());
            moved.map_err(|e| e.error).at(&path)
        }
        Err(e) => Err(e.error).at(&path),
    }
}

/// HEAD of a repository as it was read.
#[derive(Debug, PartialEq, Eq)]
pub struct Head {
    /// The branch HEAD names, a ref under `refs/`; `None` for a detached HEAD.
    pub branch: Option<String>,
    /// HEAD's commit; `None` on a branch with no commit yet.
    pub commit: Option<ObjectId>,
}

/// HEAD of `repo` as git reads it: its file, then the branch it names as [`tip`] reads it.
pub fn head(repo: &gix::Repository) -> Result<Head> {
    let path = repo.git_dir().join("HEAD");
    let text = fs::read(&path).at(&path)?;
    let text = text.trim_ascii_end();
    let Some(name) = text.strip_prefix(b"ref: ") else {
        return match ObjectId::from_hex(text) {
            Ok(id) => Ok(Head {
                branch: None,
                commit: Some(id),
            }),
            Err(_) => bail!("{} names no commit.", pretty(&path)),
        };
    };
    let Some(name) = std::str::from_utf8(name)
        .ok()
        .filter(|n| n.starts_with("refs/"))
    else {
        bail!("{} names no branch.", pretty(&path));
    };
    Ok(Head {
        commit: tip(repo, name)?,
        branch: Some(name.into()),
    })
}

/// HEAD of a repository locked as `git commit` locks it, at the commit it was locked at, until
/// [`HeadLock::advance`] moves it on or it is dropped.
pub struct HeadLock {
    head: gix::lock::File,
    /// The branch HEAD names and its lock; `None` for a detached HEAD, whose own lock is moved.
    branch: Option<(String, gix::lock::File)>,
    from: Option<ObjectId>,
}

/// HEAD of `repo` locked while it names `from`, as `git commit` locks it; `None` if it names
/// another commit by then.
///
/// git takes `HEAD.lock`, then the lock of the branch HEAD names, and reads the branch under
/// them. A detached HEAD is itself the ref locked. The locks are recorded in `owned`.
pub fn lock_head(
    repo: &gix::Repository,
    from: Option<ObjectId>,
    owned: &Owned,
) -> Result<Option<HeadLock>> {
    let path = repo.git_dir().join("HEAD");
    let held = match owned.lock(repo, &path, None) {
        Ok(lock) => lock,
        Err(_) if head(repo)?.commit != from => return Ok(None),
        Err(e) => return Err(e),
    };
    let branch = match head(repo)?.branch {
        Some(branch) => match ref_lock_at(repo, &branch, from, owned)? {
            Some(lock) => Some((branch, lock)),
            None => return Ok(None),
        },
        None if head(repo)?.commit != from => return Ok(None),
        None => None,
    };
    Ok(Some(HeadLock {
        head: held,
        branch,
        from,
    }))
}

impl HeadLock {
    /// Moves HEAD on to `to`, a commit whose subject begins `msg` and whose committer is `who`, as
    /// `git commit` moves it: it appends the move to HEAD's reflog and the branch's, renames the
    /// branch's lock over its file, and lets `HEAD.lock` go, leaving HEAD naming the branch.
    pub fn advance(
        self,
        repo: &gix::Repository,
        to: ObjectId,
        who: SignatureRef<'_>,
        msg: &str,
    ) -> Result<()> {
        let HeadLock { head, branch, from } = self;
        let subject = msg.lines().next().unwrap_or_default().trim_end();
        let why = match from {
            None => format!("commit (initial): {subject}"),
            Some(_) => format!("commit: {subject}"),
        };
        let entry = Entry {
            from,
            to,
            who,
            why: &why,
        };
        log(repo, "HEAD", &entry)?;
        match branch {
            Some((branch, lock)) => {
                log(repo, &branch, &entry)?;
                put(lock, to)?;
                drop(head);
            }
            None => put(head, to)?,
        }
        Ok(())
    }
}

/// A move of a ref, as its reflog records it.
struct Entry<'a> {
    from: Option<ObjectId>,
    to: ObjectId,
    who: SignatureRef<'a>,
    why: &'a str,
}

/// Appends `e` to the reflog of `name` in `repo`, HEAD or a ref under `refs/`, as git does: to
/// the reflog there is, else to a new one where `core.logAllRefUpdates` has git make one.
fn log(repo: &gix::Repository, name: &str, e: &Entry) -> Result<()> {
    let base = match name {
        "HEAD" => repo.git_dir(),
        _ => repo.refs.common_dir_resolved(),
    };
    let path = base.join("logs").join(name);
    let make = match repo.refs.write_reflog {
        WriteReflog::Always => true,
        WriteReflog::Normal => name == "HEAD" || LOGGED.iter().any(|p| name.starts_with(p)),
        WriteReflog::Disable => false,
    };
    let open = || fs::OpenOptions::new().append(true).create(make).open(&path);
    if make {
        let dir = path.parent().expect("a reflog is under logs/");
        fs::create_dir_all(dir).at(dir)?;
    }
    let mut f = match open() {
        Ok(f) => f,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        // Empty directories where the reflog belongs: what is left of refs once under its name.
        Err(_) if make && path.is_dir() => {
            gix::tempfile::remove_dir::empty_depth_first(path.clone()).at(&path)?;
            open().at(&path)?
        }
        Err(err) => return Err(err).at(&path),
    };
    let mut line = Vec::new();
    let none = repo.object_hash().null();
    write!(line, "{} {} ", e.from.unwrap_or(none), e.to)?;
    e.who.trim().write_to(&mut line)?;
    writeln!(line, "\t{}", e.why)?;
    f.write_all(&line).at(&path)
}

/// What `take` gives, taking again while it fails for a missing directory.
///
/// Taking a ref's lock makes the directories above it, and a lock given up removes those it
/// leaves empty, as a packed ref's are: one can go between its making and the lock's.
fn retaking<T>(mut take: impl FnMut() -> gix::ExnResult<T>) -> gix::ExnResult<T> {
    let mut left = RETAKES;
    loop {
        match take() {
            Err(e)
                if left > 0
                    && e.downcast_any_ref::<io::Error>()
                        .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                left -= 1;
            }
            taken => return taken,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::{error, repo};

    const NAME: &str = "refs/ai/test";

    /// The bare repository at `dir`, made if there is none.
    fn store(dir: &Path) -> gix::Repository {
        if !dir.join("HEAD").exists() {
            gix::init_bare(dir).unwrap();
        }
        gix::open(dir).unwrap()
    }

    /// A new commit of the empty tree on `parent`; `msg` tells it from every other on that parent.
    fn commit(dir: &Path, parent: Option<ObjectId>, msg: &str) -> ObjectId {
        let mut repo = store(dir);
        repo.committer_or_set_fallback("ai", "ai@localhost")
            .unwrap();
        let me = repo.committer().unwrap().unwrap();
        let tree = ObjectId::empty_tree(repo.object_hash());
        repo.new_commit_as(me, me, msg, tree, parent).unwrap().id
    }

    fn git(dir: &Path, args: &[&str]) {
        let out = repo::git(dir).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Points [`NAME`] at `to` as git does.
    fn set(dir: &Path, to: ObjectId) {
        git(dir, &["update-ref", NAME, &to.to_string()]);
    }

    /// Packs every ref of the repository at `dir` and removes the packed refs' own files.
    fn pack(dir: &Path) {
        git(dir, &["pack-refs", "--all", "--prune"]);
    }

    #[test]
    fn a_ref_is_read_from_its_own_file_before_packed_refs() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, repo) = (tmp.path(), store(tmp.path()));
        assert_eq!(tip(&repo, NAME).unwrap(), None);
        let a = commit(dir, None, "a");
        let b = commit(dir, Some(a), "b");
        set(dir, a);
        assert_eq!(tip(&repo, NAME).unwrap(), Some(a));
        pack(dir);
        assert!(
            !dir.join(NAME).exists(),
            "git removed the packed ref's file"
        );
        assert_eq!(tip(&repo, NAME).unwrap(), Some(a));
        set(dir, b);
        assert!(dir.join(NAME).exists());
        assert_eq!(tip(&repo, NAME).unwrap(), Some(b), "its own file wins");
    }

    #[test]
    fn a_ref_git_packed_since_the_repository_was_opened_is_read_as_it_is_now() {
        let tmp = tempfile::tempdir().unwrap();
        let (dir, repo) = (tmp.path(), store(tmp.path()));
        let a = commit(dir, None, "a");
        let b = commit(dir, Some(a), "b");
        set(dir, a);
        pack(dir);
        assert_eq!(tip(&repo, NAME).unwrap(), Some(a));
        set(dir, b);
        pack(dir);
        assert_eq!(tip(&repo, NAME).unwrap(), Some(b));
    }

    #[test]
    fn empty_directories_at_the_ref_s_name_are_no_ref() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = store(tmp.path());
        fs::create_dir_all(tmp.path().join(NAME).join("left/over")).unwrap();
        assert_eq!(tip(&repo, NAME).unwrap(), None);
    }

    #[test]
    fn a_ref_file_naming_no_commit_is_an_error_naming_it() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = store(tmp.path());
        let file = tmp.path().join(NAME);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        for text in ["", "ref: refs/heads/main\n", "0123\n"] {
            fs::write(&file, text).unwrap();
            let said = format!("{} names no commit.", pretty(&file));
            assert_eq!(tip(&repo, NAME).unwrap_err().to_string(), said);
        }
    }

    /// The lock of [`NAME`] in `repo`, recorded in a record at `dir`, which a flock there guards,
    /// with the record.
    fn take(repo: &gix::Repository, dir: &Path) -> Result<(gix::lock::File, Owned)> {
        let held = file::lock(&dir.join("held")).unwrap();
        let owned = Owned::claim(dir.join("owned"), &held).unwrap();
        Ok((ref_lock(repo, NAME, &owned)?, owned))
    }

    #[test]
    fn a_held_lock_fails_after_the_wait_naming_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = store(tmp.path());
        let lock = tmp.path().join(format!("{NAME}.lock"));
        fs::create_dir_all(lock.parent().unwrap()).unwrap();
        fs::write(&lock, "").unwrap();
        let began = Instant::now();
        let e = take(&repo, tmp.path()).err().expect("the lock is held");
        assert!(began.elapsed() >= LOCK_WAIT, "{:?}", began.elapsed());
        let l = error::line(&e);
        assert_eq!(l.lines().count(), 1, "{l}");
        assert!(l.contains("could not be obtained after 0.10s"), "{l}");
        assert!(
            l.contains(&format!("The lockfile at '{}'", lock.display())),
            "{l}"
        );
        assert!(lock.exists(), "another's lock is left alone");
    }

    #[test]
    fn the_wait_for_a_held_lock_is_the_one_git_is_set_to() {
        let tmp = tempfile::tempdir().unwrap();
        store(tmp.path());
        git(tmp.path(), &["config", "core.filesRefLockTimeout", "0"]);
        let repo = store(tmp.path());
        fs::create_dir_all(tmp.path().join(NAME).parent().unwrap()).unwrap();
        fs::write(tmp.path().join(format!("{NAME}.lock")), "").unwrap();
        let l = error::line(&take(&repo, tmp.path()).err().expect("the lock is held"));
        assert!(l.contains("could not be obtained immediately"), "{l}");
    }

    /// Takes the lock of [`NAME`] and keeps it, as an `ai` killed holding it would: its file
    /// stays, recorded.
    fn cut_short(dir: &Path) -> PathBuf {
        let Ok(taken) = take(&store(dir), dir) else {
            panic!("the lock is held");
        };
        let path = taken.0.lock_path().to_owned();
        std::mem::forget(taken);
        path
    }

    #[test]
    fn a_lock_an_ai_cut_short_left_goes_with_the_next_claim() {
        let tmp = tempfile::tempdir().unwrap();
        let lock = cut_short(tmp.path());
        assert!(lock.exists());
        let record = fs::read_to_string(tmp.path().join("owned")).unwrap();
        assert!(
            record.ends_with(&format!(" {}\n", lock.display())),
            "{record}"
        );
        let Ok((next, owned)) = take(&store(tmp.path()), tmp.path()) else {
            panic!("the leftover is still held");
        };
        assert_eq!(next.lock_path(), lock);
        drop(next);
        assert!(!lock.exists());
        drop(owned);
        assert_eq!(fs::read_to_string(tmp.path().join("owned")).unwrap(), "");
    }

    #[test]
    fn a_lock_made_where_a_recorded_one_was_is_not_the_recorded_one() {
        let tmp = tempfile::tempdir().unwrap();
        let lock = cut_short(tmp.path());
        let record = fs::read_to_string(tmp.path().join("owned")).unwrap();
        // What a lock renamed into place, or taken by a signal, leaves: its line, and no file.
        fs::remove_file(&lock).unwrap();
        fs::write(&lock, "git's").unwrap();
        assert_eq!(
            fs::read_to_string(tmp.path().join("owned")).unwrap(),
            record
        );
        assert!(take(&store(tmp.path()), tmp.path()).is_err());
        assert_eq!(fs::read_to_string(&lock).unwrap(), "git's");
    }

    #[test]
    fn a_record_naming_no_lock_there_removes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tmp.path().join("other.lock");
        fs::write(&other, "").unwrap();
        let id = identity(&other).unwrap().unwrap();
        let record = tmp.path().join("record");
        let gone = tmp.path().join("gone.lock");
        let lines = format!(
            "{id} {}\n1 2 3 {}\nnot a line\n",
            gone.display(),
            other.display()
        );
        fs::write(&record, lines).unwrap();
        fs::remove_file(&other).unwrap();
        fs::write(&other, "").unwrap();
        let held = file::lock(&tmp.path().join("held")).unwrap();
        Owned::claim(record.clone(), &held).unwrap();
        assert!(other.exists());
        assert_eq!(fs::read_to_string(&record).unwrap(), "");
    }

    /// A lock that fails for a missing directory, as one fails whose directory went after it
    /// was made.
    fn in_no_directory(tmp: &Path) -> gix::ExnResult<gix::lock::File> {
        gix::lock::File::acquire_to_update_resource(tmp.join("gone/ref"), Fail::Immediately, None)
    }

    #[test]
    fn a_lock_whose_directory_went_is_taken_again() {
        let tmp = tempfile::tempdir().unwrap();
        let mut tries = 0;
        let lock = retaking(|| {
            tries += 1;
            match tries {
                1..=3 => in_no_directory(tmp.path()),
                _ => gix::lock::File::acquire_to_update_resource(
                    tmp.path().join("ref"),
                    Fail::Immediately,
                    None,
                ),
            }
        });
        assert_eq!(lock.unwrap().lock_path(), tmp.path().join("ref.lock"));
        assert_eq!(tries, 4);
    }

    #[test]
    fn a_lock_whose_directory_keeps_going_fails_for_it() {
        let tmp = tempfile::tempdir().unwrap();
        let mut tries = 0;
        let e = retaking(|| {
            tries += 1;
            in_no_directory(tmp.path())
        })
        .unwrap_err();
        assert_eq!(tries, RETAKES + 1);
        let l = error::line(&gix::Error::from(e).into());
        assert!(l.contains("No such file or directory"), "{l}");
    }

    #[test]
    fn a_held_lock_is_not_taken_again() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("ref.lock"), "").unwrap();
        let mut tries = 0;
        let taken = retaking(|| {
            tries += 1;
            gix::lock::File::acquire_to_update_resource(
                tmp.path().join("ref"),
                Fail::Immediately,
                None,
            )
        });
        assert!(taken.is_err());
        assert_eq!(tries, 1);
    }
}
