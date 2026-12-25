//! Reading sessions: a session's transcript through its harness's adapter, and the thread a
//! session is attached to.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use jiff::Timestamp;

use crate::{
    error,
    harness::Harness,
    thread::{
        model::Transcript,
        record::Binding,
        store::{Store, Thread, only_one},
    },
};

/// The configuration directory of the `harness` that keeps the session transcript `transcript`,
/// the path as the harness gives it; `None` when the path doesn't tell. An error for a harness
/// ai does not know.
pub(super) fn config_of(harness: &str, transcript: &Path) -> Result<Option<PathBuf>> {
    Ok(harness.parse::<Harness>()?.adapter().config_of(transcript))
}

/// The session's transcript at `path`, read by its harness's adapter
/// ([`crate::harness::Adapter::read`]); empty while there is none. An error for a harness ai does
/// not know.
pub fn read(harness: &str, session: &str, path: Option<&Path>) -> Result<Transcript> {
    let Some(path) = path else {
        return Ok(Transcript::default());
    };
    harness.parse::<Harness>()?.adapter().read(session, path)
}

/// Sessions a conversation went on through, in order, each with its transcript.
pub(super) type Way = Vec<(String, PathBuf)>;

impl Store {
    /// The way the conversation came to `session`, as the ends of transcripts on this machine tell
    /// it ([`crate::harness::Adapter::went_on_in`]): a session attached to a thread of the project,
    /// then those it went on through that no thread has met, up to the one that went on in
    /// `session`. Empty when there is none. A session leads nowhere once the user detached it, and
    /// to none it went on in before it was attached: that one was on no thread then. Beside it,
    /// why each thread that could not be read was not looked in.
    pub(super) fn way_to(&self, harness: Harness, session: &str) -> Result<(Way, Vec<String>)> {
        let mut met: BTreeMap<String, Option<(PathBuf, Timestamp)>> = BTreeMap::new();
        let mut unread = Vec::new();
        for t in self.threads()? {
            match t.snapshot().and_then(|s| s.bindings()) {
                Ok(bindings) => {
                    for b in bindings {
                        if b.harness != harness.name() {
                            continue;
                        }
                        let attached = b
                            .transcript
                            .clone()
                            .filter(|_| b.is_attached())
                            .map(|path| (path, b.attached));
                        let known = met.entry(b.session).or_default();
                        *known = attached.or(known.take());
                    }
                }
                Err(e) => unread.push(error::line(&e)),
            }
        }
        let mut seen: BTreeSet<String> = met.keys().cloned().collect();
        let mut ways: Vec<(Way, Option<Timestamp>)> = met
            .into_iter()
            .filter_map(|(s, attached)| {
                let (path, since) = attached?;
                Some((vec![(s, path)], Some(since)))
            })
            .collect();
        while let Some((way, since)) = ways.pop() {
            let Some((_, last)) = way.last() else {
                continue;
            };
            for next in harness.adapter().went_on_in(last) {
                if next.at.zip(since).is_some_and(|(at, since)| at < since) {
                    continue;
                }
                if next.session == session {
                    return Ok((way, unread));
                }
                if seen.insert(next.session.clone()) {
                    let on = (next.session, next.transcript);
                    ways.push((way.iter().cloned().chain([on]).collect(), None));
                }
            }
        }
        Ok((Way::new(), unread))
    }

    /// The thread `session` is attached to, with its binding there.
    pub fn attached(&self, harness: &str, session: &str) -> Result<Option<(Thread, Binding)>> {
        let _lock = self.session_lock(harness, session)?;
        let Some(name) = self.owner(harness, session)? else {
            return Ok(None);
        };
        let t = self.thread(&name)?;
        let b = bound(&t, harness, session)?;
        Ok(Some((t, b)))
    }

    /// Whether `session` is attached to `t`, with the errors of [`Store::attached`] when it is: if
    /// it is attached to another thread too, or `t` holds no record of it. Another thread whose
    /// attachments cannot be read is passed over.
    pub fn attached_to(&self, t: &Thread, harness: &str, session: &str) -> Result<bool> {
        let _lock = self.session_lock(harness, session)?;
        if !t.holds(harness, session)? {
            return Ok(false);
        }
        let owners = (self.threads()?.into_iter())
            .filter(|o| o.holds(harness, session).unwrap_or(false))
            .map(|o| o.name().to_string())
            .collect();
        only_one(harness, session, owners)?;
        bound(t, harness, session)?;
        Ok(true)
    }
}

/// The binding of `session`, which is attached to `t`, there.
fn bound(t: &Thread, harness: &str, session: &str) -> Result<Binding> {
    let name = t.name();
    t.snapshot()?.binding(harness, session)?.with_context(|| {
        format!("Session {harness} {session} is attached to {name}, which holds no record of it.")
    })
}
