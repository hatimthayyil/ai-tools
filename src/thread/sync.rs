//! Reading sessions: a session's transcript through its harness's adapter, and the thread a
//! session is attached to.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::{
    harness::Harness,
    thread::{
        model::Transcript,
        record::Binding,
        store::{Store, Thread},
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

impl Store {
    /// The thread `session` is attached to, with its binding there.
    pub fn attached(&self, harness: &str, session: &str) -> Result<Option<(Thread, Binding)>> {
        let _lock = self.session_lock(harness, session)?;
        let Some(name) = self.owner(harness, session)? else {
            return Ok(None);
        };
        let t = self.thread(&name)?;
        let b = t.snapshot()?.binding(harness, session)?.with_context(|| {
            format!(
                "Session {harness} {session} is attached to {name}, which holds no record of it."
            )
        })?;
        Ok(Some((t, b)))
    }
}
