//! The index: the projects and threads there are, in the sidebar's order.

use std::cmp::Reverse;

use jiff::Timestamp;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    /// What tells it from others.
    pub id: String,
    /// The name that it was given, if it was.
    pub name: Option<String>,
    /// Its folder of `~/ai/projects`, where it has one. The core does not use it. What still reads those
    /// folders names a project by it.
    pub folder: Option<String>,
    pub threads: Vec<Thread>,
}

impl Project {
    /// What the user reads.
    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.id)
    }
}

/// A thread's row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub key: ThreadKey,
    pub name: String,
    /// `None` when it is empty, or not known. `ai`'s server does not tell it.
    pub last_active: Option<Timestamp>,
}

/// Which thread: the id that `ai`'s server gave it, which it keeps.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThreadKey(pub String);

/// A thread of the folders under `~/ai/projects`: its project's folder and its name. The core does not
/// use it. What still reads those folders names a thread by it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ThreadId {
    pub project: String,
    pub name: String,
}

/// Puts what was active last first, and what has no time last. Equals stand by name.
pub(crate) fn sort(projects: &mut [Project]) {
    for p in projects.iter_mut() {
        p.threads.sort_by(|a, b| {
            (Reverse(a.last_active), &a.name).cmp(&(Reverse(b.last_active), &b.name))
        });
    }
    // The first thread is now the project's last active one.
    let time = |p: &Project| Reverse(p.threads.first().and_then(|t| t.last_active));
    projects.sort_by(|a, b| (time(a), a.name()).cmp(&(time(b), b.name())));
}

/// The thread `key` and its project.
pub fn find<'a>(projects: &'a [Project], key: &ThreadKey) -> Option<(&'a Project, &'a Thread)> {
    projects
        .iter()
        .find_map(|p| Some((p, p.threads.iter().find(|t| t.key == *key)?)))
}
