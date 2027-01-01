//! Pi, `pi`: the variables it sets in the commands its sessions run, its agent folder, where in
//! it it keeps a session's file, `sessions/--<folder>--/<stamp>_<session>.jsonl`, and how to read
//! one ([`read`]). ai can neither start nor resume a Pi session yet, and answers none of its
//! events.

mod read;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use anyhow::Result;

use crate::{
    harness::{Adapter, Env, Framed, Launcher, Naming, Onward, hook::Hook, last_model, wire::Wire},
    thread::model::{Entry, Item, Reading, Transcript},
};

/// Pi, `pi`.
pub(super) struct Pi;

/// The variable Pi sets in every process it starts.
const MARKER: &str = "PI_CODING_AGENT";

/// The variable Pi sets to the id of the session in the commands its model's shell tool runs,
/// and in no other process: not in a `!` command the user runs, nor in one an extension runs.
const SESSION: &str = "PI_SESSION_ID";

/// The variable Pi sets beside [`SESSION`] to the absolute path of the session's file, even
/// before it writes the file; unset for a session it keeps no file of.
const FILE: &str = "PI_SESSION_FILE";

impl Adapter for Pi {
    /// Pi sets [`MARKER`] in every process it starts; set to nothing it says nothing.
    fn present(&self, var: Env) -> bool {
        var(MARKER).is_some_and(|v| !v.is_empty())
    }

    /// `PI_SESSION_ID`, unless it is set to nothing.
    fn session(&self, var: Env) -> Option<String> {
        var(SESSION).filter(|v| !v.is_empty())
    }

    fn session_var(&self) -> &'static str {
        SESSION
    }

    /// The file of `session`: the one `PI_SESSION_FILE` names when `PI_SESSION_ID` names
    /// `session`, as in a command Pi's model runs; else the one in the sessions folder `var`
    /// names ([`sessions`]), as [`find`] finds it.
    fn transcript(&self, var: Env, session: &str, cwd: &Path) -> Option<PathBuf> {
        let named = var(FILE).filter(|f| !f.is_empty());
        match named {
            Some(file) if self.session(var).as_deref() == Some(session) => Some(cwd.join(file)),
            _ => find(var, session, cwd),
        }
    }

    /// Where [`find`] looked for the file of `session`. Nothing attaches a Pi session at its
    /// start, before Pi writes its file, so a file not found is a wrong id, a session not yet
    /// written, or a sessions folder ai does not read. An id Pi does not make names no file to
    /// give either.
    fn unfound(&self, var: Env, session: &str, cwd: &Path) -> Option<String> {
        if !is_id(session) {
            return Some(format!(
                "Found no file of pi session {session}: Pi's session ids are letters, digits, \
                 '.', '_' and '-', and begin and end with a letter or digit."
            ));
        }
        let looked = match sessions(var, cwd) {
            None => "no sessions folder: neither PI_CODING_AGENT_SESSION_DIR, \
                     PI_CODING_AGENT_DIR nor HOME is set"
                .to_string(),
            Some((dir, false)) => format!(
                "{}, the folder PI_CODING_AGENT_SESSION_DIR names",
                dir.display()
            ),
            Some((dir, true)) => format!(
                "{}, in the folder of sessions that ran in {}, then in every other",
                dir.display(),
                cwd.display()
            ),
        };
        Some(format!(
            "Found no file of pi session {session}. ai looked in {looked}. ai does not read \
             Pi's --session-dir or its sessionDir setting. Name its file with --transcript <path>."
        ))
    }

    /// The model of the last assistant message in the session's file at `path`.
    fn model(&self, path: &Path) -> Option<String> {
        last_model(path, r#""role":"assistant""#, "/message/model")
    }

    /// The agent folder that keeps the session file `transcript`, which Pi writes at
    /// `<agent>/sessions/--<folder>--/<name>`; `None` for a path of another shape, as in a
    /// sessions folder of the user's choosing, or a file not named as a session's file is.
    fn config_of(&self, transcript: &Path) -> Option<PathBuf> {
        config_of(transcript)
    }

    /// The session's file at `path`, its one file. Pi keeps nothing beside it.
    fn read(&self, session: &str, path: &Path) -> Result<Transcript> {
        read::read(session, path)
    }

    fn items(&self, session: &str, path: &Path) -> Result<Vec<Item>> {
        read::items(session, path)
    }

    fn entries(&self, path: &Path, from: u64) -> Result<Reading> {
        read::entries(path, from)
    }

    fn entries_of(&self, first: &[u8], bytes: &[u8], from: u64) -> Vec<Entry> {
        read::parse(first, bytes, from)
    }

    fn check(&self, session: &str, path: &Path, first: &[u8]) -> Result<()> {
        read::checked(session, path, first)
    }

    /// No file: Pi only appends to a session's file. The one it rewrites is a file older than
    /// version 3, once, when it opens it, and a thread takes no such file.
    fn rewrites(&self, _path: &Path) -> bool {
        false
    }

    /// None: no entry of a session's file says so.
    fn went_on_in(&self, _path: &Path) -> Vec<Onward> {
        Vec::new()
    }

    /// None: ai starts no Pi session, so it gives none a name to keep.
    fn naming(&self) -> Option<&dyn Naming> {
        None
    }

    /// None: Pi keeps no list of the sessions that run and no lock while one does, so ai cannot
    /// tell that a Pi session runs.
    fn running(&self, _var: Env, _configs: &[PathBuf]) -> Result<BTreeMap<String, Option<String>>> {
        Ok(BTreeMap::new())
    }

    /// The folder the session's file records it began in. A Pi session's folder never changes.
    fn ran_in(&self, path: &Path) -> Result<Option<PathBuf>> {
        read::ran_in(path)
    }

    /// The `cwd` of the header, the first line.
    fn began_in(&self, lines: &[u8]) -> Option<PathBuf> {
        let header = lines.split(|&b| b == b'\n').next()?;
        let header: serde_json::Value = serde_json::from_slice(header).ok()?;
        let cwd = header["cwd"].as_str().filter(|d| !d.is_empty())?;
        (header["type"] == "session").then(|| cwd.into())
    }

    /// None: ai knows no way to start or resume a Pi session yet.
    fn launcher(&self) -> Option<&dyn Launcher> {
        None
    }

    /// None: ai does not converse with a Pi session yet.
    fn wire(&self) -> Option<Box<dyn Wire>> {
        None
    }

    /// None: ai answers no event of Pi's yet.
    fn hook(&self) -> Option<&dyn Hook> {
        None
    }

    /// Whole: ai knows of nothing that Pi puts around one.
    fn open(&self, message: &str) -> Framed {
        Framed::bare(message)
    }
}

/// `path` as Pi reads a folder a variable names: `~` and `~/…` in the home folder `var` names,
/// and a relative path in `cwd`.
fn expand(var: &impl Fn(&str) -> Option<String>, path: &str, cwd: &Path) -> Option<PathBuf> {
    let home = || var("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    let path = match path.strip_prefix('~') {
        Some("") => home()?,
        Some(rest) if rest.starts_with('/') => home()?.join(&rest[1..]),
        _ => PathBuf::from(path),
    };
    Some(cwd.join(path))
}

/// Where Pi keeps its sessions, read through `var`: the folder `PI_CODING_AGENT_SESSION_DIR`
/// names, which holds every session's file itself, and `false`; else the `sessions` folder of the
/// agent folder, `PI_CODING_AGENT_DIR` or `~/.pi/agent`, which holds a folder for each folder
/// sessions ran in, and `true`. Pi's `--session-dir` and `--agent-dir`, and its `sessionDir`
/// setting, are not read.
fn sessions(var: impl Fn(&str) -> Option<String>, cwd: &Path) -> Option<(PathBuf, bool)> {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    if let Some(dir) = var("PI_CODING_AGENT_SESSION_DIR") {
        return Some((expand(&var, &dir, cwd)?, false));
    }
    let agent = match var("PI_CODING_AGENT_DIR") {
        Some(dir) => expand(&var, &dir, cwd)?,
        None => PathBuf::from(var("HOME")?).join(".pi/agent"),
    };
    Some((agent.join("sessions"), true))
}

/// The name of the folder Pi keeps the sessions that ran in `cwd` in: `--<cwd>--`, the leading
/// `/` taken off and every `/`, `\` and `:` made a `-`.
fn folder(cwd: &Path) -> String {
    let cwd = cwd.to_string_lossy();
    let cwd = cwd.strip_prefix(['/', '\\']).unwrap_or(&cwd);
    format!("--{}--", cwd.replace(['/', '\\', ':'], "-"))
}

/// Whether `id` is a session id as Pi takes one: letters, digits, `.`, `_` and `-`, starting and
/// ending with a letter or a digit.
fn is_id(id: &str) -> bool {
    let inner = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-');
    let ends = |b: Option<&u8>| b.is_some_and(u8::is_ascii_alphanumeric);
    ends(id.as_bytes().first()) && ends(id.as_bytes().last()) && id.bytes().all(inner)
}

/// The session whose file is named `name`: `<stamp>_<session>.jsonl`, the stamp the time the
/// session was made as `YYYY-MM-DDTHH-MM-SS-mmmZ`; `None` unless `name` is exactly that.
fn session_of(name: &str) -> Option<&str> {
    let rest = name.strip_suffix(".jsonl")?;
    let (stamp, session) = rest.split_at_checked(24)?;
    let stamped = stamp.bytes().enumerate().all(|(i, b)| match i {
        4 | 7 | 13 | 16 | 19 => b == b'-',
        10 => b == b'T',
        23 => b == b'Z',
        _ => b.is_ascii_digit(),
    });
    let session = session.strip_prefix('_')?;
    (stamped && is_id(session)).then_some(session)
}

/// The files in `dir` of `session`, by their whole session id; none while `dir` is no folder.
fn files_of(dir: &Path, session: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().and_then(|n| n.to_str());
            name.and_then(session_of) == Some(session) && p.is_file()
        })
        .collect()
}

/// The file of `session` where `var` says Pi keeps its sessions ([`sessions`]): in a folder that
/// holds every session's file, there; else in the folder of the sessions that ran in `cwd` first,
/// then in that of any other folder, as a session ai is asked of can have run elsewhere. Of
/// several in one place, the one made last, by its name. `None` unless `session` is an id as Pi
/// takes one.
fn find(var: impl Fn(&str) -> Option<String>, session: &str, cwd: &Path) -> Option<PathBuf> {
    if !is_id(session) {
        return None;
    }
    let (dir, grouped) = sessions(var, cwd)?;
    let last = |files: Vec<PathBuf>| {
        files
            .into_iter()
            .max_by(|a, b| a.file_name().cmp(&b.file_name()))
    };
    if !grouped {
        return last(files_of(&dir, session));
    }
    last(files_of(&dir.join(folder(cwd)), session)).or_else(|| {
        let folders = fs::read_dir(&dir).ok()?;
        let all = folders
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .flat_map(|p| files_of(&p, session))
            .collect();
        last(all)
    })
}

/// The agent folder that keeps the session file at `transcript`, as [`Pi::config_of`] gives it.
fn config_of(transcript: &Path) -> Option<PathBuf> {
    session_of(transcript.file_name()?.to_str()?)?;
    let project = transcript.parent()?;
    let name = project.file_name()?.to_str()?;
    if name.len() < 4 || !name.starts_with("--") || !name.ends_with("--") {
        return None;
    }
    let sessions = project.parent()?;
    (sessions.file_name()? == "sessions")
        .then(|| sessions.parent().map(Path::to_path_buf))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "019d1e7c-5a00-7000-8000-00000000a1f0";
    const OTHER: &str = "019d1e7c-5a00-7000-8000-00000000b2e1";

    /// The name Pi gives the file of `session` made at `time`, `HH-MM-SS` on 14 December 2026.
    fn name(time: &str, session: &str) -> String {
        format!("2026-12-14T{time}-000Z_{session}.jsonl")
    }

    /// An agent folder in a temporary folder, with an empty file at each of `files` under its
    /// `sessions` folder, and how to find a session's file in it from `/work/app`.
    fn agent_with(
        files: &[String],
    ) -> (tempfile::TempDir, impl Fn(&str) -> Option<PathBuf> + use<>) {
        let agent = tempfile::TempDir::new().unwrap();
        for f in files {
            let path = agent.path().join("sessions").join(f);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let dir = agent.path().to_str().unwrap().to_string();
        let var = move |k: &str| (k == "PI_CODING_AGENT_DIR").then(|| dir.clone());
        let found = move |session: &str| find(&var, session, Path::new("/work/app"));
        (agent, found)
    }

    #[test]
    fn the_folder_of_a_sessions_file_is_named_from_where_it_ran() {
        assert_eq!(folder(Path::new("/work/app")), "--work-app--");
        assert_eq!(folder(Path::new("/")), "----");
        assert_eq!(folder(Path::new("/c:/a b/c")), "--c--a b-c--");
    }

    #[test]
    fn a_sessions_file_is_found_by_its_whole_id_in_the_folder_it_ran_in_first() {
        let here = format!("--work-app--/{}", name("10-00-00", SESSION));
        let elsewhere = format!("--work-other--/{}", name("11-00-00", SESSION));
        let other = format!("--work-other--/{}", name("09-00-00", OTHER));
        let (agent, find) = agent_with(&[here.clone(), elsewhere.clone(), other.clone()]);
        let at = |f: &str| Some(agent.path().join("sessions").join(f));
        assert_eq!(find(SESSION), at(&here), "the folder it ran in first");
        assert_eq!(find(OTHER), at(&other), "else any folder");
        assert_eq!(find("00000000a1f0"), None, "the end of an id");
        assert_eq!(find(&SESSION[1..]), None);
        assert_eq!(find(""), None);
        assert_eq!(find("-x"), None, "no id Pi takes");

        let (agent, find) = agent_with(std::slice::from_ref(&elsewhere));
        let at = |f: &str| Some(agent.path().join("sessions").join(f));
        assert_eq!(find(SESSION), at(&elsewhere));

        let later = format!("--work-app--/{}", name("12-00-00", SESSION));
        let (agent, find) = agent_with(&[here.clone(), later.clone()]);
        let at = |f: &str| Some(agent.path().join("sessions").join(f));
        assert_eq!(find(SESSION), at(&later), "of two, the one made last");
    }

    #[test]
    fn a_file_not_named_as_a_sessions_file_is_not_found() {
        let (_agent, find) = agent_with(&[
            format!("--work-app--/{}.bak", name("10-00-00", SESSION)),
            format!("--work-app--/2026-12-14T10-00-00Z_{SESSION}.jsonl"),
            format!("--work-app--/2026-12-14T10:00:00.000Z_{SESSION}.jsonl"),
            format!("--work-app--/{SESSION}.jsonl"),
            format!("--work-app--/x/{}", name("10-00-00", SESSION)),
            name("10-00-00", SESSION),
        ]);
        assert_eq!(find(SESSION), None);
    }

    #[test]
    fn a_sessions_folder_a_variable_names_holds_the_files_themselves() {
        let root = tempfile::TempDir::new().unwrap();
        let dir = root.path().join("mine");
        fs::create_dir_all(dir.join("--work-app--")).unwrap();
        let file = dir.join(name("10-00-00", SESSION));
        fs::write(&file, "").unwrap();
        fs::write(dir.join("--work-app--").join(name("11-00-00", OTHER)), "").unwrap();
        let home = root.path().to_str().unwrap().to_string();
        let var = |k: &str| match k {
            "HOME" => Some(home.clone()),
            "PI_CODING_AGENT_SESSION_DIR" => Some("~/mine".into()),
            "PI_CODING_AGENT_DIR" => Some("/nowhere".into()),
            _ => None,
        };
        let cwd = Path::new("/work/app");
        assert_eq!(find(var, SESSION, cwd), Some(file.clone()));
        assert_eq!(find(var, OTHER, cwd), None, "no folder of folders there");
        let relative = |k: &str| (k == "PI_CODING_AGENT_SESSION_DIR").then(|| "mine".into());
        assert_eq!(find(relative, SESSION, root.path()), Some(file));
    }

    #[test]
    fn the_file_pi_names_is_the_sessions_own_when_it_names_the_session_too() {
        let named = format!("--work-app--/{}", name("10-00-00", SESSION));
        let (agent, _) = agent_with(std::slice::from_ref(&named));
        let dir = agent.path().to_str().unwrap().to_string();
        let shell = |id: &'static str| {
            let dir = dir.clone();
            move |k: &str| match k {
                "PI_CODING_AGENT_DIR" => Some(dir.clone()),
                "PI_SESSION_ID" => Some(id.to_string()),
                "PI_SESSION_FILE" => Some("/elsewhere/session.jsonl".to_string()),
                _ => None,
            }
        };
        let cwd = Path::new("/work/app");
        assert_eq!(
            Pi.transcript(&shell(SESSION), SESSION, cwd),
            Some(PathBuf::from("/elsewhere/session.jsonl")),
            "even where no folder of Pi's holds it, or before Pi writes it"
        );
        assert_eq!(
            Pi.transcript(&shell(OTHER), SESSION, cwd),
            Some(agent.path().join("sessions").join(&named)),
            "the file of another session is not this one's"
        );
    }

    #[test]
    fn the_agent_folder_is_pi_agent_in_the_home_unless_a_variable_names_one() {
        let var = |k: &str| (k == "HOME").then(|| "/h".to_string());
        let cwd = Path::new("/work/app");
        assert_eq!(
            sessions(var, cwd),
            Some((PathBuf::from("/h/.pi/agent/sessions"), true))
        );
        let named = |k: &str| match k {
            "HOME" => Some("/h".into()),
            "PI_CODING_AGENT_DIR" => Some("~/agent".into()),
            "PI_CODING_AGENT_SESSION_DIR" => Some(String::new()),
            _ => None,
        };
        assert_eq!(
            sessions(named, cwd),
            Some((PathBuf::from("/h/agent/sessions"), true)),
            "a variable set to nothing names nothing"
        );
        assert_eq!(sessions(|_| None, cwd), None);
    }

    #[test]
    fn the_agent_folder_is_told_from_where_a_sessions_file_sits() {
        let file = name("10-00-00", SESSION);
        let of = |p: String| Pi.config_of(Path::new(&p));
        let agent = Some(PathBuf::from("/h/.pi/agent"));
        assert_eq!(
            of(format!("/h/.pi/agent/sessions/--work-app--/{file}")),
            agent
        );
        assert_eq!(of(format!("/h/.pi/agent/sessions/----/{file}")), agent);
        assert_eq!(
            of(format!("/h/mine/{file}")),
            None,
            "a folder of the user's"
        );
        assert_eq!(of(format!("/h/.pi/agent/other/--work-app--/{file}")), None);
        assert_eq!(of(format!("/h/.pi/agent/sessions/work-app/{file}")), None);
        assert_eq!(
            of("/h/.pi/agent/sessions/--work-app--/p-1.jsonl".into()),
            None
        );
    }

    #[test]
    fn pi_tells_its_session_only_to_its_models_shell_commands() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        let shell = env(&[("PI_CODING_AGENT", "true"), ("PI_SESSION_ID", "p-1")]);
        assert!(Pi.present(&shell));
        assert_eq!(Pi.session(&shell).as_deref(), Some("p-1"));
        let user = env(&[("PI_CODING_AGENT", "true"), ("AI_AGENT", "pi")]);
        assert!(Pi.present(&user), "a `!` command the user runs");
        assert_eq!(Pi.session(&user), None);
        let unset = env(&[("PI_CODING_AGENT", ""), ("PI_SESSION_ID", "")]);
        assert!(!Pi.present(&unset));
        assert_eq!(Pi.session(&unset), None);
        assert_eq!(Pi.session_var(), "PI_SESSION_ID");
    }

    #[test]
    fn the_model_is_that_of_the_last_assistant_message() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("s.jsonl");
        let answer = |model: &str| {
            format!(
                r#"{{"type":"message","id":"a","parentId":null,"timestamp":"2026-12-14T10:00:00.000Z","message":{{"role":"assistant","content":[],"model":"{model}"}}}}"#
            )
        };
        let change = r#"{"type":"model_change","id":"m","parentId":"a","timestamp":"2026-12-14T10:00:01.000Z","provider":"p","modelId":"third"}"#;
        fs::write(
            &path,
            [answer("first"), answer("second"), change.into()].join("\n") + "\n",
        )
        .unwrap();
        assert_eq!(Pi.model(&path).as_deref(), Some("second"));
    }

    /// An id Pi does not make names no file, so the refusal does not ask for one.
    #[test]
    fn an_id_pi_does_not_make_is_refused_without_asking_for_its_file() {
        assert_eq!(
            Pi.unfound(&|_| None, "p-1-", Path::new("/work/app"))
                .as_deref(),
            Some(
                "Found no file of pi session p-1-: Pi's session ids are letters, digits, '.', \
                 '_' and '-', and begin and end with a letter or digit."
            )
        );
    }
}
