//! Codex: the variables it sets in the commands its sessions run, its home folder, and where in
//! it it keeps a session's transcript, one rollout file per session under
//! `sessions/YYYY/MM/DD/`, which `ai thread` cannot read.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use crate::thread::model::Transcript;

/// The variables Codex sets in the commands its sessions run.
const MARKERS: [&str; 3] = [
    "CODEX_THREAD_ID",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
];

/// The variable Codex sets to the id of the session a command runs in. Hook commands do not
/// get it.
const SESSION: &str = "CODEX_THREAD_ID";

/// Whether `var` says this process runs under Codex.
pub(super) fn present(var: impl Fn(&str) -> Option<String>) -> bool {
    MARKERS.iter().any(|k| var(k).is_some())
}

/// The Codex session running this process, read through `var`.
pub(super) fn session(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    var(SESSION)
}

/// Codex's home folder, read through `var`: `$CODEX_HOME`, else `~/.codex`.
fn home(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    var("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(var("HOME")?).join(".codex")))
}

/// The rollout file of `session` under the home folder `var` names, the newest day first.
pub(super) fn transcript(var: impl Fn(&str) -> Option<String>, session: &str) -> Option<PathBuf> {
    if !session
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    let suffix = format!("-{session}.jsonl");
    newest_first(&home(var)?.join("sessions"), 3)
        .into_iter()
        .find(|p| p.to_str().is_some_and(|s| s.ends_with(&suffix)))
}

/// The paths `depth` folders below `dir`, each folder's newest name first.
fn newest_first(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    paths.sort_unstable_by(|a, b| b.cmp(a));
    if depth == 0 {
        return paths;
    }
    paths
        .iter()
        .filter(|p| p.is_dir())
        .flat_map(|p| newest_first(p, depth - 1))
        .collect()
}

/// The model of the last turn in `session`'s rollout file, found through `var`.
pub(super) fn model(var: impl Fn(&str) -> Option<String>, session: &str) -> Option<String> {
    let path = transcript(var, session)?;
    super::last_model(&path, r#""type":"turn_context""#, "/payload/model")
}

/// The session's rollout file at `path`, which ai cannot read: empty while there is no file, an
/// error once there is.
pub(super) fn read(path: &Path) -> Result<Transcript> {
    let parent = path
        .parent()
        .context("A transcript needs a parent directory.")?;
    let mut files = BTreeMap::new();
    super::capture_at(path, parent, &mut files, false)?;
    if files.is_empty() {
        return Ok(Transcript::default());
    }
    bail!("ai thread cannot read codex sessions.")
}
