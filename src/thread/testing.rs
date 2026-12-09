//! The thread store's writes as the unit tests build them, and projects in temporary directories
//! for those tests.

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
