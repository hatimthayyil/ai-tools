//! The index as a page gets it: JSON of these types, which are the contract with the pages.
//!
//! They are not the types the server keeps ([`super::index`]), so that a change there does not
//! change what a page is sent unless it is made here too. Every field is always present, `null`
//! when it has no value. Times are RFC 3339, in UTC.

use jiff::Timestamp;
use serde::Serialize;

use super::index;

/// `GET /index.json`.
#[derive(Serialize)]
pub struct Index<'i> {
    /// When `ai app` read the store. The index does not change after that.
    read_at: Timestamp,
    /// The project with the thread active last comes first.
    projects: Vec<Project<'i>>,
}

#[derive(Serialize)]
struct Project<'i> {
    /// The project's lasting id, which a rename does not change; `null` when it cannot be read.
    id: Option<&'i str>,
    /// The name of the project's folder of `~/ai/projects`: its name to the user, and what the
    /// address of each of its threads begins with.
    folder: &'i str,
    /// Why the project cannot be read, or what is wrong with it, as text for the user; else `null`.
    error: Option<&'i str>,
    /// The thread active last comes first. Empty when the project cannot be read.
    threads: Vec<Thread<'i>>,
}

#[derive(Serialize)]
struct Thread<'i> {
    /// The thread's name, by which alone its project knows it: a rename changes it.
    name: &'i str,
    /// The turns on the thread's newest branch; `null` when they cannot be read.
    turns: Option<usize>,
    /// The time of the thread's newest item; `null` when it has none or cannot be read.
    last_active: Option<Timestamp>,
    /// What of the thread cannot be read, and why, as text for the user; else `null`. `turns` may
    /// still have a value beside it.
    error: Option<&'i str>,
}

impl<'i> From<&'i index::Index> for Index<'i> {
    fn from(i: &'i index::Index) -> Index<'i> {
        Index {
            read_at: i.read,
            projects: i.projects.iter().map(Project::from).collect(),
        }
    }
}

impl<'i> From<&'i index::Project> for Project<'i> {
    fn from(p: &'i index::Project) -> Project<'i> {
        Project {
            id: p.id.as_deref(),
            folder: &p.folder,
            error: p.error.as_deref(),
            threads: p.threads.iter().map(Thread::from).collect(),
        }
    }
}

impl<'i> From<&'i index::Thread> for Thread<'i> {
    fn from(t: &'i index::Thread) -> Thread<'i> {
        Thread {
            name: &t.name,
            turns: t.turns,
            last_active: t.last_active,
            error: t.error.as_deref(),
        }
    }
}
