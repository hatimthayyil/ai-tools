//! The index: every project of `~/ai` and every thread of each, read once and then held in memory.
//!
//! It reads as `ai thread list` does, through the same functions, and only reads: it takes no lock,
//! makes no file and starts no program. What cannot be read is in the index too, with the error in
//! place of what it would have said, so one bad thread or project hides neither itself nor the rest.
//! A folder whose name is no thread's is passed over, as `ai thread list` passes over it.

use std::{
    cmp::Reverse,
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow, bail};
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
    /// The project whose thread was active last comes first; those with no active thread come last,
    /// by folder.
    pub projects: Vec<Project>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    /// Its lasting id; `None` when that is what cannot be read.
    pub id: Option<String>,
    /// The name of its folder of `~/ai/projects`, which its threads' addresses begin with.
    pub folder: String,
    /// Why the project cannot be read, or what is wrong with it.
    pub error: Option<String>,
    /// In the order of [`Store::list`]: the last active first, then those with no turn, by name.
    pub threads: Vec<Thread>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub name: String,
    /// The turns on its newest branch; `None` when they cannot be read.
    pub turns: Option<usize>,
    /// The time of its newest item; `None` while it has none, or when it cannot be read.
    pub last_active: Option<Timestamp>,
    /// Why the thread, or its record of what it read of its sessions' files, cannot be read.
    pub error: Option<String>,
}

impl Index {
    /// Reads every project and thread of `homes`. An error when that leaves nothing to show: there
    /// is no folder of projects, or there are projects and none of them can be read.
    pub fn read(homes: &Homes) -> Result<Index> {
        let read = Timestamp::now();
        let dir = homes.repo.join(PROJECTS);
        let mut projects: Vec<Project> = folders(&dir)?
            .into_iter()
            .filter_map(|folder| Project::read(homes, folder))
            .collect();
        if projects.iter().all(|p| p.error.is_some())
            && let Some(first) = projects.first()
            && let Some(e) = &first.error
        {
            bail!(
                "None of the projects in {} can be read. The first is {}: {e}",
                pretty(&dir),
                first.folder
            );
        }
        tell_shared_ids(&mut projects);
        projects.sort_by_key(|p| Reverse(p.threads.first().and_then(|t| t.last_active)));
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
fn tell_shared_ids(projects: &mut [Project]) {
    let ids: Vec<(Option<String>, String)> = projects
        .iter()
        .map(|p| (p.id.clone(), p.folder.clone()))
        .collect();
    for p in projects.iter_mut().filter(|p| p.error.is_none()) {
        let others: Vec<&str> = ids
            .iter()
            .filter(|(id, folder)| *id == p.id && *folder != p.folder)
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

impl Project {
    /// The project whose folder is `root`; `None` when `root` holds neither a project's id nor
    /// threads, so is no project's.
    fn read(homes: &Homes, root: PathBuf) -> Option<Project> {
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
            Ok(threads) => (threads, None),
            Err(e) => (Vec::new(), Some(error::line(&e))),
        };
        let mut threads: Vec<Thread> = threads.iter().map(Thread::read).collect();
        threads.sort_by_key(|t| Reverse(t.last_active));
        Some(Project {
            id,
            folder,
            error,
            threads,
        })
    }
}

impl Thread {
    fn read(thread: &thread::Thread) -> Thread {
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
}
