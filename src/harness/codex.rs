//! Codex: the variables it sets in the commands its sessions run, its home folder, and where in
//! it it keeps a session's transcript, one rollout file per session under
//! `sessions/YYYY/MM/DD/`, which `ai thread` cannot read. So ai finds a Codex session and the
//! model it uses, and can neither read, start, resume nor ask about one.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, bail};

use crate::{
    harness::{Env, Harness, Launch, Start, capture_at, last_model},
    thread::model::{Item, Transcript},
};

/// OpenAI's Codex CLI, `codex`.
pub struct Codex;

/// The variables Codex sets in the commands its sessions run.
const MARKERS: [&str; 3] = [
    "CODEX_THREAD_ID",
    "CODEX_SANDBOX",
    "CODEX_SANDBOX_NETWORK_DISABLED",
];

/// The variable Codex sets to the id of the session a command runs in. Hook commands do not
/// get it.
const SESSION: &str = "CODEX_THREAD_ID";

impl Harness for Codex {
    fn name(&self) -> &'static str {
        "codex"
    }

    /// Codex sets one of [`MARKERS`] in the commands its sessions run; one set to nothing says
    /// nothing.
    fn present(&self, var: Env) -> bool {
        MARKERS
            .iter()
            .any(|k| var(k).is_some_and(|v| !v.is_empty()))
    }

    /// `CODEX_THREAD_ID`, unless it is set to nothing.
    fn session(&self, var: Env) -> Option<String> {
        var(SESSION).filter(|v| !v.is_empty())
    }

    /// The rollout file of `session` under the home folder `var` names ([`home`]). Codex files a
    /// session by the day it began, not by the folder it runs in, so `cwd` tells nothing.
    fn transcript(&self, var: Env, session: &str, _cwd: &Path) -> Option<PathBuf> {
        rollout(var, session)
    }

    /// The model of the last turn in `session`'s rollout file, found through `var`.
    fn model(&self, var: Env, session: &str) -> Option<String> {
        let path = rollout(var, session)?;
        last_model(&path, r#""type":"turn_context""#, "/payload/model")
    }

    /// None: ai asks Codex nothing under a session's home folder, and keeps none.
    fn config_of(&self, _transcript: &Path) -> Option<PathBuf> {
        None
    }

    /// The session's rollout file at `path`, which ai cannot read: empty while there is no file,
    /// an error once there is.
    fn read(&self, _session: &str, path: &Path) -> Result<Transcript> {
        let parent = path
            .parent()
            .context("A transcript needs a parent directory.")?;
        let mut files = BTreeMap::new();
        capture_at(path, parent, &mut files, false)?;
        if files.is_empty() {
            return Ok(Transcript::default());
        }
        bail!("ai thread cannot read codex sessions.")
    }

    /// An error: ai cannot read a rollout file.
    fn items(&self, _session: &str, _path: &Path) -> Result<Vec<Item>> {
        bail!("ai thread cannot read codex sessions.")
    }

    /// No file: ai reads no Codex session, so no thread has read a file of one that Codex could
    /// rewrite. Which of its files Codex rewrites is for its reader to say.
    fn rewrites(&self, _path: &Path) -> bool {
        false
    }

    /// Any `address`: Codex sets no session's name, and cuts none.
    fn session_name<'a>(&self, address: &'a str) -> Result<&'a str> {
        Ok(address)
    }

    /// An error: ai knows no way to ask Codex which of its sessions run.
    fn running(&self, _configs: &[PathBuf]) -> Result<BTreeMap<String, Option<String>>> {
        bail!("ai thread cannot tell which codex sessions run.")
    }

    /// An error: ai cannot read a rollout file, so it cannot tell.
    fn ran_in(&self, _path: &Path) -> Result<Option<PathBuf>> {
        bail!("ai thread cannot tell where codex sessions ran.")
    }

    /// An error: ai knows no way to start a Codex session.
    fn start(&self, _launch: &Launch) -> Result<Start> {
        bail!("ai thread cannot start codex sessions.")
    }

    /// An error: ai knows no way to resume a Codex session.
    fn resume(&self, _session: &str, _launch: &Launch) -> Result<Command> {
        bail!("ai thread cannot resume codex sessions.")
    }
}

/// Codex's home folder, read through `var`: `$CODEX_HOME`, else `~/.codex`.
fn home(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    var("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(var("HOME")?).join(".codex")))
}

/// The rollout file of `session` under the home folder `var` names, the newest day first.
fn rollout(var: impl Fn(&str) -> Option<String>, session: &str) -> Option<PathBuf> {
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
