//! What the store knows of a thread that a conversation needs: which harness has its newest session,
//! and a directory to run `ai` in. The store says of a project only what it is called, and a session's
//! transcript where it ran.

use std::{collections::HashSet, path::PathBuf};

use anyhow::{Context, Result, bail};

use uuid::Uuid;

use crate::{
    harness::Harness,
    pid::Process,
    settings_file::Homes,
    thread::{Binding, Snapshot, Store},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// The harness of the thread's newest session.
    pub harness: Harness,
    /// A directory of the project: where the newest session ran that ran in one that is still there.
    pub dir: PathBuf,
    /// The ids of what the thread has of other sessions than the newest, the user's messages among
    /// them. The harness knows those of the newest one.
    pub known: HashSet<Uuid>,
}

/// Where thread `thread` of the project in folder `project` goes on.
pub fn find(homes: &Homes, project: &str, thread: &str) -> Result<Place> {
    let (store, snapshot) = read(homes, project, thread)?;
    let mut sessions: Vec<Binding> = snapshot.bindings()?;
    sessions.retain(|b| b.tip.is_some());
    // Furthest along the thread first, as `ai thread resume` chooses.
    sessions.sort_by_key(|b| std::cmp::Reverse((b.tip.or(b.graft), b.attached)));
    let Some(newest) = sessions.first() else {
        bail!(
            "Thread {thread} has no session to go on with. Start one in a terminal, in the \
             project's checkout: ai thread resume {thread}"
        );
    };
    let ran_in = |b: &Binding| {
        let adapter = b.harness.parse::<Harness>().ok()?.adapter();
        adapter.ran_in(b.transcript.as_deref()?).ok()?
    };
    let dir = sessions.iter().filter_map(ran_in).find(|d| store.holds(d));
    let known = (snapshot.heads()?.iter())
        .filter(|h| h.session != newest.session)
        .filter_map(|h| Uuid::parse_str(&h.entry).ok())
        .collect();
    Ok(Place {
        known,
        harness: newest.harness.parse()?,
        dir: dir.with_context(|| {
            format!(
                "No session of thread {thread} tells where project {project} is on this machine, so \
                 it cannot go on here. Go on in a terminal, in the project's checkout: ai thread \
                 resume {thread}"
            )
        })?,
    })
}

/// Has `process` hold `session`, which it went on in. An error when another process holds it.
pub fn hold(
    homes: &Homes,
    project: &str,
    harness: Harness,
    session: &str,
    process: Process,
) -> Result<()> {
    let store = Store::named(homes, project, &homes.repo)?;
    match store.hold(harness.name(), session, process)? {
        None => Ok(()),
        Some(other) => bail!("Session {session} is held by process {} too.", other.id),
    }
}

/// Whether the thread has the item of entry `entry` of `session`.
pub fn has(
    homes: &Homes,
    project: &str,
    thread: &str,
    harness: Harness,
    session: &str,
    entry: &str,
) -> Result<bool> {
    let (_, snapshot) = read(homes, project, thread)?;
    let heads = snapshot.heads()?;
    Ok(heads.iter().rev().any(|head| {
        head.entry == entry && head.session == session && head.harness == harness.name()
    }))
}

fn read(homes: &Homes, project: &str, thread: &str) -> Result<(Store, Snapshot)> {
    let store = Store::named(homes, project, &homes.repo)?;
    let snapshot = store.existing(thread)?.snapshot()?;
    Ok((store, snapshot))
}
