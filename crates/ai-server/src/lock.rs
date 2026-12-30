//! The lock that keeps a data folder to one server.
//!
//! A server holds it from before it opens anything in the folder until nothing of it uses the store any
//! more, or its process ends, however that ends. The file stays: were it removed, a server waiting to
//! lock it would hold a file that the next one does not see. It names the process of the server that
//! locked it last, the PID namespace that the process id is of, and whether that one has begun to stop.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    process,
    thread::sleep,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};

/// How long a server that starts tries to take the lock: longer than [`is_held`] holds it to look, or
/// than a server that is refused does before it ends.
const TAKING: Duration = Duration::from_millis(200);
const POLL: Duration = Duration::from_millis(10);

/// What ends the text once the server stops.
const STOPPING: &str = "stopping";

/// The namespace where `/proc` does not tell it. It is never the same as another.
const UNKNOWN: &str = "unknown";

/// The lock, held until this is dropped.
pub struct Lock {
    file: File,
}

/// Closing the file is not enough: a process that was forked from this one has it too until it runs its
/// program, and keeps the lock that long. Unlocking lets go for both.
impl Drop for Lock {
    fn drop(&mut self) {
        // Where it fails, the lock goes when the last of them closes the file.
        let _ = self.file.unlock();
    }
}

/// The server that has a data folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Holder {
    pub process_id: u32,
    /// Whether the process id is of the PID namespace of this process. A container that shares the home
    /// has another, where the same number is another process.
    pub is_in_our_namespace: bool,
    pub is_stopping: bool,
}

/// The PID namespace of this process, as Linux names it. No other system has several.
fn namespace() -> String {
    if !cfg!(target_os = "linux") {
        return "the-only-one".to_owned();
    }
    match fs::read_link("/proc/self/ns/pid") {
        Ok(name) => name.to_string_lossy().into_owned(),
        Err(_) => UNKNOWN.to_owned(),
    }
}

fn path(data_folder: &Path) -> PathBuf {
    data_folder.join("server.lock")
}

/// Takes the lock of `data_folder` for this process; refuses while a server holds it.
pub fn take(data_folder: &Path) -> Result<Lock> {
    let path = path(data_folder);
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&path)
        .with_context(|| format!("Cannot open {}", path.display()))?;
    let deadline = Instant::now() + TAKING;
    loop {
        match file.try_lock() {
            Ok(()) => break,
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => sleep(POLL),
            Err(TryLockError::WouldBlock) => bail!(
                "A server already runs for {}. `ai server status` tells which.",
                data_folder.display()
            ),
            Err(TryLockError::Error(e)) => {
                return Err(e).with_context(|| format!("Cannot lock {}", path.display()));
            }
        }
    }
    file.set_len(0)
        // In one write, so that who reads it meanwhile finds nothing or all of it.
        .and_then(|()| file.write_all(format!("{} {}", process::id(), namespace()).as_bytes()))
        .with_context(|| format!("Cannot write {}", path.display()))?;
    Ok(Lock { file })
}

/// Notes that this process, which holds the lock of `data_folder`, stops, for whoever looks.
pub fn note_stopping(data_folder: &Path) -> io::Result<()> {
    let mut file = OpenOptions::new().append(true).open(path(data_folder))?;
    write!(file, " {STOPPING}")
}

/// Whether a server holds the lock. It looks by a shared lock, so that two that look at once do not
/// take each other for one.
fn is_held(data_folder: &Path) -> io::Result<bool> {
    let file = match File::open(path(data_folder)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    match file.try_lock_shared() {
        Ok(()) => Ok(false),
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

/// The server that has `data_folder`: one that runs, starts or stops.
pub fn holder(data_folder: &Path) -> io::Result<Option<Holder>> {
    let path = path(data_folder);
    let deadline = Instant::now() + TAKING;
    while is_held(data_folder)? {
        let text = fs::read_to_string(&path)?;
        let mut words = text.split(' ');
        if let (Some(process_id), Some(of)) =
            (words.next().and_then(|id| id.parse().ok()), words.next())
        {
            return Ok(Some(Holder {
                process_id,
                is_in_our_namespace: of != UNKNOWN && of == namespace(),
                is_stopping: words.next() == Some(STOPPING),
            }));
        }
        // A server that has just locked it writes its process id next.
        if Instant::now() >= deadline {
            let error = format!("{} names no process", path.display());
            return Err(io::Error::new(io::ErrorKind::InvalidData, error));
        }
        sleep(POLL);
    }
    Ok(None)
}

/// Waits until `process_id`, a server for `data_folder`, no longer has the lock, up to `limit`; whether
/// it let go. Another server may have it by then.
pub fn wait_for_release(data_folder: &Path, process_id: u32, limit: Duration) -> io::Result<bool> {
    let deadline = Instant::now() + limit;
    while holder(data_folder)?.is_some_and(|holder| holder.process_id == process_id) {
        if Instant::now() >= deadline {
            return Ok(false);
        }
        sleep(POLL);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn a_dropped_lock_is_free_though_a_forked_process_has_its_file() {
        let folder = TempDir::new().unwrap();
        let lock = take(folder.path()).unwrap();
        // The same open file, as a forked process has it.
        let _forked = lock.file.try_clone().unwrap();
        assert!(holder(folder.path()).unwrap().is_some());
        drop(lock);
        assert_eq!(holder(folder.path()).unwrap(), None);
    }
}
