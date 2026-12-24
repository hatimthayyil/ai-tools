//! The thread store's writes as the unit tests build them, projects in temporary directories
//! for those tests, and a wait for the threads of a test that wait for a lock.

use std::path::Path;

use crate::{
    project::Project,
    settings_file::Homes,
    thread::{
        Store,
        write::{Attach, Carry, Create, Detach, Move, Remove, Rename, Restore, Sync},
    },
};

/// A creation of thread `name`.
pub(super) fn create(name: &str) -> Create {
    Create {
        thread: name.into(),
    }
}

/// A rename of thread `old` to `new`.
pub(super) fn rename(old: &str, new: &str) -> Rename {
    Rename {
        old: old.into(),
        new: new.into(),
    }
}

/// A move of thread `old` to `new` in another project.
pub(super) fn mv(old: &str, new: &str) -> Move {
    Move {
        old: old.into(),
        new: new.into(),
    }
}

/// A removal of thread `name`.
pub(super) fn remove(name: &str) -> Remove {
    Remove {
        thread: name.into(),
    }
}

/// A restoring of thread `name` from commit `commit`.
pub(super) fn restore(name: &str, commit: &str) -> Restore {
    Restore {
        thread: name.into(),
        commit: commit.into(),
    }
}

/// An attach of session `session` of `harness` to thread `name`, from `transcript`.
pub(super) fn attach(
    name: &str,
    harness: &str,
    session: &str,
    transcript: Option<&Path>,
) -> Attach {
    Attach {
        thread: name.into(),
        harness: harness.into(),
        session: session.into(),
        transcript: transcript.map(Path::to_path_buf),
    }
}

/// A sync of session `session` of `harness`, from `transcript`.
pub(super) fn sync(harness: &str, session: &str, transcript: Option<&Path>) -> Sync {
    Sync {
        harness: harness.into(),
        session: session.into(),
        transcript: transcript.map(Path::to_path_buf),
    }
}

/// A detach of session `session` of `harness`.
pub(super) fn detach(harness: &str, session: &str) -> Detach {
    Detach {
        harness: harness.into(),
        session: session.into(),
    }
}

/// A carry of session `from` of `harness` to session `to`, from `to`'s `transcript`.
pub(super) fn carry(harness: &str, from: &str, to: &str, transcript: Option<&Path>) -> Carry {
    Carry {
        harness: harness.into(),
        from: from.into(),
        to: to.into(),
        transcript: transcript.map(Path::to_path_buf),
    }
}

/// The thread store of a new project at `dir`, with `threads`. A temporary directory's name
/// starts with a dot, which a project's name can't hold, so a `dir` without an `ai.toml` gets one
/// naming the project `a`: its folder sorts before those of [`init_beside`]'s projects, as the
/// directory's name did.
pub(super) fn init(dir: &Path, threads: &[&str]) -> Store {
    let toml = dir.join(crate::settings_file::FILE);
    if !toml.exists() {
        std::fs::write(&toml, "[project]\nname = \"a\"\n").unwrap();
    }
    Project::init_in(dir, &homes(dir)).unwrap();
    let s = open(dir);
    for t in threads {
        create(t).apply(&s).unwrap();
    }
    s
}

/// The thread store of a new project at `dir/<name>`, with `threads`, in the homes of the project
/// at `dir`.
pub(super) fn init_beside(dir: &Path, name: &str, threads: &[&str]) -> Store {
    let at = dir.join(name);
    std::fs::create_dir_all(&at).unwrap();
    Project::init_in(&at, &homes(dir)).unwrap();
    let s = Store::find_in(&homes(dir), &at).unwrap().unwrap();
    for t in threads {
        create(t).apply(&s).unwrap();
    }
    s
}

/// The thread store of the project at `dir`.
pub(super) fn open(dir: &Path) -> Store {
    Store::find_in(&homes(dir), dir).unwrap().unwrap()
}

/// The user's homes for the project at `dir`: in it, never the real ones.
pub(super) fn homes(dir: &Path) -> Homes {
    Homes::at(&dir.join("home"))
}

/// Waits, up to a minute, until `n` threads of this process wait for the lock on the file `p`,
/// which another holds: each has done all it does before taking that lock, and does nothing more
/// until the lock is let go. Linux lists each wait in `/proc/locks`, by the waiting process and
/// the file's inode; elsewhere this waits a fifth of a second instead, which a busy machine may
/// not give the threads enough time in.
pub(crate) fn waiting_for(p: &Path, n: usize) {
    #[cfg(target_os = "linux")]
    {
        use std::{
            fs,
            os::unix::fs::MetadataExt,
            thread,
            time::{Duration, Instant},
        };
        // The device /proc/locks names is not always the one stat gives, as on btrfs: the inode
        // alone tells the file.
        let inode = format!(":{}", fs::metadata(p).unwrap().ino());
        let pid = std::process::id().to_string();
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            // A wait reads `<id>: -> FLOCK ADVISORY WRITE <pid> <major>:<minor>:<inode> 0 EOF`.
            let waits = fs::read_to_string("/proc/locks")
                .unwrap()
                .lines()
                .filter(|l| {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    f.get(1..3) == Some(&["->", "FLOCK"][..])
                        && f.get(5) == Some(&pid.as_str())
                        && f.get(6).is_some_and(|d| d.ends_with(&inode))
                })
                .count();
            if waits >= n {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{waits} of {n} threads wait for the lock on {}",
                p.display()
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (p, n);
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}
