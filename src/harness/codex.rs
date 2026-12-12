//! Codex: the variables it sets in the commands its sessions run, its home folder, where in it
//! it keeps a session's transcript, one rollout file per session under `sessions/YYYY/MM/DD/`,
//! and how to read one ([`read`]). ai can neither start nor resume a Codex session, nor tell
//! which of them run.

mod read;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Result, bail};

use crate::{
    harness::{Env, Harness, Launch, Start, last_model},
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

    /// The rollout file of `session` under the home folder `var` names ([`home`]), as [`rollout`]
    /// finds it. Codex files a session by the day it began, not by the folder it runs in, so
    /// `cwd` tells nothing.
    fn transcript(&self, var: Env, session: &str, _cwd: &Path) -> Option<PathBuf> {
        rollout(var, session)
    }

    /// The model of the last turn in `session`'s rollout file, found through `var`.
    fn model(&self, var: Env, session: &str) -> Option<String> {
        let path = rollout(var, session)?;
        last_model(&path, r#""type":"turn_context""#, "/payload/model")
    }

    /// The home folder that keeps the rollout file `transcript`, which Codex writes at
    /// `<home>/sessions/YYYY/MM/DD/<name>` and archives to `<home>/archived_sessions/<name>`;
    /// `None` for a path of another shape, or a file not named as a rollout file is.
    fn config_of(&self, transcript: &Path) -> Option<PathBuf> {
        config_of(transcript)
    }

    /// The session's rollout file at `path`, its one file: a Codex session has no file beside
    /// it, and its subagents are sessions of their own. The file is read only if Codex 0.177.0
    /// or later started it as the session's own: a subagent's file, a fork's, and the file a
    /// session goes on in once it is taken back to an earlier message are refused.
    fn read(&self, session: &str, path: &Path) -> Result<Transcript> {
        read::read(session, path)
    }

    fn items(&self, session: &str, path: &Path) -> Result<Vec<Item>> {
        read::items(session, path)
    }

    /// No file: Codex only appends to a rollout file. A compaction appends a record and takes
    /// none away, and a session taken back to an earlier message goes on in a new file and
    /// leaves this one as it was; Codex itself points into a rollout file by byte offset. The
    /// one file it replaces, when asked to migrate, is of the legacy history mode, which ai
    /// does not read.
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

    /// The folder of the last turn the rollout file records, else the one the session began
    /// in.
    fn ran_in(&self, path: &Path) -> Result<Option<PathBuf>> {
        read::ran_in(path)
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

/// Whether `s` is a UUID as Codex writes a session's id: lowercase hexadecimal digits in groups
/// of 8, 4, 4, 4 and 12, a hyphen between them.
fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

/// What a rollout file's name says: `rollout-<stamp>-<session>.jsonl`, or
/// `rollout-<stamp>-<session>_<rollout>.jsonl` for the file a session goes on in once it is
/// taken back to an earlier message.
struct Name<'a> {
    /// When the file was made, `YYYY-MM-DDTHH-MM-SS` in local time.
    stamp: &'a str,
    /// The session's id.
    session: &'a str,
}

impl<'a> Name<'a> {
    /// `name` read as a rollout file's name; `None` unless it is exactly one: the stamp of 19
    /// characters, the session's id a UUID, and the rollout's id, when there is one, a UUID.
    fn parse(name: &'a str) -> Option<Name<'a>> {
        let rest = name.strip_prefix("rollout-")?.strip_suffix(".jsonl")?;
        let (stamp, rest) = rest.split_at_checked(19)?;
        let stamped = stamp.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 | 13 | 16 => b == b'-',
            10 => b == b'T',
            _ => b.is_ascii_digit(),
        });
        let (session, rollout) = rest.strip_prefix('-')?.split_at_checked(36)?;
        let whole = rollout.is_empty() || rollout.strip_prefix('_').is_some_and(is_uuid);
        (stamped && is_uuid(session) && whole).then_some(Name { stamp, session })
    }
}

/// The rollout file of `session` under the home folder `var` names, in `sessions/YYYY/MM/DD/`
/// or in `archived_sessions/`: the file whose name ([`Name`]) holds `session` as its whole
/// session id, so an id that is part of another's, or another file's rollout id, finds nothing.
/// Of several, the one made last, by its stamp and then its name: a session taken back to an
/// earlier message goes on in a new file. `None` unless `session` is a UUID as Codex writes one.
fn rollout(var: impl Fn(&str) -> Option<String>, session: &str) -> Option<PathBuf> {
    if !is_uuid(session) {
        return None;
    }
    let home = home(var)?;
    let mut files = below(&home.join("sessions"), 3);
    files.extend(below(&home.join("archived_sessions"), 0));
    files
        .into_iter()
        .filter(|p| p.is_file())
        .filter_map(|p| {
            let file = p.file_name()?.to_str()?.to_string();
            let name = Name::parse(&file)?;
            (name.session == session).then(|| (name.stamp.to_string(), file.clone(), p))
        })
        .max()
        .map(|(_, _, p)| p)
}

/// The paths `depth` folders below `dir`; none while `dir` is no folder.
fn below(dir: &Path, depth: usize) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let paths = rd.flatten().map(|e| e.path());
    if depth == 0 {
        return paths.collect();
    }
    paths
        .filter(|p| p.is_dir())
        .flat_map(|p| below(&p, depth - 1))
        .collect()
}

/// The home folder that keeps the rollout file at `transcript`, as [`Codex::config_of`] gives
/// it.
fn config_of(transcript: &Path) -> Option<PathBuf> {
    Name::parse(transcript.file_name()?.to_str()?)?;
    let dir = transcript.parent()?;
    if dir.file_name()? == "archived_sessions" {
        return dir.parent().map(Path::to_path_buf);
    }
    let mut sessions = dir;
    for width in [2, 2, 4] {
        let part = sessions.file_name()?.to_str()?;
        if part.len() != width || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        sessions = sessions.parent()?;
    }
    (sessions.file_name()? == "sessions")
        .then(|| sessions.parent().map(Path::to_path_buf))
        .flatten()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    const SESSION: &str = "0a1b2c3d-1111-4222-8333-a8b04c6a3013";
    const OTHER: &str = "0a1b2c3d-5555-4666-8777-0123456789ab";
    const ROLLOUT: &str = "9f8e7d6c-9999-4aaa-8bbb-cccccccccccc";

    /// A Codex home in a temporary folder, with an empty file at each of `files`, and how to
    /// find a session's rollout file in it.
    fn home_with(files: &[&str]) -> (tempfile::TempDir, impl Fn(&str) -> Option<PathBuf> + use<>) {
        let home = tempfile::TempDir::new().unwrap();
        for f in files {
            let path = home.path().join(f);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let dir = home.path().to_str().unwrap().to_string();
        let find =
            move |session: &str| rollout(|k| (k == "CODEX_HOME").then(|| dir.clone()), session);
        (home, find)
    }

    #[test]
    fn a_rollout_file_is_found_by_its_whole_session_id() {
        let own = format!("sessions/2026/12/12/rollout-2026-12-12T10-00-00-{SESSION}.jsonl");
        let other =
            format!("sessions/2026/12/11/rollout-2026-12-11T09-00-00-{OTHER}_{ROLLOUT}.jsonl");
        let (home, find) = home_with(&[&own, &other]);
        assert_eq!(find(SESSION), Some(home.path().join(&own)));
        assert_eq!(find(OTHER), Some(home.path().join(&other)));
        assert_eq!(find("a8b04c6a3013"), None, "the last group of an id");
        assert_eq!(find(&SESSION[1..]), None, "35 characters");
        assert_eq!(find(ROLLOUT), None, "another file's rollout id");
        assert_eq!(find(&SESSION.to_uppercase()), None);
        assert_eq!(find(""), None);
        assert_eq!(find("0a1b2c3d-9999-4222-8333-a8b04c6a3013"), None);
    }

    #[test]
    fn a_file_not_named_as_a_rollout_file_is_not_found() {
        let day = "sessions/2026/12/12";
        let (_home, find) = home_with(&[
            &format!("{day}/rollout-2026-12-12T10-00-00-{SESSION}.jsonl.zst"),
            &format!("{day}/rollout-2026-12-12T10-00-{SESSION}.jsonl"),
            &format!(
                "{day}/rollout-2026-12-12T10-00-00-{SESSION}_{}.jsonl",
                &ROLLOUT[1..]
            ),
            &format!("{day}/rollout-2026-12-12T10-00-00-{SESSION}-{ROLLOUT}.jsonl"),
            &format!("{day}/extra-rollout-2026-12-12T10-00-00-{SESSION}.jsonl"),
            &format!("sessions/2026/12/rollout-2026-12-12T10-00-00-{SESSION}.jsonl"),
        ]);
        assert_eq!(find(SESSION), None);
    }

    #[test]
    fn the_file_a_session_goes_on_in_is_found_before_the_one_it_began_in() {
        let began = format!("sessions/2026/12/11/rollout-2026-12-11T23-59-59-{SESSION}.jsonl");
        let on =
            format!("sessions/2026/12/12/rollout-2026-12-12T00-00-01-{SESSION}_{ROLLOUT}.jsonl");
        let (home, find) = home_with(&[&began, &on]);
        assert_eq!(find(SESSION), Some(home.path().join(&on)));
    }

    #[test]
    fn an_archived_rollout_file_is_found() {
        let archived = format!("archived_sessions/rollout-2026-12-12T10-00-00-{SESSION}.jsonl");
        let (home, find) = home_with(&[&archived]);
        assert_eq!(find(SESSION), Some(home.path().join(&archived)));
    }

    #[test]
    fn codex_rewrites_no_file_of_a_session() {
        let name = format!("rollout-2026-12-12T10-00-00-{SESSION}.jsonl");
        for path in [
            format!("/h/.codex/sessions/2026/12/12/{name}"),
            format!("/h/.codex/archived_sessions/{name}"),
            "/out/p-1.jsonl".into(),
        ] {
            assert!(!Codex.rewrites(Path::new(&path)), "{path}");
        }
    }

    #[test]
    fn the_home_folder_is_told_from_where_a_rollout_file_sits() {
        let name = format!("rollout-2026-12-12T10-00-00-{SESSION}.jsonl");
        let of = |p: String| Codex.config_of(Path::new(&p));
        let home = Some(PathBuf::from("/h/.codex"));
        assert_eq!(of(format!("/h/.codex/sessions/2026/12/12/{name}")), home);
        assert_eq!(of(format!("/h/.codex/archived_sessions/{name}")), home);
        assert_eq!(of(format!("/out/{name}")), None, "a stray path");
        assert_eq!(of(format!("/h/.codex/sessions/2026/12/{name}")), None);
        assert_eq!(of(format!("/h/.codex/sessions/2026/dec/12/{name}")), None);
        assert_eq!(of("/h/.codex/sessions/2026/12/12/p-1.jsonl".into()), None);
    }
}
