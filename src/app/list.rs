//! The list of threads, as `ai`'s server tells it, and a follower that brings it on as threads are made,
//! renamed, moved and written.
//!
//! The server knows a project by its id alone. Its name is that of the folder of `~/ai/projects` that holds
//! the id.

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    sync::Arc,
    thread,
    time::Duration,
};

use ai_server::{
    api::{ListedThread, Point},
    client::{Client, Error},
};
use anyhow::{Result, anyhow};
use app_core::{Project, Thread, ThreadKey};
use axum::http::StatusCode;
use tokio::runtime::Handle;

use super::tab::Tabs;
use crate::{
    error,
    file::AtPath,
    project::{PROJECTS, read_id},
    server,
    settings_file::Homes,
};

/// How long the server may take to answer, beside the wait for a change.
pub const ANSWER: Duration = Duration::from_secs(10);

/// How long one request waits for a change.
const WAIT: Duration = Duration::from_secs(50);

/// How long the follower waits before it asks a server again that did not answer.
const PAUSE: Duration = Duration::from_secs(2);

pub struct List {
    homes: Homes,
    /// The list is as it was there, or later.
    point: Point,
    threads: Vec<ListedThread>,
    /// The name of each project's folder, by the project's id.
    folders: HashMap<String, String>,
}

impl List {
    pub fn read(homes: &Homes, client: &Client) -> Result<List> {
        // The point first: what changes after it is told from it on.
        let first = client.changes(None, Duration::ZERO, ANSWER);
        let point = first.map_err(from_before)?.point;
        still_runs(homes, client)?;
        let mut list = List {
            homes: homes.clone(),
            point,
            threads: client.threads(None, ANSWER)?,
            folders: HashMap::new(),
        };
        list.look_up_folders()?;
        Ok(list)
    }

    /// Waits for a change up to `wait`, and takes it in: the threads that changed, if there are any.
    fn bring_on(&mut self, client: &Client, wait: Duration) -> Result<Brought> {
        let changes = client.changes(Some(&self.point), wait, ANSWER);
        let changes = changes.map_err(from_before)?;
        if changes.is_whole {
            self.threads.clear();
        }
        let brought = Brought {
            changed: changes.threads.iter().map(key).collect(),
            is_whole: changes.is_whole,
        };
        for thread in changes.threads {
            match self.threads.iter_mut().find(|t| t.id == thread.id) {
                Some(known) => *known = thread,
                None => self.threads.push(thread),
            }
        }
        self.point = changes.point;
        self.look_up_folders()?;
        Ok(brought)
    }

    /// Looks for the folders of the projects again, if there is one whose folder is not known.
    fn look_up_folders(&mut self) -> Result<()> {
        let is_known = |t: &ListedThread| self.folders.contains_key(&t.project.to_string());
        if self.threads.iter().all(is_known) {
            return Ok(());
        }
        let dir = self.homes.repo.join(PROJECTS);
        let folders = match fs::read_dir(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            folders => folders.at(&dir)?,
        };
        for folder in folders {
            let folder = folder.at(&dir)?;
            // One whose id cannot be read leaves its project without a name, and no other.
            if let Ok(Some(id)) = read_id(&folder.path()) {
                let name = folder.file_name().to_string_lossy().into_owned();
                self.folders.insert(id, name);
            }
        }
        Ok(())
    }

    /// In no order: the core puts them in the sidebar's.
    pub fn projects(&self) -> Vec<Project> {
        let mut projects: BTreeMap<String, Vec<Thread>> = BTreeMap::new();
        for t in &self.threads {
            let threads = projects.entry(t.project.to_string()).or_default();
            threads.push(Thread {
                key: key(t),
                name: t.name.clone(),
                last_active: None,
            });
        }
        let projects = projects.into_iter().map(|(id, threads)| Project {
            folder: self.folders.get(&id).cloned(),
            id,
            threads,
        });
        projects.collect()
    }

    fn all(&self) -> Vec<ThreadKey> {
        self.threads.iter().map(key).collect()
    }
}

/// What a change brought.
pub struct Brought {
    pub changed: Vec<ThreadKey>,
    /// Whether nothing holds any more of what the server told before.
    pub is_whole: bool,
}

fn key(thread: &ListedThread) -> ThreadKey {
    ThreadKey(thread.id.to_string())
}

/// Brings the tabs on with the server, for as long as the program runs. `list` is what they have; without
/// it they were told why. Where the server does not answer, the pages say so until it does again.
pub fn follow(tabs: Arc<Tabs>, list: Option<List>) -> io::Result<()> {
    // The tabs read threads on it.
    let runtime = Handle::current();
    let follow = move || {
        let _within = runtime.enter();
        let mut list = list;
        let mut is_lost = list.is_none();
        loop {
            // After a loss every thread is asked for anew: what was asked for meanwhile failed.
            let brought = match &mut list {
                Some(list) => bring_on(tabs.homes(), list, is_lost),
                None => read(tabs.homes()).map(|read| {
                    let changed = read.all();
                    list = Some(read);
                    Brought {
                        changed,
                        is_whole: true,
                    }
                }),
            };
            match (brought, &list) {
                (Ok(brought), Some(list)) => {
                    if !brought.changed.is_empty() || brought.is_whole || is_lost {
                        tabs.listed(list.projects(), brought);
                    }
                    is_lost = false;
                }
                (Err(e), _) => {
                    is_lost = true;
                    tabs.lost_server(&error::line(&e), list.is_some());
                    thread::sleep(PAUSE);
                }
                (Ok(_), None) => unreachable!("it was read"),
            }
        }
    };
    thread::Builder::new()
        .name("list".into())
        .spawn(follow)
        .map(drop)
}

/// A client of the server that runs, and an error where none does or where it stops. Where a service manager
/// listens, a request to either would start another server, and so undo that the user stopped this one: that
/// of a server that stops waits at the socket until the next one takes it. A server notes that it stops
/// before it answers those who wait for a change.
pub fn running(homes: &Homes) -> Result<Client> {
    let client = server::client_of_running(homes)?;
    still_runs(homes, &client)?;
    Ok(client)
}

/// Refuses as [`running`] does, for who asks more than once: each request has a connection of its own, and the
/// server can have begun to stop since the last.
pub fn still_runs(homes: &Homes, client: &Client) -> Result<()> {
    let data_folder = homes.machine.clone();
    match client.holder()? {
        Some(holder) if !holder.is_stopping => Ok(()),
        Some(holder) => Err(Error::Stopping {
            data_folder,
            process_id: holder.process_id,
        }
        .into()),
        None => Err(Error::NoServer(data_folder).into()),
    }
}

/// What to tell of the error `e` to a question for changes: a server that knows of them has the path.
fn from_before(e: Error) -> anyhow::Error {
    match e {
        Error::Refused { status, .. } if status == StatusCode::NOT_FOUND => anyhow!(
            "ai's server is older than this ai, and does not tell what changes yet. Restart it: run `ai \
             server stop`, and then `ai app` again."
        ),
        e => e.into(),
    }
}

fn bring_on(homes: &Homes, list: &mut List, is_lost: bool) -> Result<Brought> {
    let client = running(homes)?;
    let mut brought = list.bring_on(&client, if is_lost { Duration::ZERO } else { WAIT })?;
    if is_lost {
        brought.changed = list.all();
    }
    Ok(brought)
}

fn read(homes: &Homes) -> Result<List> {
    List::read(homes, &running(homes)?)
}
