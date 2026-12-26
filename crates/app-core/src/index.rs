//! The index: the projects and threads there are, in the sidebar's order.

use std::cmp::Reverse;

use jiff::Timestamp;

/// A project, by its folder: two folders can share a project's lasting id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Project {
    /// The name of its folder of `~/ai/projects`.
    pub folder: String,
    /// Why the project cannot be read, or what is wrong with it.
    pub error: Option<String>,
    pub threads: Vec<Thread>,
}

/// A thread's row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Thread {
    pub name: String,
    /// `None` when they cannot be read.
    pub turns: Option<usize>,
    /// `None` when it is empty, or cannot be read.
    pub last_active: Option<Timestamp>,
    /// What of the thread cannot be read, and why.
    pub error: Option<String>,
}

/// Which thread: its project's folder and its name.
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
    projects.sort_by(|a, b| (time(a), &a.folder).cmp(&(time(b), &b.folder)));
}

pub(crate) fn holds(projects: &[Project], thread: &ThreadId) -> bool {
    projects
        .iter()
        .filter(|p| p.folder == thread.project)
        .any(|p| p.threads.iter().any(|t| t.name == thread.name))
}
