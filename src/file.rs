use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::Path,
    thread,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use tempfile::NamedTempFile;

/// How often [`lock_before`] tries a held lock again.
const POLL: Duration = Duration::from_millis(50);
/// The file naming a store's format.
const FORMAT: &str = "format";

/// A path as the user would type it: fold `$HOME` to `~`.
pub fn pretty(p: &Path) -> String {
    let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    match std::env::home_dir().and_then(|h| p.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) if !rest.as_os_str().is_empty() => format!("~/{}", rest.display()),
        _ => p.display().to_string(),
    }
}

/// `n` bytes as a person reads them: `551M`, `1.2G`.
pub fn human(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u > 0 && v < 10.0 {
        format!("{v:.1}{}", UNITS[u])
    } else {
        format!("{v:.0}{}", UNITS[u])
    }
}

pub trait AtPath<T> {
    fn at(self, p: &Path) -> Result<T>;
}

impl<T> AtPath<T> for io::Result<T> {
    fn at(self, p: &Path) -> Result<T> {
        self.map_err(|e| {
            let msg = e.to_string();
            let reason = msg.split(" (os error").next().unwrap_or(&msg);
            anyhow!("{}: {reason}.", pretty(p))
        })
    }
}

/// An advisory lock on a file, released when dropped.
pub struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// The lock on the file `p`; `None` while another process holds it.
pub fn try_lock(p: &Path) -> Result<Option<Lock>> {
    lock_before(p, Instant::now())
}

/// The lock on the file `p`, waiting for it until `deadline`; `None` if another process still
/// holds it then.
pub(crate) fn lock_before(p: &Path, deadline: Instant) -> Result<Option<Lock>> {
    let f = File::create(p).at(p)?;
    loop {
        match f.try_lock() {
            Ok(()) => return Ok(Some(Lock(f))),
            Err(TryLockError::WouldBlock) => {}
            Err(TryLockError::Error(e)) => return Err(e).at(p),
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        thread::sleep(left.min(POLL));
    }
}

/// The lock on the file `p`, waiting for it.
pub fn lock(p: &Path) -> Result<Lock> {
    let f = File::create(p).at(p)?;
    f.lock().at(p)?;
    Ok(Lock(f))
}

/// The lock on the file `p`, waiting for it; `None` with no file there. It makes no file.
pub fn lock_existing(p: &Path) -> Result<Option<Lock>> {
    let f = match File::open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).at(p),
    };
    f.lock().at(p)?;
    Ok(Some(Lock(f)))
}

/// Whether another process holds the lock on the file `p`; `false` with no file there. It makes
/// no file, and takes a free lock for an instant only.
pub fn held(p: &Path) -> Result<bool> {
    let f = match File::open(p) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e).at(p),
    };
    match f.try_lock() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e).at(p),
    }
}

/// The SHA-256 of `bytes`, in lowercase hex.
pub fn sha256(bytes: &[u8]) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, bytes).as_ref())
}

/// `bytes` in lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Renames `from` to `to` unless `to` exists, in one step, so a path made at `to` meanwhile is
/// never replaced: an error of kind [`io::ErrorKind::AlreadyExists`] if it exists.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}

/// Syncs the directory holding `p` to disk, so the name `p` there survives a crash.
pub(crate) fn sync_parent(p: &Path) -> Result<()> {
    let dir = parent(p);
    File::open(dir).and_then(|d| d.sync_all()).at(dir)
}

/// The directory holding `p`.
fn parent(p: &Path) -> &Path {
    p.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Puts `bytes` at `p` in one step, through a temporary file of its own beside `p`: a reader,
/// and the disk after a crash, hold the old file or the new one whole, and writers at once
/// leave one of their files there. The new file keeps the permissions of the one it replaces;
/// a file that was not there is readable and writable by its owner alone.
pub fn replace(p: &Path, bytes: &[u8]) -> Result<()> {
    replace_via(parent(p), p, bytes)
}

/// Puts `bytes` at `p` in one step as [`replace`] does, through a temporary file in `tmp`, a
/// directory on `p`'s file system.
pub(crate) fn replace_via(tmp: &Path, p: &Path, bytes: &[u8]) -> Result<()> {
    let mut f = NamedTempFile::new_in(tmp).at(tmp)?;
    if let Ok(old) = fs::metadata(p) {
        f.as_file()
            .set_permissions(old.permissions())
            .at(f.path())?;
    }
    f.write_all(bytes).at(f.path())?;
    persist(f, p)
}

/// Puts `bytes` at `p` in one step as [`replace_via`] does, unless there is a file at `p`, which
/// stays as it is. Whether it did: of parallel callers, one does.
pub(crate) fn create_via(tmp: &Path, p: &Path, bytes: &[u8]) -> Result<bool> {
    if p.exists() {
        return Ok(false);
    }
    let mut f = NamedTempFile::new_in(tmp).at(tmp)?;
    f.write_all(bytes).at(f.path())?;
    f.as_file().sync_data().at(f.path())?;
    match f.persist_noclobber(p) {
        Ok(_) => sync_parent(p).map(|()| true),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.error).at(p),
    }
}

/// Puts the written temporary file `f` at `p` as [`replace`] does: synced, renamed over `p`,
/// and the rename synced. `f` must be on `p`'s file system.
pub(crate) fn persist(f: NamedTempFile, p: &Path) -> Result<()> {
    f.as_file().sync_data().at(f.path())?;
    f.persist(p).map_err(|e| e.error).at(p)?;
    sync_parent(p)
}

/// The format the `store` store in `dir` names; `None` without a format file.
pub fn format(dir: &Path, store: &str) -> Result<Option<u32>> {
    let p = dir.join(FORMAT);
    let v = match fs::read(&p) {
        Ok(v) => v,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).at(&p),
    };
    std::str::from_utf8(&v)
        .ok()
        .and_then(|v| v.trim().parse().ok())
        .map(Some)
        .with_context(|| format!("The {store} store's format file is corrupt."))
}

/// Refuses the `store` store in `dir` unless its format file names `format`; a store without
/// one is new.
pub fn check_format(dir: &Path, format: u32, store: &str) -> Result<()> {
    let Some(v) = self::format(dir, store)? else {
        return Ok(());
    };
    match v {
        v if v == format => Ok(()),
        v if v > format => {
            bail!("This {store} store is format {v}; this ai reads up to {format}. Upgrade ai.")
        }
        v => bail!("This {store} store is format {v}, which this ai does not read."),
    }
}

/// Makes the store directory `dir` and its format file, naming `format`, before its first write,
/// unless the file is there. The file is written whole in `tmp`, a directory on `dir`'s file
/// system outside `dir`, and renamed in only where there is none: a reader, and the disk after a
/// crash, find no format file or a whole one, and `dir` never holds a file of this one's
/// meanwhile. Whether it made the format file: of parallel callers, one does. A format file it
/// makes is on disk when it returns.
pub fn ensure_format(tmp: &Path, dir: &Path, format: u32) -> Result<bool> {
    fs::create_dir_all(dir).at(dir)?;
    create_via(tmp, &dir.join(FORMAT), format!("{format}\n").as_bytes())
}

/// The new empty file `p`, open for writing; `None` if `p` exists.
pub(crate) fn create_new(p: &Path) -> Result<Option<File>> {
    match OpenOptions::new().write(true).create_new(true).open(p) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(None),
        Err(e) => Err(e).at(p),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_new_moves_a_directory_and_never_replaces() {
        let tmp = tempfile::TempDir::new().unwrap();
        let (a, b, c) = (
            tmp.path().join("a"),
            tmp.path().join("b"),
            tmp.path().join("c"),
        );
        fs::create_dir(&a).unwrap();
        fs::write(a.join("f"), "x").unwrap();
        rename_new(&a, &b).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(b.join("f")).unwrap(), "x");

        fs::create_dir(&c).unwrap();
        let e = rename_new(&b, &c).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        assert!(b.join("f").is_file());
        assert_eq!(fs::read_dir(&c).unwrap().count(), 0);

        let e = rename_new(&a, &c).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn replace_puts_the_bytes_and_leaves_no_temporary_file() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = tmp.path().join("f");
        replace(&p, b"one").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"one");
        replace(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn replace_keeps_the_permissions_of_the_file_it_replaces() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::TempDir::new().unwrap();
        let p = tmp.path().join("f");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        replace(&p, b"one").unwrap();
        assert_eq!(mode(&p), 0o600, "a new file is its owner's alone");
        for kept in [0o644, 0o640, 0o755] {
            fs::set_permissions(&p, fs::Permissions::from_mode(kept)).unwrap();
            replace(&p, b"two").unwrap();
            assert_eq!(mode(&p), kept);
        }
    }

    #[test]
    fn replaces_at_once_both_succeed_and_leave_one_whole() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = tmp.path().join("f");
        let (a, b) = (vec![b'a'; 1 << 20], vec![b'b'; 1 << 20]);
        for _ in 0..20 {
            let start = std::sync::Barrier::new(2);
            thread::scope(|s| {
                let one = s.spawn(|| {
                    start.wait();
                    replace(&p, &a)
                });
                start.wait();
                replace(&p, &b).unwrap();
                one.join().unwrap().unwrap();
            });
            let held = fs::read(&p).unwrap();
            assert!(held == a || held == b);
            assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn lock_existing_makes_no_file_and_takes_the_lock_of_one_there() {
        let tmp = tempfile::TempDir::new().unwrap();
        let p = tmp.path().join("x.lock");
        assert!(lock_existing(&p).unwrap().is_none());
        assert!(!p.exists());
        fs::write(&p, "").unwrap();
        let held = lock_existing(&p).unwrap().unwrap();
        assert!(try_lock(&p).unwrap().is_none());
        drop(held);
        assert!(try_lock(&p).unwrap().is_some());
    }

    #[test]
    fn sync_parent_syncs_the_working_directory_for_a_bare_name_and_fails_without_a_directory() {
        sync_parent(Path::new("x.jsonl")).unwrap();
        let tmp = tempfile::TempDir::new().unwrap();
        sync_parent(&tmp.path().join("f")).unwrap();
        let e = sync_parent(&tmp.path().join("gone/f")).unwrap_err();
        assert!(
            e.to_string().ends_with("gone: No such file or directory."),
            "{e}"
        );
    }
}
