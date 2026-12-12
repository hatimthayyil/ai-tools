//! The Claude Code adapter: finds the sessions Claude Code runs, names them, and tells where
//! one ran.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::{
    command,
    harness::claude::{CONFIG_DIR, config_dir},
};

/// The name a binding gives Claude Code as its harness.
pub const HARNESS: &str = "claude";

/// How long `claude agents --json` may take to list the sessions before the command that asked
/// fails.
const AGENTS_LIMIT: Duration = Duration::from_secs(60);

/// The most characters Claude Code keeps of a session's name, from `--name` or `/rename`.
const NAME_MAX: usize = 200;

/// `address` as the name of a Claude Code session, the name other sessions send messages to;
/// an error if Claude Code would cut it.
pub fn session_name(address: &str) -> Result<&str> {
    let n = address.chars().count();
    if n > NAME_MAX {
        bail!(
            "Claude Code cuts a session's name at {NAME_MAX} characters, and {address} has {n}. \
             Give the thread, or the project's folder, a shorter name."
        );
    }
    Ok(address)
}

/// The sessions Claude Code runs on this machine, by session id, each with its name if it has
/// one: those `claude agents --json` lists, every live session and each background session
/// still working or blocked. Claude Code lists the sessions of one configuration directory, so
/// it is asked under ai's own environment, and under each of `configs` that exists, the
/// directories other sessions were started under.
pub fn running(
    configs: impl IntoIterator<Item = PathBuf>,
) -> Result<BTreeMap<String, Option<String>>> {
    let var = |k: &str| std::env::var(k).ok();
    let usual = config_dir(|k| var(k).filter(|_| k != CONFIG_DIR));
    let mut asked: BTreeSet<Option<PathBuf>> =
        [var(CONFIG_DIR).filter(|v| !v.is_empty()).map(PathBuf::from)].into();
    asked.extend(
        configs
            .into_iter()
            .filter(|c| c.is_dir())
            .map(|c| (Some(&c) != usual.as_ref()).then_some(c)),
    );
    let mut all = BTreeMap::new();
    for config in asked {
        all.extend(running_under(config.as_deref())?);
    }
    Ok(all)
}

/// The sessions `claude agents --json` lists under the configuration directory `config`, the
/// usual one when `None`.
fn running_under(config: Option<&Path>) -> Result<BTreeMap<String, Option<String>>> {
    let mut claude = Command::new("claude");
    match config {
        Some(dir) => claude.env(CONFIG_DIR, dir),
        None => claude.env_remove(CONFIG_DIR),
    };
    listed(&mut claude, AGENTS_LIMIT)
}

/// The sessions `claude`, Claude Code, lists when run as `claude agents --json`, if it ends
/// within `limit`.
fn listed(claude: &mut Command, limit: Duration) -> Result<BTreeMap<String, Option<String>>> {
    claude.args(["agents", "--json"]).stderr(Stdio::piped());
    let o = command::output(claude, limit)
        .map_err(|e| anyhow!("cannot run claude agents --json: {e}"))?
        .with_context(|| {
            format!("claude agents --json did not end within {limit:?}, so it was stopped.")
        })?;
    if !o.status.success() {
        bail!(
            "claude agents --json failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
    }
    parse_running(&o.stdout)
}

/// The sessions in `claude agents --json`'s output `bytes`, as [`running`] gives them.
fn parse_running(bytes: &[u8]) -> Result<BTreeMap<String, Option<String>>> {
    let sessions: Vec<Value> = serde_json::from_slice(bytes)
        .map_err(|e| anyhow!("claude agents --json printed what ai cannot read: {e}"))?;
    Ok(sessions
        .iter()
        .filter_map(|s| {
            let id = s["sessionId"].as_str()?;
            Some((id.to_string(), s["name"].as_str().map(String::from)))
        })
        .collect())
}

/// The directory the session of the transcript at `path` ran in: the `cwd` of its first entry
/// that records one.
pub fn session_dir(path: &Path) -> Option<PathBuf> {
    let f = fs::File::open(path).ok()?;
    io::BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .find_map(|l| {
            let v: Value = serde_json::from_str(&l).ok()?;
            v["cwd"]
                .as_str()
                .filter(|d| !d.is_empty())
                .map(PathBuf::from)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_sessions_read_from_claude_agents_json() {
        let json = br#"[
            {"cwd": "/r", "kind": "interactive", "startedAt": 1, "pid": 7, "status": "idle",
             "sessionId": "s-1", "name": "repo.dev"},
            {"cwd": "/r", "kind": "background", "startedAt": 2, "id": "bg1", "state": "working",
             "sessionId": "s-2"},
            {"cwd": "/r", "kind": "interactive", "startedAt": 3, "pid": 9, "status": "busy"}
        ]"#;
        assert_eq!(
            parse_running(json).unwrap(),
            BTreeMap::from([
                ("s-1".to_string(), Some("repo.dev".to_string())),
                ("s-2".to_string(), None),
            ])
        );
        assert!(parse_running(b"[]").unwrap().is_empty());
        let e = parse_running(b"").unwrap_err().to_string();
        assert!(
            e.starts_with("claude agents --json printed what ai cannot read: "),
            "{e}"
        );
    }

    #[test]
    fn a_claude_that_hangs_is_stopped_at_the_limit() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::TempDir::new().unwrap();
        let fake = tmp.path().join("claude");
        fs::write(&fake, "#!/bin/sh\nsleep 30\n").unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let began = std::time::Instant::now();
        let e = listed(&mut Command::new(&fake), Duration::from_millis(300)).unwrap_err();
        assert!(
            began.elapsed() < Duration::from_secs(5),
            "{:?}",
            began.elapsed()
        );
        assert_eq!(
            e.to_string(),
            "claude agents --json did not end within 300ms, so it was stopped."
        );
    }

    #[test]
    fn a_session_name_is_its_address_up_to_the_characters_claude_code_keeps() {
        let fits = format!("p.{}", "a".repeat(NAME_MAX - 2));
        assert_eq!(session_name(&fits).unwrap(), fits);
        let wide = format!("p.{}", "é".repeat(NAME_MAX - 2));
        assert_eq!(
            session_name(&wide).unwrap(),
            wide,
            "characters count, not bytes"
        );
        let over = format!("{fits}a");
        let e = session_name(&over).unwrap_err().to_string();
        assert!(
            e.contains("at 200 characters") && e.contains("has 201"),
            "{e}"
        );
    }
}
