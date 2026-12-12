//! Reading sessions: a session's transcript through its harness's adapter, and the thread a
//! session is attached to.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::{
    harness::Harness,
    thread::{
        claude,
        model::Transcript,
        record::Binding,
        source,
        store::{Store, Thread},
    },
};

/// The configuration directory of the `harness` that keeps the session transcript `transcript`,
/// the path as the harness gives it; `None` when the path doesn't tell, and for a harness ai
/// does not know, whose folders it knows nothing of.
pub fn config_of(harness: &str, transcript: &Path) -> Option<PathBuf> {
    harness.parse::<Harness>().ok()?.config_of(transcript)
}

/// The session's transcript at `path`, read by its harness's adapter; empty if it does not
/// exist yet.
pub fn read(harness: &str, session: &str, path: Option<&Path>) -> Result<Transcript> {
    let Some(path) = path else {
        return Ok(Transcript::default());
    };
    let files = source::capture(path)?;
    if files.is_empty() {
        return Ok(Transcript::default());
    }
    let name = Path::new(
        path.file_name()
            .ok_or_else(|| anyhow::anyhow!("A transcript needs a file name."))?,
    );
    let dir = path
        .parent()
        .context("A transcript needs a parent directory.")?;
    match harness {
        claude::HARNESS => {
            let items = files
                .get(name)
                .map_or_else(Vec::new, |bytes| claude::parse_bytes(session, bytes));
            let agents = claude::subagents_from(dir, &files, &name.with_extension(""), session)?;
            let rewritten = files
                .keys()
                .filter(|f| claude::rewrites(f))
                .cloned()
                .collect();
            Ok(Transcript {
                items,
                agents,
                files,
                rewritten,
                dir: dir.to_path_buf(),
                main: name.to_path_buf(),
            })
        }
        _ => bail!("ai thread cannot read {harness} sessions."),
    }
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
