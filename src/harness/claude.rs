//! Claude Code: the variables it sets in the sessions it runs, its configuration folder, where
//! in it it keeps a session's transcript, and how to read one ([`read`]).

pub(super) mod read;

use std::{
    fs,
    path::{Path, PathBuf},
};

/// The variable that names Claude Code's configuration folder.
pub(crate) const CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";

/// The variable Claude Code sets to the id of the session it runs a command in.
const SESSION: &str = "CLAUDE_CODE_SESSION_ID";

/// The variable Claude Code sets in every command it runs.
const MARKER: &str = "CLAUDECODE";

/// Whether `var` says this process runs under Claude Code.
pub(super) fn present(var: impl Fn(&str) -> Option<String>) -> bool {
    var(MARKER).is_some()
}

/// The Claude Code session running this process, read through `var`.
pub(super) fn session(var: impl Fn(&str) -> Option<String>) -> Option<String> {
    var(SESSION)
}

/// Claude Code's configuration folder, read through `var`: `$CLAUDE_CONFIG_DIR`, else
/// `~/.claude`.
pub(crate) fn config_dir(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    var(CONFIG_DIR)
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(var("HOME")?).join(".claude")))
}

/// The configuration folder that keeps the session transcript `transcript`, which Claude Code
/// writes at `<folder>/projects/<project>/<session>.jsonl`; `None` for a path of another shape.
pub(super) fn config_of(transcript: &Path) -> Option<PathBuf> {
    let projects = transcript.parent()?.parent()?;
    (projects.file_name()? == "projects")
        .then(|| projects.parent().map(Path::to_path_buf))
        .flatten()
}

/// The name of the project folder that holds the sessions started in `cwd`.
fn project_dir(cwd: &Path) -> String {
    cwd.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Where Claude Code writes the transcript of `session` under `config`, for a session started
/// in `cwd`.
pub(crate) fn transcript_path(config: &Path, session: &str, cwd: &Path) -> PathBuf {
    config
        .join("projects")
        .join(project_dir(cwd))
        .join(format!("{session}.jsonl"))
}

/// The transcript of `session` under `config`: in the project folder of `cwd`, the folder the
/// session started in, else in whichever project folder holds it.
pub(super) fn transcript(config: &Path, session: &str, cwd: &Path) -> Option<PathBuf> {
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

/// The model of the last answer in `session`'s transcript, found through `var` from the
/// current folder.
pub(super) fn model(var: impl Fn(&str) -> Option<String>, session: &str) -> Option<String> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let path = transcript(&config_dir(var)?, session, &cwd)?;
    super::last_model(&path, r#""type":"assistant""#, "/message/model")
}

#[cfg(test)]
mod tests {
    use super::*;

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
