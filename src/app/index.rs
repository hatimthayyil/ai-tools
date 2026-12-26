//! The index: every project of `~/ai` and every thread of each, read once and then held in memory.
//!
//! It reads as `ai thread list` does, through the same functions, and only reads: it takes no lock,
//! makes no file and starts no program. What cannot be read is in the index too, with the error in
//! place of what it would have said, so one bad thread or project hides neither itself nor the rest.
//! A folder whose name is no thread's is passed over, as `ai thread list` passes over it.
//!
//! It has no order: the core puts the projects and threads in the sidebar's.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow, bail};
use app_core::{Project, Thread};
use jiff::Timestamp;

use crate::{
    error,
    file::{AtPath, pretty},
    project::{PROJECTS, read_id},
    settings_file::Homes,
    thread::{self, OLD_DIR, Store, THREADS},
};

/// Every project and thread, as they were when it was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Index {
    /// When the reading began.
    pub read: Timestamp,
    pub projects: Vec<Project>,
}

impl Index {
    /// Reads every project and thread of `homes`. An error when that leaves nothing to show: there
    /// is no folder of projects, or there are projects and none of them can be read.
    pub fn read(homes: &Homes) -> Result<Index> {
        let read = Timestamp::now();
        let dir = homes.repo.join(PROJECTS);
        let mut all: Vec<(Option<String>, Project)> = folders(&dir)?
            .into_iter()
            .filter_map(|folder| project(homes, folder))
            .collect();
        if all.iter().all(|(_, p)| p.error.is_some())
            && let Some((_, first)) = all.first()
            && let Some(e) = &first.error
        {
            bail!(
                "None of the projects in {} can be read. The first is {}: {e}",
                pretty(&dir),
                first.folder
            );
        }
        tell_shared_ids(&mut all);
        let projects = all.into_iter().map(|(_, p)| p).collect();
        Ok(Index { read, projects })
    }

    /// How many threads it holds.
    pub fn threads(&self) -> usize {
        self.projects.iter().map(|p| p.threads.len()).sum()
    }

    /// How many of its projects and threads have an error.
    pub fn errors(&self) -> usize {
        let of = |p: &Project| {
            usize::from(p.error.is_some()) + p.threads.iter().filter(|t| t.error.is_some()).count()
        };
        self.projects.iter().map(of).sum()
    }
}

/// What is in `dir`, the folder of projects, by name.
fn folders(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => bail!(
            "There is no {}, so there are no threads to show. Run `ai init` in a project's top \
             directory.",
            pretty(dir)
        ),
        entries => entries.at(dir)?,
    };
    let mut folders = entries
        .map(|e| Ok(e.at(dir)?.path()))
        .collect::<Result<Vec<_>>>()?;
    folders.sort();
    Ok(folders)
}

/// Gives each project whose id another folder holds too an error that says so: `ai` refuses such a
/// project in its checkout, and an id that is not one project's cannot tell projects apart.
fn tell_shared_ids(projects: &mut [(Option<String>, Project)]) {
    let ids: Vec<(Option<String>, String)> = projects
        .iter()
        .map(|(id, p)| (id.clone(), p.folder.clone()))
        .collect();
    for (own, p) in projects.iter_mut().filter(|(_, p)| p.error.is_none()) {
        let others: Vec<&str> = ids
            .iter()
            .filter(|(id, folder)| id == own && *folder != p.folder)
            .map(|(_, folder)| folder.as_str())
            .collect();
        if !others.is_empty() {
            p.error = Some(format!(
                "Its id is also the id of {}. `ai thread list` in the project's checkout says how \
                 to make them one.",
                others.join(" and ")
            ));
        }
    }
}

/// The project whose folder is `root`, with its lasting id, which is `None` when that is what cannot
/// be read. `None` when `root` holds neither a project's id nor threads, so is no project's.
fn project(homes: &Homes, root: PathBuf) -> Option<(Option<String>, Project)> {
    let folder = root.file_name().unwrap_or_default().to_string_lossy();
    let folder = folder.into_owned();
    let (id, threads) = match read_id(&root) {
        Ok(Some(id)) => {
            let store = Store::in_folder(homes, root, id.clone(), &homes.repo);
            (Some(id), store.and_then(|s| s.threads()))
        }
        Ok(None) if [THREADS, OLD_DIR].iter().any(|d| root.join(d).exists()) => {
            let e = anyhow!(
                "{} holds threads, but no id to say which project's they are.",
                pretty(&root)
            );
            (None, Err(e))
        }
        Ok(None) => return None,
        Err(e) => (None, Err(e)),
    };
    let (threads, error) = match threads {
        Ok(threads) => (threads.iter().map(row).collect(), None),
        Err(e) => (Vec::new(), Some(error::line(&e))),
    };
    let project = Project {
        folder,
        error,
        threads,
    };
    Some((id, project))
}

/// A thread's row: the turns on its newest branch, and the time of its newest item. An error can be
/// of its record of what it read of its sessions' files alone, and then stands beside them.
fn row(thread: &thread::Thread) -> Thread {
    let name = thread.name().to_owned();
    match thread.info() {
        Ok(info) => Thread {
            name,
            turns: Some(info.turns),
            last_active: info.newest.map(|h| h.ts),
            error: info.sources.err(),
        },
        Err(e) => Thread {
            name,
            turns: None,
            last_active: None,
            error: Some(error::line(&e)),
        },
    }
}
