//! What `ai` knows about Claude Code as a harness, for every module that meets it: the form of a
//! session id, the variable that names the session running `ai`, Claude Code's configuration
//! directory, and where in it Claude Code keeps a session's transcript.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::Result;

/// The variable that names Claude Code's configuration directory.
pub const CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";

/// The variable Claude Code sets to the id of the session it runs a command in.
const SESSION: &str = "CLAUDE_CODE_SESSION_ID";

/// A new random (version 4) UUID, the form of a Claude Code session id.
pub fn uuid() -> Result<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b)?;
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &h[..8],
        &h[8..12],
        &h[12..16],
        &h[16..20],
        &h[20..]
    ))
}

/// The Claude Code session running this process, read through `var`.
pub fn session_id(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    var(SESSION).filter(|s| !s.is_empty())
}

/// Claude Code's configuration directory, read through `var`: `$CLAUDE_CONFIG_DIR`, else
/// `~/.claude`.
pub fn config_dir(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    var(CONFIG_DIR)
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(var("HOME")?).join(".claude")))
}

/// The configuration directory that keeps the session transcript `transcript`, which Claude
/// Code writes at `<directory>/projects/<project>/<session>.jsonl`; `None` for a path of
/// another shape.
pub fn config_of(transcript: &Path) -> Option<PathBuf> {
    let projects = transcript.parent()?.parent()?;
    (projects.file_name()? == "projects")
        .then(|| projects.parent().map(Path::to_path_buf))
        .flatten()
}

/// The name of the project directory that holds the sessions started in `cwd`.
pub fn project_dir(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Where Claude Code writes the transcript of `session` under `config`, for a session started
/// in `cwd`.
pub fn transcript_path(config: &Path, session: &str, cwd: &Path) -> PathBuf {
    config
        .join("projects")
        .join(project_dir(cwd))
        .join(format!("{session}.jsonl"))
}

/// The transcript of `session` under `config`: in the project directory of `cwd`, the
/// directory the session started in, else in whichever project directory holds it.
pub fn transcript(config: &Path, session: &str, cwd: &Path) -> Option<PathBuf> {
    if session.is_empty()
        || !session
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    let direct = transcript_path(config, session, cwd);
    if direct.is_file() {
        return Some(direct);
    }
    let file = format!("{session}.jsonl");
    fs::read_dir(config.join("projects"))
        .ok()?
        .flatten()
        .map(|e| e.path().join(&file))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuids_are_version_4() {
        let u = uuid().unwrap();
        assert_eq!(u.len(), 36);
        let parts: Vec<&str> = u.split('-').collect();
        assert_eq!(
            parts.iter().map(|p| p.len()).collect::<Vec<_>>(),
            [8, 4, 4, 4, 12]
        );
        assert!(parts[2].starts_with('4'));
        assert!("89ab".contains(&parts[3][..1]));
        assert_ne!(uuid().unwrap(), u);
    }

    #[test]
    fn transcripts_are_found_by_session_and_start_dir() {
        assert_eq!(
            project_dir(Path::new("/home/user/.cache/my_app")),
            "-home-user--cache-my-app"
        );
        let config = tempfile::TempDir::new().unwrap();
        let here = config.path().join("projects/-work-app");
        let other = config.path().join("projects/-elsewhere");
        fs::create_dir_all(&here).unwrap();
        fs::create_dir_all(&other).unwrap();
        for f in [
            here.join("s-1.jsonl"),
            other.join("s-1.jsonl"),
            other.join("s-2.jsonl"),
        ] {
            fs::write(f, "").unwrap();
        }
        let find = |s: &str| transcript(config.path(), s, Path::new("/work/app"));
        assert_eq!(find("s-1"), Some(here.join("s-1.jsonl")));
        assert_eq!(
            find("s-2"),
            Some(other.join("s-2.jsonl")),
            "moved or hashed"
        );
        assert_eq!(find("s-3"), None);
        assert_eq!(find("../-elsewhere/s-2"), None);
        let env = |pairs: &'static [(&str, &str)]| {
            move |k: &str| pairs.iter().find(|p| p.0 == k).map(|p| p.1.to_string())
        };
        assert_eq!(
            config_dir(env(&[("HOME", "/h")])),
            Some(PathBuf::from("/h/.claude"))
        );
        assert_eq!(
            config_dir(env(&[("HOME", "/h"), ("CLAUDE_CONFIG_DIR", "/c")])),
            Some(PathBuf::from("/c"))
        );
        assert_eq!(config_dir(env(&[])), None);
    }
}
