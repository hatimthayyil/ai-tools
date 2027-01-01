//! Claude Code: the variables it sets in the sessions it runs, its configuration folder, where
//! in it it keeps a session's transcript and how to read one ([`read`]), the sessions it runs
//! on this machine, the names it keeps, how it starts and resumes a session, and how ai converses
//! with one ([`wire`]).

mod frame;
mod hook;
mod read;
mod wire;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result, anyhow, bail};
use serde_json::Value;

use crate::{
    command,
    harness::{
        Adapter, Env, Framed, Launch, Launcher, Naming, Onward, Start, Started, hook::Hook,
        last_model, wire::Wire,
    },
    thread::model::{Entry, Item, Reading, Transcript},
};

/// Claude Code, `claude`.
pub(super) struct Claude;

/// The variable that names Claude Code's configuration folder.
const CONFIG_DIR: &str = "CLAUDE_CONFIG_DIR";

/// The variable Claude Code sets to the id of the session it runs a command in.
const SESSION: &str = "CLAUDE_CODE_SESSION_ID";

/// The variable Claude Code sets in every command it runs.
const MARKER: &str = "CLAUDECODE";

/// How long `claude agents --json` may take to list the sessions before the command that asked
/// fails.
const AGENTS_LIMIT: Duration = Duration::from_secs(60);

/// The variable that names the folder Claude Code keeps its temporary files in. It reads it from
/// the environment it starts in or from the user's own settings, never from a project's.
const TMPDIR: &str = "CLAUDE_CODE_TMPDIR";

/// The most characters Claude Code keeps of a session's name, from `--name` or `/rename`.
const NAME_MAX: usize = 200;

impl Adapter for Claude {
    /// Claude Code sets `CLAUDECODE` in every command it runs; set to nothing, it says nothing.
    fn present(&self, var: Env) -> bool {
        var(MARKER).is_some_and(|v| !v.is_empty())
    }

    /// `CLAUDE_CODE_SESSION_ID`, unless it is set to nothing.
    fn session(&self, var: Env) -> Option<String> {
        var(SESSION).filter(|v| !v.is_empty())
    }

    fn session_var(&self) -> &'static str {
        SESSION
    }

    /// The transcript of `session` under the configuration folder `var` names ([`config_dir`]):
    /// in the project folder of `cwd`, else in whichever project folder holds it.
    fn transcript(&self, var: Env, session: &str, cwd: &Path) -> Option<PathBuf> {
        transcript(&config_dir(var)?, session, cwd)
    }

    /// None: the plugin attaches a session at its start, before Claude Code writes its
    /// transcript.
    fn unfound(&self, _var: Env, _session: &str, _cwd: &Path) -> Option<String> {
        None
    }

    /// The model of the last answer in the transcript at `path`.
    fn model(&self, path: &Path) -> Option<String> {
        last_model(path, r#""type":"assistant""#, "/message/model")
    }

    /// The configuration folder that keeps the session transcript `transcript`, which Claude
    /// Code writes at `<folder>/projects/<project>/<session>.jsonl`; `None` for a path of another
    /// shape.
    fn config_of(&self, transcript: &Path) -> Option<PathBuf> {
        let projects = transcript.parent()?.parent()?;
        (projects.file_name()? == "projects")
            .then(|| projects.parent().map(Path::to_path_buf))
            .flatten()
    }

    /// The transcript at `path` with the files of its companion folder, the transcript's path
    /// without its extension, and the subagents whose transcripts are there or linked there.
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

    /// Not checked: no reader of its files asks whose they are.
    fn check(&self, _session: &str, _path: &Path, _first: &[u8]) -> Result<()> {
        Ok(())
    }

    /// A subagent's `<session>/subagents/agent-<agent>.meta.json`, which Claude Code rewrites as
    /// the subagent's state changes; it only appends to every other file.
    fn rewrites(&self, path: &Path) -> bool {
        read::rewrites(path)
    }

    /// To move a session to the background, Claude Code begins another from a copy of it, and first
    /// writes the new one's id at the end of the old one's transcript, a `continued-in` line. The
    /// old one can be resumed and moved again, which adds another. A copy made with `/branch`,
    /// `/fork` or `--fork-session` leaves no such line.
    fn went_on_in(&self, path: &Path) -> Vec<Onward> {
        read::went_on_in(path)
    }

    /// Claude Code's own ([`Naming`]): ai names its sessions.
    fn naming(&self) -> Option<&dyn Naming> {
        Some(self)
    }

    /// The sessions Claude Code runs on this machine, by session id, each with its name if it
    /// has one: those `claude agents --json` lists, every live session and each background
    /// session still working or blocked. Claude Code lists the sessions of one configuration
    /// directory, so it is asked under ai's own environment, whose directory `var` tells, and
    /// under each of `configs` that exists, the directories other sessions were started under.
    fn running(&self, var: Env, configs: &[PathBuf]) -> Result<BTreeMap<String, Option<String>>> {
        let usual = config_dir(|k| var(k).filter(|_| k != CONFIG_DIR));
        let mut asked: BTreeSet<Option<PathBuf>> =
            [var(CONFIG_DIR).filter(|v| !v.is_empty()).map(PathBuf::from)].into();
        asked.extend(
            configs
                .iter()
                .filter(|c| c.is_dir())
                .map(|c| (Some(c) != usual.as_ref()).then(|| c.clone())),
        );
        let mut all = BTreeMap::new();
        for config in asked {
            all.extend(running_under(config.as_deref())?);
        }
        Ok(all)
    }

    /// The `cwd` of the transcript's first entry that records one. A transcript that cannot be
    /// read records none.
    fn ran_in(&self, path: &Path) -> Result<Option<PathBuf>> {
        Ok(ran_in(path))
    }

    /// The `cwd` of the first entry that records one.
    fn began_in(&self, lines: &[u8]) -> Option<PathBuf> {
        lines.split(|&b| b == b'\n').find_map(|line| {
            let entry: Value = serde_json::from_slice(line).ok()?;
            let cwd = entry["cwd"].as_str().filter(|d| !d.is_empty())?;
            Some(cwd.into())
        })
    }

    fn launcher(&self) -> Option<&dyn Launcher> {
        Some(self)
    }

    /// Print mode with streams both ways, [`wire`].
    fn wire(&self) -> Option<Box<dyn Wire>> {
        Some(Box::new(wire::Stream::default()))
    }

    /// The ai plugin's hooks, [`hook`].
    fn hook(&self) -> Option<&dyn Hook> {
        Some(self)
    }

    /// A subagent's report stands under a notice of Claude Code's, [`frame`].
    fn open(&self, message: &str) -> Framed {
        frame::open(message)
    }
}

impl Launcher for Claude {
    /// A new session as `launch` says: its id, made here, the transcript Claude Code will write
    /// it to, under the configuration folder `var` names ([`config_dir`]), and
    /// `claude --session-id <id>`.
    fn start(&self, var: Env, launch: &Launch) -> Result<Start> {
        let session = uuid::Uuid::new_v4().to_string();
        let config = config_dir(var).context("No home directory: set CLAUDE_CONFIG_DIR.")?;
        let transcript = transcript_path(&config, &session, launch.dir);
        Ok(Start {
            command: command(["--session-id", &session], launch),
            session: Started {
                session,
                transcript: Some(transcript),
            },
        })
    }

    /// `claude --resume <session>`, as `launch` says.
    fn resume(&self, session: &str, launch: &Launch) -> Result<Command> {
        Ok(command(["--resume", session], launch))
    }
}

impl Naming for Claude {
    /// `address` as the name of a Claude Code session, the name other sessions send messages
    /// to; an error if Claude Code would cut it.
    fn name<'a>(&self, address: &'a str) -> Result<&'a str> {
        let n = address.chars().count();
        if n > NAME_MAX {
            bail!(
                "Claude Code cuts a session's name at {NAME_MAX} characters, and this thread's \
                 sessions would be named {address}, {n} characters: its address, \
                 <project>.<thread>, the name of the project's folder in ~/ai, a dot, then the \
                 thread's. Give the thread, or the project's folder, a shorter name."
            );
        }
        Ok(address)
    }

    /// `/rename <address>`, Claude Code's command that names the session it is typed in.
    fn renaming(&self, address: &str) -> String {
        format!("/rename {address}")
    }
}

/// Claude Code's configuration folder, read through `var`: `$CLAUDE_CONFIG_DIR`, else
/// `~/.claude`.
fn config_dir(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let var = |k: &str| var(k).filter(|v| !v.is_empty());
    var(CONFIG_DIR)
        .map(PathBuf::from)
        .or_else(|| Some(PathBuf::from(var("HOME")?).join(".claude")))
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
fn transcript_path(config: &Path, session: &str, cwd: &Path) -> PathBuf {
    config
        .join("projects")
        .join(project_dir(cwd))
        .join(format!("{session}.jsonl"))
}

/// The transcript of `session` under `config`: in the project folder of `cwd`, the folder the
/// session started in, else in whichever project folder holds it. Of several that hold it, the
/// file written last: the one the session writes to, where another is a copy left behind. The
/// order a folder lists its entries in is not kept, so it chooses nothing.
fn transcript(config: &Path, session: &str, cwd: &Path) -> Option<PathBuf> {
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
        .filter_map(|p| {
            let meta = fs::metadata(&p).ok().filter(|m| m.is_file())?;
            Some((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), p))
        })
        .max()
        .map(|(_, p)| p)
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

/// The sessions in `claude agents --json`'s output `bytes`, as [`Claude::running`] gives them.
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
fn ran_in(path: &Path) -> Option<PathBuf> {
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

/// `claude` in `launch`'s folder with `first`, the session's name if it is given one, the
/// thread's instructions as an added system prompt, then the launcher's arguments, last so that
/// a `--name` among them wins; its temporary files in `launch`'s folder for them, if it has one.
fn command(first: [&str; 2], launch: &Launch) -> Command {
    let mut claude = Command::new("claude");
    claude.args(first);
    if let Some(name) = launch.name {
        // One word, so that a name beginning with '-' is never read as an option.
        claude.arg(format!("--name={name}"));
    }
    if let Some(text) = launch.instructions {
        claude.args(["--append-system-prompt", text]);
    }
    claude.args(launch.args).current_dir(launch.dir);
    if let Some(tmp) = launch.tmp {
        claude.env(TMPDIR, tmp);
    }
    claude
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
        let tmp = tempfile::TempDir::new().unwrap();
        let fake = tmp.path().join("claude");
        fs::write(&fake, "sleep 600\n").unwrap();
        let began = std::time::Instant::now();
        // A file just written is not run itself: a process that another test is starting may still
        // hold it open for writing.
        let mut claude = Command::new("sh");
        let e = listed(claude.arg(&fake), Duration::from_millis(300)).unwrap_err();
        assert!(
            began.elapsed() < Duration::from_secs(60),
            "it waited for claude: {:?}",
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
        assert_eq!(Claude.name(&fits).unwrap(), fits);
        let wide = format!("p.{}", "é".repeat(NAME_MAX - 2));
        assert_eq!(
            Claude.name(&wide).unwrap(),
            wide,
            "characters count, not bytes"
        );
        let over = format!("{fits}a");
        let e = Claude.name(&over).unwrap_err().to_string();
        assert!(
            e.contains("at 200 characters") && e.contains(", 201 characters:"),
            "{e}"
        );
    }

    #[test]
    fn a_session_is_run_under_the_name_it_is_given_and_under_none_without() {
        let args = |name: Option<&str>| -> Vec<String> {
            let launch = Launch {
                dir: Path::new("/r"),
                name,
                instructions: Some("Be brief."),
                args: &["--model".to_string()],
                tmp: None,
            };
            let claude = command(["--resume", "s-1"], &launch);
            assert_eq!(claude.get_current_dir(), Some(Path::new("/r")));
            claude
                .get_args()
                .map(|a| a.to_str().unwrap().to_string())
                .collect()
        };
        let rest = ["--append-system-prompt", "Be brief.", "--model"];
        assert_eq!(
            args(Some("-p.dev")),
            [&["--resume", "s-1", "--name=-p.dev"][..], &rest[..]].concat()
        );
        assert_eq!(args(None), [&["--resume", "s-1"][..], &rest[..]].concat());
    }

    #[test]
    fn a_new_session_is_written_under_the_folder_the_environment_names() {
        let launch = Launch {
            dir: Path::new("/work/app"),
            name: Some("p.dev"),
            instructions: None,
            args: &[],
            tmp: None,
        };
        let start = Claude
            .start(&|k| (k == CONFIG_DIR).then(|| "/c".to_string()), &launch)
            .unwrap();
        let session = start.session.session;
        assert_eq!(
            start.session.transcript,
            Some(Path::new("/c/projects/-work-app").join(format!("{session}.jsonl")))
        );
        let args: Vec<&str> = start
            .command
            .get_args()
            .map(|a| a.to_str().unwrap())
            .collect();
        assert_eq!(args, ["--session-id", &session, "--name=p.dev"]);
        let e = Claude.start(&|_| None, &launch).err().unwrap();
        assert_eq!(e.to_string(), "No home directory: set CLAUDE_CONFIG_DIR.");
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

    /// Of two project folders that hold the session, neither the one it started in, the
    /// transcript is the file written last, whichever folder is listed first.
    #[test]
    fn of_two_folders_holding_the_session_the_transcript_is_the_one_written_last() {
        let config = tempfile::TempDir::new().unwrap();
        let files = ["-a", "-b"].map(|p| {
            let dir = config.path().join("projects").join(p);
            fs::create_dir_all(&dir).unwrap();
            let f = dir.join("s-1.jsonl");
            fs::write(&f, "").unwrap();
            f
        });
        let old = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        let new = old + Duration::from_secs(60);
        for newer in 0..2 {
            for (i, f) in files.iter().enumerate() {
                let at = if i == newer { new } else { old };
                fs::File::options()
                    .write(true)
                    .open(f)
                    .unwrap()
                    .set_modified(at)
                    .unwrap();
            }
            assert_eq!(
                transcript(config.path(), "s-1", Path::new("/work/app")),
                Some(files[newer].clone())
            );
        }
    }
}
