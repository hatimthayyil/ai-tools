use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Write},
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Command, ExitCode, Output, Stdio},
    ptr,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use ai_tools::{
    backup,
    file::human,
    harness::{Harness, hook},
    memory::Site,
    project::Project,
    repo,
    settings_file::Homes,
    summariser::Who,
    thread::{
        Key, Kind, Line, LineKind, NO_PAIR, NOT_ATTACHED, Store, Tree, turns, write::PutLines,
    },
    view,
};
use clap::Parser;
use common::{claude_project_dir, code, stderr, stdout};
use jiff::Timestamp;
use regex::Regex;
use serde_json::{Value, json};
use tempfile::TempDir;

mod common;

/// A project, a home whose `ai.toml` switches the background summariser off, a Claude Code
/// config dir and a fake `claude`, in a temporary directory.
struct Sandbox {
    _tmp: TempDir,
    root: PathBuf,
}

/// Before its directory goes, waits for every process its runs of `ai` started to end.
impl Drop for Sandbox {
    fn drop(&mut self) {
        common::ended(&self.root);
    }
}

impl Sandbox {
    fn new() -> Sandbox {
        let s = Sandbox::bare();
        s.init(&s.repo());
        s
    }

    /// A sandbox whose repository is not made yet, nor a project.
    fn bare() -> Sandbox {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        for d in ["home/.ai", "claude", "out", "bin"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        fs::write(
            root.join("home/.ai/ai.toml"),
            "[thread]\nsummarise-in-background = false\nharness = \"claude\"\n\n[memory]\nsummarise-in-background = false\n",
        )
        .unwrap();
        let s = Sandbox { _tmp: tmp, root };
        s.fake_claude();
        s
    }

    /// A project at `dir`.
    fn init(&self, dir: &Path) {
        fs::create_dir_all(dir).unwrap();
        Project::init_in(dir, &self.homes()).unwrap();
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    /// The user's homes, which `ai` finds from this sandbox's `HOME`.
    fn homes(&self) -> Homes {
        Homes::at(&self.root.join("home"))
    }

    /// Where Claude Code keeps the sessions started in `dir`.
    fn project(&self, dir: &Path) -> PathBuf {
        self.root
            .join("claude/projects")
            .join(claude_project_dir(dir))
    }

    /// Writes the transcript of `session` as Claude Code would, for a session started in the
    /// repository.
    fn transcript(&self, session: &str, text: &str) -> PathBuf {
        self.transcript_in(&self.repo(), session, text)
    }

    /// Writes the transcript of `session`, started in `dir`.
    fn transcript_in(&self, dir: &Path, session: &str, text: &str) -> PathBuf {
        let project = self.project(dir);
        fs::create_dir_all(&project).unwrap();
        let p = project.join(format!("{session}.jsonl"));
        fs::write(&p, text).unwrap();
        p
    }

    /// A `claude` that records its arguments, one per line, in `out/argv`, its working directory
    /// in `out/cwd`, and the folder it is given for temporary files in `out/tmp`; as `claude agents`, it answers as [`AGENTS`] says.
    fn fake_claude(&self) {
        let path = std::env::var("PATH").unwrap();
        let bash = std::env::split_paths(&path)
            .map(|d| d.join("bash"))
            .find(|p| p.is_file())
            .expect("bash on PATH");
        let src = self.root.join("claude.sh");
        let out = self.root.join("out");
        let body = format!(
            "#!{}\n{}\nprintf '%s\\n' \"$@\" > {}\npwd > {}\necho \"$CLAUDE_CODE_TMPDIR\" > {}\n",
            bash.display(),
            agents(&out),
            out.join("argv").display(),
            out.join("cwd").display(),
            out.join("tmp").display()
        );
        fs::write(&src, body).unwrap();
        let dst = self.root.join("bin/claude");
        assert!(
            Command::new("cp")
                .arg(&src)
                .arg(&dst)
                .status()
                .unwrap()
                .success()
        );
        fs::set_permissions(&dst, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }

    /// A `claude` that also answers as the compactor (`-p`), by the first message it gets: one
    /// holding `BAD` fails, one holding `LONG` gets a 600-byte line each time, one holding
    /// `SLOW` never answers while `out/hang` exists (its pid in `out/slow.pid`), one asking for a
    /// notes topic's summary gets a scope and a gist, any other gets a short line after `delay`
    /// seconds. Each message it gets adds a line to `out/calls`.
    /// Started as Claude Code, it records as [`Sandbox::fake_claude`].
    fn fake_compactor(&self, delay: &str) {
        let path = std::env::var("PATH").unwrap();
        let bash = std::env::split_paths(&path)
            .map(|d| d.join("bash"))
            .find(|p| p.is_file())
            .expect("bash on PATH");
        let out = self.root.join("out");
        let body = format!(
            r#"#!{bash}
{agents}
if [ "$1" != "-p" ]; then
  printf '%s\n' "$@" > {argv}
  pwd > {cwd}
  exit 0
fi
long=$(printf '%0600d' 0)
mode=
while IFS= read -r l; do
  echo >> {out}/calls
  if [ -z "$mode" ]; then
    case "$l" in
      *BAD*) mode=bad ;;
      *LONG*) mode=long ;;
      *SLOW*) mode=slow ;;
      *"Summarise this topic"*) mode=topic ;;
      *) mode=good ;;
    esac
  fi
  if [ $mode = slow ] && [ -e {out}/hang ]; then
    echo $$ > {out}/slow.pid
    exec sleep 600
  fi
  case $mode in
    bad) printf '%s\n' '{{"type":"result","is_error":true,"result":"overloaded"}}' ;;
    long) printf '{{"type":"result","result":"<summary>%s</summary>"}}\n' "$long" ;;
    topic) printf '%s\n' '{{"type":"result","result":"a scope\n\na gist"}}' ;;
    good|slow) sleep {delay}; printf '%s\n' '{{"type":"result","result":"<summary>a line</summary>"}}' ;;
  esac
done
"#,
            bash = bash.display(),
            agents = agents(&out),
            out = out.display(),
            argv = out.join("argv").display(),
            cwd = out.join("cwd").display(),
        );
        let dst = self.root.join("bin/claude");
        fs::remove_file(&dst).unwrap();
        fs::write(&dst, body).unwrap();
        fs::set_permissions(&dst, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    }

    /// The messages [`Sandbox::fake_compactor`] has answered.
    fn calls(&self) -> usize {
        fs::read_to_string(self.root.join("out/calls")).map_or(0, |c| c.lines().count())
    }

    /// Whether thread `name` holds line `level@last`.
    fn has_line(&self, name: &str, level: u32, last: u64) -> bool {
        let t = self.store().thread(name).unwrap();
        t.snapshot()
            .unwrap()
            .line(Key { level, last })
            .unwrap()
            .is_some()
    }

    /// The arguments the fake `claude` was last run with.
    fn argv(&self) -> Vec<String> {
        let p = self.root.join("out/argv");
        let argv = fs::read_to_string(&p)
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        fs::remove_file(p).unwrap();
        argv
    }

    /// The directory the fake `claude` was last run in.
    fn claude_dir(&self) -> PathBuf {
        let p = self.root.join("out/cwd");
        let dir = fs::read_to_string(&p).unwrap().trim_end().into();
        fs::remove_file(p).unwrap();
        dir
    }

    /// The folder the fake `claude` was last given for its temporary files.
    fn claude_tmp(&self) -> PathBuf {
        let p = self.root.join("out/tmp");
        let dir = fs::read_to_string(&p).unwrap().trim_end().into();
        fs::remove_file(p).unwrap();
        dir
    }

    /// `ai` run in `dir`.
    fn bin(&self, dir: &Path) -> Command {
        let mut c = common::ai(&self.root);
        let path = common::path();
        c.current_dir(dir)
            .env("CLAUDE_CONFIG_DIR", self.root.join("claude"))
            .env(
                "PATH",
                format!("{}:{path}", self.root.join("bin").display()),
            );
        c
    }

    fn cmd(&self, dir: &Path) -> Command {
        let mut c = self.bin(dir);
        c.arg("thread");
        c
    }

    fn ai(&self, args: &[&str]) -> Output {
        self.cmd(&self.repo()).args(args).output().unwrap()
    }

    /// `ai args` run in the repository, inside `session` if given.
    fn top(&self, session: Option<&str>, args: &[&str]) -> Output {
        let mut c = self.bin(&self.repo());
        if let Some(id) = session {
            c.env("CLAUDE_CODE_SESSION_ID", id);
        }
        c.args(args).output().unwrap()
    }

    /// `ai thread args` run outside any repository.
    fn outside(&self, args: &[&str]) -> Output {
        self.cmd(&self.root.join("out"))
            .args(args)
            .output()
            .unwrap()
    }

    /// `ai thread hook claude` run in the repository with `event` on stdin, as the plugin runs
    /// it.
    fn hook(&self, event: Value) -> Output {
        self.hook_at(&self.repo(), event)
    }

    /// `ai thread hook claude` run in `dir` with `event` on stdin.
    fn hook_at(&self, dir: &Path, event: Value) -> Output {
        self.hook_child(dir, event).wait_with_output().unwrap()
    }

    /// `ai thread hook claude` started in `dir`, `event` written to its stdin, which is then
    /// closed.
    fn hook_child(&self, dir: &Path, event: Value) -> std::process::Child {
        let mut c = self.cmd(dir);
        c.args(["hook", "claude"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(format!("{event}\n").as_bytes()).unwrap();
        drop(stdin);
        child
    }

    /// `ai thread args` run inside session `session`, as its Bash tool runs it.
    fn ai_in(&self, session: &str, args: &[&str]) -> Output {
        self.ai_at(&self.repo(), session, args)
    }

    /// `ai thread args` run in `dir`, inside session `session`.
    fn ai_at(&self, dir: &Path, session: &str, args: &[&str]) -> Output {
        self.cmd(dir)
            .env("CLAUDE_CODE_SESSION_ID", session)
            .args(args)
            .output()
            .unwrap()
    }

    fn store(&self) -> Store {
        Store::find_in(&self.homes(), &self.repo())
            .unwrap()
            .unwrap()
    }

    /// Writes line `level@last` of thread `name`.
    fn line(&self, name: &str, level: u32, last: u64, text: &str) {
        let kind = match level {
            0 => LineKind::Chunk,
            1 => LineKind::Turn,
            _ => LineKind::Node,
        };
        let line = Line {
            ts: Timestamp::now(),
            kind,
            who: Who::default(),
            text: text.into(),
        };
        PutLines {
            thread: name.into(),
            lines: vec![(Key { level, last }, line)],
        }
        .apply(&self.store())
        .unwrap();
    }

    /// `ai thread args` in the repository on a terminal, `keys` typed once it reads a key: its
    /// exit code and everything the terminal showed.
    fn on_terminal(&self, args: &[&str], keys: &[u8]) -> (i32, String) {
        let (mut master, slave) = pty();
        let mut c = self.cmd(&self.repo());
        c.args(args)
            .stdin(slave.try_clone().unwrap())
            .stdout(slave.try_clone().unwrap())
            .stderr(slave.try_clone().unwrap());
        let mut child = c.spawn().unwrap();
        drop(c);
        let deadline = Instant::now() + Duration::from_secs(10);
        while canonical(&slave) {
            assert!(child.try_wait().unwrap().is_none(), "it ended unasked");
            assert!(Instant::now() < deadline, "it never read a key");
            thread::sleep(Duration::from_millis(10));
        }
        drop(slave);
        master.write_all(keys).unwrap();
        let mut shown = Vec::new();
        let _ = master.read_to_end(&mut shown);
        let code = child.wait().unwrap().code().unwrap();
        (code, String::from_utf8_lossy(&shown).into())
    }
}

/// How the fake `claude` answers `claude agents --json`, the sessions it runs: the contents of
/// `out/agents-<name>.json` for the configuration directory `<name>` it is asked under (`usual`
/// when the environment names none), else of `out/agents.json`, else none; failing, with `boom`
/// on stderr, while `out/agents.fail` exists.
const AGENTS: &str = r#"if [ "$1" = agents ]; then
  if [ -e {out}/agents.fail ]; then echo boom >&2; exit 1; fi
  cat "{out}/agents-$(basename "${CLAUDE_CONFIG_DIR:-usual}").json" 2>/dev/null \
    || cat {out}/agents.json 2>/dev/null || echo '[]'
  exit 0
fi"#;

/// [`AGENTS`] for the sandbox's `out` directory.
fn agents(out: &Path) -> String {
    AGENTS.replace("{out}", &out.display().to_string())
}

/// A pseudo-terminal of 24 rows by 80 columns: its master and slave ends.
fn pty() -> (File, File) {
    let (mut master, mut slave) = (0, 0);
    let size = libc::winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let r = unsafe { libc::openpty(&mut master, &mut slave, ptr::null_mut(), ptr::null(), &size) };
    assert_eq!(r, 0, "openpty: {}", io::Error::last_os_error());
    unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) }
}

/// Whether terminal `t` reads lines, not keys: the picker has not asked yet.
fn canonical(t: &File) -> bool {
    let mut tio = MaybeUninit::<libc::termios>::uninit();
    assert_eq!(
        unsafe { libc::tcgetattr(t.as_raw_fd(), tio.as_mut_ptr()) },
        0
    );
    unsafe { tio.assume_init() }.c_lflag & libc::ICANON != 0
}

/// `git args` in `dir`, which must succeed: its stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    stdout(&o)
}

/// The lock git takes to move the branch HEAD names in the repository at `dir`.
fn branch_lock(dir: &Path) -> PathBuf {
    let head = git(dir, &["symbolic-ref", "HEAD"]);
    dir.join(".git").join(format!("{}.lock", head.trim()))
}

/// Exit 0 with this stdout.
fn ok(o: Output, want: &str) {
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""), "{}", stdout(&o));
    assert_eq!(stdout(&o), want);
}

/// Exit 0, with a build's plan and lines, then an end that says `want`: its first line
/// without the time it took, then what follows its log.
fn build_ends(o: Output, want: &str) {
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""), "{}", stdout(&o));
    let out = stdout(&o);
    let end =
        Regex::new(r"(?s)\nBuilt (\d+ lines?) in [^:]+: ([^\n]*)\n[^\n]*\nLog: [^\n]*\n(.*)$")
            .unwrap();
    let c = end
        .captures(&out)
        .unwrap_or_else(|| panic!("no end: {out}"));
    assert_eq!(
        format!("Built {}: {}\n{}", &c[1], &c[2], &c[3]),
        want,
        "{out}"
    );
}

/// Exit 1 with this message.
fn fails(o: Output, err: &str) {
    fails_with(o, 1, err);
}

/// Exit `status` with this message.
fn fails_with(o: Output, status: i32, err: &str) {
    assert_eq!(
        (code(&o), stdout(&o).as_str(), stderr(&o).as_str()),
        (status, "", err)
    );
}

/// Exit 4 with this message.
fn unpaired(o: Output, err: &str) {
    fails_with(o, i32::from(NO_PAIR), err);
}

/// Exit 3, nothing printed.
fn unattached(o: Output) {
    assert_eq!(code(&o), i32::from(NOT_ATTACHED), "{}", stderr(&o));
    assert_eq!((stdout(&o).as_str(), stderr(&o).as_str()), ("", ""));
}

/// Exit 0, nothing on stderr, and what `ai thread sync` says of a sync.
fn synced(o: Output) {
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""), "{}", stdout(&o));
    let said = Regex::new(
        r"^(Copied \d+ new items? into thread \S+|Thread \S+ already holds all of this session)\.\n$",
    )
    .unwrap();
    assert!(said.is_match(&stdout(&o)), "{}", stdout(&o));
}

/// Claude Code's hook input for event `name` of session `session`, as the plugin sends it.
fn event(name: &str, session: &str) -> Value {
    json!({"hook_event_name": name, "session_id": session})
}

/// The input of a start of session `session`, as `source` says.
fn started(session: &str, source: &str) -> Value {
    json!({"hook_event_name": "SessionStart", "session_id": session, "source": source})
}

/// The input of the start of session `session` that a fold's `/clear` began after `from`.
fn going_on(session: &str, from: &str) -> Value {
    let mut e = started(session, "clear");
    e["previous_session_id"] = json!(from);
    e
}

/// `e` with its transcript, `path`.
fn at(mut e: Value, path: &Path) -> Value {
    e["transcript_path"] = json!(path);
    e
}

/// The answer of `ai thread hook`: exit 0, nothing on stderr, and the JSON it printed, null for
/// nothing.
fn answer(o: &Output) -> Value {
    assert_eq!((code(o), stderr(o).as_str()), (0, ""), "{}", stdout(o));
    let out = stdout(o);
    if out.is_empty() {
        return Value::Null;
    }
    assert!(
        out.ends_with("}\n") && out.matches('\n').count() == 1,
        "{out}"
    );
    serde_json::from_str(&out).unwrap()
}

/// The answer to an event of a session attached to no thread, or that ai did nothing for:
/// nothing at all.
fn no_thread(o: Output) {
    assert_eq!(answer(&o), Value::Null);
}

/// The instructions for a fold's handoff that ai answers Claude Code's `Fold` with.
fn instructions() -> String {
    hook::instructions(Harness::Claude.adapter().hook().unwrap())
}

/// The answer to a fold of a session attached to no thread: the instructions for its handoff,
/// and nothing else.
fn instructed(o: Output) {
    assert_eq!(
        answer(&o),
        json!({"hookSpecificOutput": {"hookEventName": "Fold", "instructions": instructions()}})
    );
}

/// The answer to event `name` of a session attached to `thread`, with nothing else.
fn on_thread(o: Output, name: &str, thread: &str) {
    assert_eq!(
        answer(&o),
        json!({"hookSpecificOutput": {"hookEventName": name, "thread": thread}})
    );
}

/// The answer to an event ai failed at: `said`, and nothing else.
fn hook_failed(o: Output, said: &str) {
    assert_eq!(answer(&o), json!({"systemMessage": said}));
}

/// The view an answer to event `name` of a session attached to `thread` carries.
fn view_of(o: &Output, name: &str, thread: &str) -> String {
    let a = answer(o);
    let specific = &a["hookSpecificOutput"];
    assert_eq!(
        (
            &specific["hookEventName"],
            &specific["thread"],
            &a["systemMessage"]
        ),
        (&json!(name), &json!(thread), &Value::Null),
        "{a}"
    );
    specific["additionalContext"].as_str().unwrap().to_string()
}

fn fixture(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/claude");
    fs::read_to_string(p.join(name)).unwrap()
}

/// A transcript of `n` turns: the user's `ask(k)` and a reply that does not end the turn, so
/// it is the turn's work and the last turn stays open.
fn talk(n: usize, ask: impl Fn(usize) -> String) -> String {
    let mut out = String::new();
    let mut parent = Value::Null;
    for k in 0..n {
        let (u, a) = (format!("u{k}"), format!("a{k}"));
        let ts = format!("2026-10-14T10:{:02}:{:02}.000Z", k / 60, k % 60);
        let user = json!({
            "type": "user", "uuid": u, "parentUuid": parent, "timestamp": ts,
            "origin": {"kind": "human"},
            "message": {"role": "user", "content": ask(k)},
        });
        let reply = json!({
            "type": "assistant", "uuid": a, "parentUuid": u, "timestamp": ts,
            "message": {"model": "claude-opus-5-5", "role": "assistant",
                "content": [{"type": "text", "text": format!("reply {k}")}]},
        });
        out += &format!("{user}\n{reply}\n");
        parent = json!(a);
    }
    out
}

/// `text` with every entry recording `dir` as the directory it ran in.
fn ran_in(text: &str, dir: &Path) -> String {
    text.lines()
        .map(|l| {
            let mut v: Value = serde_json::from_str(l).unwrap();
            v["cwd"] = json!(dir);
            format!("{v}\n")
        })
        .collect()
}

/// The sequence number of the last item of each turn on the newest branch of `name`.
fn turn_ends(s: &Sandbox, name: &str) -> Vec<u64> {
    let t = s.store().thread(name).unwrap();
    let tree: Tree = t.snapshot().unwrap().tree().unwrap();
    let tip = *tree.tips().last().unwrap();
    let branch = tree.branch(tip);
    turns(&tree.path(tip))
        .iter()
        .map(|x| branch[x.span.end - 1] as u64)
        .collect()
}

/// Waits up to a minute for `done`, as for a committer in the background: fails naming `what`
/// if it never is.
fn until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "waited a minute for {what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// The lines of one section of a view, each item under a turn's number with its whole id.
fn section(view: &str, title: &str) -> Vec<String> {
    let Some((_, rest)) = view.split_once(&format!("\n## {title}\n")) else {
        return Vec::new();
    };
    let mut turn = "";
    let mut out = Vec::new();
    for l in rest.split("\n\n## ").next().unwrap().lines() {
        match l {
            _ if !l.is_empty() && l.chars().all(|c| c.is_ascii_digit()) => turn = l,
            _ if l.starts_with('.') => out.push(format!("{turn}{l}")),
            _ => out.push(l.to_string()),
        }
    }
    out
}

/// A hook of a session attached to no thread answers nothing, but for a fold, which it answers
/// with the instructions for the handoff alone: a session on no thread folds too.
#[test]
fn a_hook_of_an_unattached_session_answers_nothing_but_a_folds_instructions() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(1, |_| "hello".into()));
    let events = [
        started("s-1", "startup"),
        started("s-1", "resume"),
        started("s-1", "compact"),
        started("s-1", "clear"),
        event("Stop", "s-1"),
        event("SessionEnd", "s-1"),
    ];
    let fold = || event("Fold", "s-1");
    for e in &events {
        no_thread(s.hook(e.clone()));
        no_thread(s.hook_at(&s.root.join("out"), e.clone()));
    }
    instructed(s.hook(fold()));
    instructed(s.hook_at(&s.root.join("out"), fold()));
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    for e in events {
        no_thread(s.hook(e));
    }
    instructed(s.hook(fold()));
    assert!(s.store().attached("claude", "s-1").unwrap().is_none());
}

#[test]
fn a_hook_that_cannot_read_its_event_exits_1_saying_why() {
    let s = Sandbox::new();
    let mut c = s.cmd(&s.repo());
    let o = c
        .args(["hook", "claude"])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    fails(
        o,
        "Cannot read the hook's input as Claude Code's hook JSON. EOF while parsing a value at line 1 column 0\n",
    );
    for (e, err) in [
        (
            json!({"hook_event_name": "Stop"}),
            "Cannot read the hook's input as Claude Code's hook JSON. missing field `session_id` at line 1 column 26\n",
        ),
        (
            event("UserPromptSubmit", "s-1"),
            "'UserPromptSubmit' is not a hook event ai answers for Claude Code.\n",
        ),
        (
            event("SessionStart", "s-1"),
            "The hook's SessionStart input has no source.\n",
        ),
    ] {
        fails(s.hook(e), err);
    }
    for harness in ["codex", "pi"] {
        fails(
            {
                let mut c = s.cmd(&s.repo());
                c.args(["hook", harness])
                    .stdin(Stdio::null())
                    .output()
                    .unwrap()
            },
            &format!("ai answers no hook of {harness} yet.\n"),
        );
    }
    let o = s.ai(&["hook", "gemini"]);
    assert_eq!(code(&o), 2, "{}", stderr(&o));
}

#[test]
fn porcelain_without_a_thread_says_what_to_do() {
    let s = Sandbox::new();
    let attach = "This session is not attached to a thread, and this project has none. Create one, then attach this session: ai thread new <name>; ai thread attach <name>\n";
    let start = "No threads in this project. Create one: ai thread new <name>\n";
    for cmd in [&["view"][..], &["zoom", "0"], &["grep", "x"], &["build"]] {
        // A grep exits 2 on an error, as grep does.
        let status = if cmd[0] == "grep" { 2 } else { 1 };
        fails_with(s.ai_in("s-1", cmd), status, attach);
        fails_with(s.ai(cmd), status, start);
    }
    fails(
        s.ai_in("s-1", &["detach"]),
        "This session is not attached to a thread.\n",
    );
    fails(
        s.ai(&["view", "dev"]),
        "No thread dev in this project. Create it: ai thread new dev\n",
    );
    fails(
        s.outside(&["view", "dev"]),
        "Not in a project: no ai.toml here or above. Run `ai init` in the project's top directory.\n",
    );
}

#[test]
fn a_thread_is_named_else_attached_else_the_only_one_else_listed() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(2, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let dev = stdout(&s.ai(&["view", "dev"]));
    assert!(dev.starts_with("# Thread `dev`\n"), "{dev}");
    let own = stdout(&s.ai_in("s-1", &["view"]));
    assert_eq!(head_and_turns(&own).1, head_and_turns(&dev).1);
    ok(s.ai(&["view"]), &dev);
    ok(s.ai_in("s-2", &["view"]), &dev);
    let zoom = stdout(&s.ai(&["zoom", "-t", "dev", "0"]));
    ok(s.ai_in("s-2", &["zoom", "0"]), &zoom);

    s.transcript("s-3", &talk(3, |k| format!("other {k}")));
    ok(
        s.ai_in("s-3", &["new", "other"]),
        "Created thread other. Start it: ai thread resume other\n",
    );
    ok(s.ai_in("s-3", &["attach", "other"]), "Attached to other.\n");
    let rows = "This project's threads, newest first:\n  other  3 turns  2026-10-14 10:00\n  dev    2 turns  2026-10-14 10:00\n";
    fails(
        s.ai(&["view"]),
        &format!("Name a thread: ai thread view <name>. {rows}"),
    );
    fails(
        s.ai_in("s-2", &["zoom", "0"]),
        &format!(
            "This session is not attached to a thread. Attach it with `ai thread attach <name>`, or name one: ai thread zoom -t <name> <id>. {rows}"
        ),
    );
    ok(s.ai_in("s-1", &["view"]), &own);
    ok(s.ai_in("s-1", &["view", "dev"]), &own);
    ok(s.ai_in("s-1", &["zoom", "0"]), &zoom);
    ok(
        s.ai_in("s-1", &["view", "other"]),
        &stdout(&s.ai(&["view", "other"])),
    );
}

#[test]
fn on_a_terminal_a_picker_chooses_the_thread() {
    let s = Sandbox::new();
    for (session, name, n) in [("s-1", "dev", 2), ("s-2", "other", 3)] {
        s.transcript(session, &talk(n, |k| format!("{name} {k}")));
        assert_eq!(code(&s.ai(&["new", name])), 0);
        assert_eq!(code(&s.ai_in(session, &["attach", name])), 0);
    }
    let (code, shown) = s.on_terminal(&["view"], b"\x1b");
    assert_eq!(code, 1, "{shown}");
    assert!(shown.contains("No thread chosen."), "{shown}");
    assert!(!shown.contains("# Thread"), "{shown}");

    let (code, shown) = s.on_terminal(&["view"], b"\r");
    assert_eq!(code, 0, "{shown}");
    assert!(
        shown.contains("# Thread `other`"),
        "Enter takes the newest, listed first: {shown}"
    );
}

#[test]
fn plumbing_is_hidden_from_help_and_the_harness_flag_is_shown() {
    let s = Sandbox::new();
    let help = stdout(&s.ai(&["--help"]));
    for cmd in [
        "resume", "list", "view", "attach", "detach", "sync", "zoom", "build",
    ] {
        assert!(help.contains(&format!("\n  {cmd} ")), "{cmd}: {help}");
    }
    for cmd in [
        "hook",
        "session-name",
        "pair-name",
        "reply",
        "nap",
        "claude",
    ] {
        assert!(!help.contains(cmd), "{cmd}: {help}");
    }
    for cmd in [
        "list", "view", "attach", "detach", "sync", "zoom", "grep", "build", "reply",
    ] {
        let help = stdout(&s.ai(&[cmd, "--help"]));
        assert!(help.contains("--harness <HARNESS>"), "{cmd}: {help}");
        for flag in ["--session", "--transcript"] {
            assert!(!help.contains(flag), "{cmd} {flag}: {help}");
        }
    }
    let help = stdout(&s.top(None, &["view", "--help"]));
    assert!(help.contains("--harness <HARNESS>"), "ai view: {help}");
    for flag in ["--session", "--transcript"] {
        assert!(!help.contains(flag), "ai view {flag}: {help}");
    }
    let top = stdout(&s.top(None, &["--help"]));
    assert!(
        !top.contains("\n  reply "),
        "ai reply is ai thread reply: {top}"
    );
}

#[test]
fn attach_sync_and_detach() {
    let s = Sandbox::new();
    let all = fixture("interject.jsonl");
    let half: String = all.split_inclusive('\n').take(8).collect();
    s.transcript("s-1", &half);
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let t = s.store().thread("dev").unwrap();
    let n = t.snapshot().unwrap().len().unwrap();
    assert!(n > 0, "the transcript is found from the session id");
    let path = s.transcript("s-1", &all);
    let o = s.ai(&[
        "sync",
        "--harness",
        "claude",
        "--session",
        "s-1",
        "--transcript",
        path.to_str().unwrap(),
    ]);
    let m = t.snapshot().unwrap().len().unwrap();
    assert!(m > n);
    ok(o, &format!("Copied {} new items into thread dev.\n", m - n));
    on_thread(s.hook(at(event("Stop", "s-1"), &path)), "Stop", "dev");
    ok(
        s.ai_in("s-1", &["sync"]),
        "Thread dev already holds all of this session.\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    ok(
        s.ai(&["new", "other"]),
        "Created thread other. Start it: ai thread resume other\n",
    );
    fails(
        s.ai(&["attach", "other", "--harness", "claude", "--session", "s-1"]),
        "Session claude s-1 is attached to dev. Run ai thread detach --harness claude --session s-1 before attaching to other.\n",
    );
    ok(s.ai_in("s-1", &["detach"]), "Detached from dev.\n");
    ok(s.ai_in("s-1", &["attach", "other"]), "Attached to other.\n");
    ok(s.ai_in("s-1", &["detach"]), "Detached from other.\n");
    fails(
        s.ai_in("s-1", &["detach"]),
        "This session is not attached to a thread.\n",
    );
    fails(
        s.ai_in("s-1", &["sync"]),
        "This session is not attached to a thread.\n",
    );
    no_thread(s.hook(event("Stop", "s-1")));

    for cmd in ["attach", "detach", "sync"] {
        let args = [cmd, "dev"];
        fails(
            s.ai(&args[..usize::from(cmd == "attach") + 1]),
            "No session: run this inside a session, or pass --harness and --session.\n",
        );
    }
    let o = s.ai_in("s-1", &["attach", "a/b"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("is not a thread name"));
    let o = s.outside(&["attach", "dev", "--harness", "claude", "--session", "s-1"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).starts_with("Not in a project"));
    let o = s.outside(&["sync", "--harness", "claude", "--session", "s-1"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).starts_with("Not in a project"), "{}", stderr(&o));
}

/// A transcript's first row as `/fold` leaves it: the view the plugin appended, in a session
/// started in `dir`.
fn view_row(dir: &Path) -> String {
    let row = json!({
        "type": "user", "isMeta": true, "uuid": "v1", "parentUuid": null,
        "timestamp": "2026-10-14T17:00:00.000Z", "cwd": dir,
        "origin": {"kind": "plugin", "name": "ai"},
        "message": {"role": "user", "content": [{"type": "text", "text": "You are awake."}]},
    });
    format!("{row}\n")
}

#[test]
fn a_start_after_another_session_attaches_it_where_that_one_ends() {
    const AGENT: &str = "a1b2c3d4e5f6a7b8c";
    let s = Sandbox::new();
    let all = ran_in(&fixture("subagent.jsonl"), &s.repo());
    let part: String = all.split_inclusive('\n').take(5).collect();
    let old = s.transcript("s-1", &part);
    let sub = fixture(&format!("subagent/subagents/agent-{AGENT}.jsonl"));
    let lines: Vec<&str> = sub.split_inclusive('\n').collect();
    let agent = |session: &str, text: String| {
        let dir = s.project(&s.repo()).join(session).join("subagents");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("agent-{AGENT}.jsonl")), text).unwrap();
        let meta = format!("subagent/subagents/agent-{AGENT}.meta.json");
        fs::write(dir.join(format!("agent-{AGENT}.meta.json")), fixture(&meta)).unwrap();
    };
    agent("s-1", lines[..2].concat());
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");

    fs::write(&old, &all).unwrap();
    agent("s-1", lines[..4].concat());
    agent("s-2", lines[4..].concat());
    s.transcript("s-2", &view_row(&s.repo()));
    on_thread(s.hook(going_on("s-2", "s-1")), "SessionStart", "dev");
    let t = s.store().thread("dev").unwrap();
    let snap = t.snapshot().unwrap();
    let binding = |id: &str| snap.binding("claude", id).unwrap().unwrap();
    let (before, after) = (binding("s-1"), binding("s-2"));
    assert!(before.is_attached() && after.is_attached());
    let heads = snap.heads().unwrap();
    let last = heads.iter().rfind(|h| h.session == "s-1").unwrap();
    assert_eq!(
        (last.entry.as_str(), before.tip),
        ("a3", Some(last.seq)),
        "the session before is synced to its end first"
    );
    assert_eq!(
        (after.graft, after.tip),
        (before.tip, None),
        "it goes on from that session's branch"
    );
    let items = snap.agent_items("claude", AGENT).unwrap();
    let chain: Vec<(&str, &str, Option<&str>)> = items
        .iter()
        .map(|i| {
            let parent = i.parent.as_ref().map(|p| p.entry.as_str());
            (i.id.session.as_str(), i.id.entry.as_str(), parent)
        })
        .collect();
    assert_eq!(
        chain,
        [
            ("s-1", "s1", None),
            ("s-1", "sa1", Some("s1")),
            ("s-1", "sr1", Some("sa1")),
            ("s-2", "sa2", Some("sr1")),
            ("s-2", "c1", Some("sa2")),
            ("s-2", "sa3", Some("c1")),
        ],
        "a subagent that ran on through the clear is one agent, each entry once"
    );
    assert!(snap.agent("claude", AGENT).unwrap().unwrap().call.is_some());
    let mark = snap.mark();
    synced(s.ai_in("s-2", &["sync"]));
    synced(s.ai_in("s-1", &["sync"]));
    assert_eq!(t.snapshot().unwrap().mark(), mark, "a sync adds nothing");
    assert_eq!(
        t.snapshot().unwrap().agent_items("claude", AGENT).unwrap(),
        items
    );

    ok(s.ai(&["resume", "dev"]), "");
    assert_eq!(
        s.argv(),
        ["--resume", "s-2", "--name=repo.dev"],
        "the session that goes on comes before the one it took over from"
    );
    let turn = talk(1, |_| "go on".into())
        .replace("\"u0\"", "\"n0\"")
        .replace("\"parentUuid\":null", "\"parentUuid\":\"v1\"");
    s.transcript("s-2", &(view_row(&s.repo()) + &ran_in(&turn, &s.repo())));
    synced(s.ai_in("s-2", &["sync"]));
    let snap = t.snapshot().unwrap();
    let first = snap
        .heads()
        .unwrap()
        .into_iter()
        .find(|h| h.session == "s-2");
    assert_eq!(
        first.map(|h| (h.entry, h.parent)),
        Some(("n0".into(), before.tip)),
        "the view is no item: the first message hangs on the session before"
    );

    on_thread(s.hook(going_on("s-5", "s-1")), "SessionStart", "dev");
    let snap = t.snapshot().unwrap();
    assert_ne!(before.tip, snap.graft().unwrap());
    assert_eq!(
        snap.binding("claude", "s-5").unwrap().unwrap().graft,
        before.tip,
        "from that session's branch, not the thread's newest item"
    );
    on_thread(s.hook(going_on("s-2", "s-1")), "SessionStart", "dev");
    assert_eq!(
        t.snapshot().unwrap().binding("claude", "s-2").unwrap(),
        snap.binding("claude", "s-2").unwrap(),
        "carried again, a session stays where it is"
    );
    no_thread(s.hook(going_on("s-3", "s-8")));
    no_thread(s.hook(going_on("s-3", "")));
    no_thread(s.hook(started("s-3", "clear")));
    assert!(s.store().attached("claude", "s-3").unwrap().is_none());
    no_thread(s.hook_at(&s.root.join("out"), going_on("s-3", "s-1")));
    hook_failed(
        s.hook(going_on("s-1", "s-1")),
        "ai could not attach this session where session s-1 is: Session claude s-1 cannot go on from itself.",
    );
    ok(
        s.ai(&["new", "other"]),
        "Created thread other. Start it: ai thread resume other\n",
    );
    ok(s.ai_in("s-4", &["attach", "other"]), "Attached to other.\n");
    hook_failed(
        s.hook(going_on("s-4", "s-1")),
        "ai could not attach this session where session s-1 is: Session claude s-4 is attached to other. Run ai thread detach --harness claude --session s-4 before attaching to dev.",
    );
}

/// The sessions of `fixtures/claude/moved`: one the user moved to the background, and the one it
/// went on in there.
const MOVED: [&str; 2] = [
    "1a2b3c4d-5e6f-4a7b-8c9d-0e1f2a3b4c5d",
    "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f",
];

#[test]
fn a_session_moved_to_the_background_stays_on_the_thread_in_the_one_it_goes_on_in() {
    let [first, second] = MOVED;
    let s = Sandbox::new();
    let all = before_move(&s);
    let part: String = all.split_inclusive('\n').take(5).collect();
    let old = s.transcript(first, &part);
    ok(
        s.ai_in(first, &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in(first, &["attach", "dev"]), "Attached to dev.\n");
    let path = |id: &str| s.project(&s.repo()).join(format!("{id}.jsonl"));
    let forked = |id: &str| s.hook(at(started(id, "fork"), &path(id)));
    let copy = |o: Output| {
        assert_eq!(
            answer(&o)["hookSpecificOutput"],
            json!({
                "hookEventName": "SessionStart",
                "told": ["This session is a fork, which ai attaches to no thread."],
            })
        );
    };
    copy(forked(second));

    // Claude Code writes where the session goes on before the new one starts, and the new one's
    // transcript at the latest with its first message.
    fs::write(&old, &all).unwrap();
    on_thread(forked(second), "SessionStart", "dev");
    copy(forked("s-9"));
    let t = s.store().thread("dev").unwrap();
    let snap = t.snapshot().unwrap();
    let binding = |id: &str| snap.binding("claude", id).unwrap().unwrap();
    let (before, after) = (binding(first), binding(second));
    assert!(before.is_attached() && after.is_attached());
    let entry = |seq: Option<u64>| snap.item(seq.unwrap()).unwrap().id.entry;
    assert_eq!(entry(before.tip), "a2", "the first is synced to its end");
    assert_eq!((after.graft, after.tip), (before.tip, None));
    let n = snap.len().unwrap();

    s.transcript(second, &ran_in(&fixture("moved/after.jsonl"), &s.repo()));
    on_thread(
        s.hook(at(event("Stop", second), &path(second))),
        "Stop",
        "dev",
    );
    let heads = t.snapshot().unwrap().heads().unwrap();
    let new: Vec<_> = heads[n as usize..]
        .iter()
        .map(|h| (h.entry.as_str(), h.parent))
        .collect();
    assert_eq!(new, [("u2", before.tip), ("a3", Some(n))]);

    // The first, resumed, goes on too, and is moved again.
    let again =
        all.clone() + &ran_in(&said("u7", "a2", "Now the tests."), &s.repo()) + &went_on_in("s-3");
    fs::write(&old, &again).unwrap();
    on_thread(forked("s-3"), "SessionStart", "dev");
    let snap = t.snapshot().unwrap();
    let binding = |id: &str| snap.binding("claude", id).unwrap().unwrap();
    let u7 = snap.item(n + 2).unwrap();
    assert_eq!(
        (u7.id.entry.as_str(), u7.parent.unwrap().entry.as_str()),
        ("u7", "a2")
    );
    assert_eq!(
        (binding(first).tip, binding("s-3").graft),
        (Some(n + 2), Some(n + 2))
    );
    assert_eq!(
        binding(second).tip,
        Some(n + 1),
        "the second stays as it was"
    );
    assert_eq!(snap.len().unwrap(), n + 3);
}

/// A message the user typed, entry `id` after `parent`, as Claude Code records it.
fn said(id: &str, parent: &str, text: &str) -> String {
    let row = json!({
        "type": "user", "uuid": id, "parentUuid": parent, "isSidechain": false,
        "timestamp": "2026-12-24T18:55:00.000Z", "origin": {"kind": "human"},
        "message": {"role": "user", "content": text},
    });
    format!("{row}\n")
}

/// When the sessions of these tests are moved: after any a test attaches is attached.
const MOVED_AT: &str = "2100-01-01T00:00:00.000Z";

/// The first of [`MOVED`], run in the repository of `s` and moved at [`MOVED_AT`].
fn before_move(s: &Sandbox) -> String {
    let text = fixture("moved/before.jsonl").replace("2026-12-24T18:40:49.944Z", MOVED_AT);
    ran_in(&text, &s.repo())
}

/// The line Claude Code ends a session's transcript with as it goes on in `session`.
fn went_on_in(session: &str) -> String {
    let row = json!({
        "type": "continued-in", "timestamp": MOVED_AT, "continuedInSessionId": session,
    });
    format!("{row}\n")
}

#[test]
fn a_session_moved_on_from_one_no_thread_met_is_on_the_thread_with_it() {
    let [first, second] = MOVED;
    let s = Sandbox::new();
    s.transcript(first, &before_move(&s));
    ok(
        s.ai_in(first, &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in(first, &["attach", "dev"]), "Attached to dev.\n");
    // ai was never asked of the second, which said more and was moved on, to and fro.
    let after = ran_in(&fixture("moved/after.jsonl"), &s.repo());
    s.transcript(second, &(after + &went_on_in(first) + &went_on_in("s-3")));
    s.transcript("s-3", &(went_on_in(second) + &went_on_in("s-4")));
    let path = s.project(&s.repo()).join("s-4.jsonl");
    on_thread(
        s.hook(at(started("s-4", "fork"), &path)),
        "SessionStart",
        "dev",
    );
    let snap = s.store().thread("dev").unwrap().snapshot().unwrap();
    let entries: Vec<String> = snap.heads().unwrap().into_iter().map(|h| h.entry).collect();
    assert_eq!(entries, ["u1", "a1", "r1", "a2", "u2", "a3"]);
    for id in [first, second, "s-3", "s-4"] {
        assert!(
            snap.binding("claude", id).unwrap().unwrap().is_attached(),
            "{id}"
        );
    }
    let graft = snap.binding("claude", "s-4").unwrap().unwrap().graft;
    assert_eq!(graft, Some(5), "after what the second said");

    ok(s.ai_in(second, &["detach"]), "Detached from dev.\n");
    ok(s.ai_in("s-3", &["detach"]), "Detached from dev.\n");
    s.transcript("s-3", &went_on_in("s-5"));
    let path = s.project(&s.repo()).join("s-5.jsonl");
    s.hook(at(started("s-5", "fork"), &path));
    assert!(
        s.store().attached("claude", "s-5").unwrap().is_none(),
        "the user took the ones between off the thread"
    );
}

#[test]
fn a_session_moved_before_it_was_attached_brings_no_other_to_its_thread() {
    let [first, second] = MOVED;
    let s = Sandbox::new();
    let before = before_move(&s).replace(MOVED_AT, "2026-01-01T00:00:00.000Z");
    s.transcript(first, &before);
    let after = ran_in(&fixture("moved/after.jsonl"), &s.repo());
    s.transcript(second, &(after + &went_on_in("s-3")));
    ok(
        s.ai_in(first, &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in(first, &["attach", "dev"]), "Attached to dev.\n");
    let on = |id: &str| s.store().attached("claude", id).unwrap().is_some();
    for id in [second, "s-3"] {
        let path = s.project(&s.repo()).join(format!("{id}.jsonl"));
        s.hook(at(started(id, "fork"), &path));
        assert!(!on(second) && !on(id), "{id}");
    }

    s.transcript(first, &(before + &went_on_in("s-4")));
    let path = s.project(&s.repo()).join("s-4.jsonl");
    on_thread(
        s.hook(at(started("s-4", "fork"), &path)),
        "SessionStart",
        "dev",
    );
}

#[test]
fn a_session_of_a_chain_that_cannot_be_read_is_told_and_the_last_is_on_the_thread() {
    let [first, second] = MOVED;
    for (broken, on_thread) in [(first, true), (second, false)] {
        let s = Sandbox::new();
        s.transcript(first, &before_move(&s));
        ok(
            s.ai_in(first, &["new", "dev"]),
            "Created thread dev. Start it: ai thread resume dev\n",
        );
        ok(s.ai_in(first, &["attach", "dev"]), "Attached to dev.\n");
        let after = ran_in(&fixture("moved/after.jsonl"), &s.repo());
        s.transcript(second, &(after + &went_on_in("s-3")));
        let folder = s.project(&s.repo()).join(broken);
        fs::create_dir_all(&folder).unwrap();
        std::os::unix::fs::symlink(&s.root, folder.join("elsewhere")).unwrap();

        let path = s.project(&s.repo()).join("s-3.jsonl");
        let a = answer(&s.hook(at(started("s-3", "fork"), &path)));
        assert_eq!(a["hookSpecificOutput"]["thread"], "dev", "{a}");
        let failed = a["systemMessage"].as_str().unwrap();
        assert!(
            failed.starts_with(&format!(
                "ai could not attach session {second} where session {first} is: "
            )) && failed.contains("not a symbolic link"),
            "{failed}"
        );
        let snap = s.store().thread("dev").unwrap().snapshot().unwrap();
        let binding = |id: &str| snap.binding("claude", id).unwrap();
        assert_eq!(binding(second).is_some(), on_thread);
        let from = if on_thread { second } else { first };
        assert_eq!(
            binding("s-3").unwrap().graft,
            binding(from).unwrap().tip,
            "after the last that could be attached"
        );
    }
}

#[test]
fn a_thread_that_cannot_be_read_is_told_and_stops_no_move_on_another() {
    let [first, second] = MOVED;
    let s = Sandbox::new();
    s.transcript(first, &before_move(&s));
    for name in ["aaa", "dev"] {
        ok(
            s.ai(&["new", name]),
            &format!("Created thread {name}. Start it: ai thread resume {name}\n"),
        );
    }
    ok(s.ai_in(first, &["attach", "dev"]), "Attached to dev.\n");
    let broken = s.store().dir().join("threads/aaa/sessions.jsonl");
    fs::write(broken, "{\"x\":1}\n").unwrap();
    for (id, thread) in [(second, json!("dev")), ("s-9", Value::Null)] {
        let path = s.project(&s.repo()).join(format!("{id}.jsonl"));
        let a = answer(&s.hook(at(started(id, "fork"), &path)));
        assert_eq!(a["hookSpecificOutput"]["thread"], thread);
        let failed = a["systemMessage"].as_str().unwrap();
        assert!(
            failed.starts_with(
                "ai could not look in every thread for the session this one goes on from: \
                 Thread aaa: session record 1 is corrupt"
            ),
            "{failed}"
        );
    }
}

#[test]
fn a_session_moved_to_the_background_and_never_used_leaves_the_first_to_resume() {
    let [first, second] = MOVED;
    let s = Sandbox::new();
    s.transcript(first, &before_move(&s));
    ok(
        s.ai_in(first, &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in(first, &["attach", "dev"]), "Attached to dev.\n");
    let titled = format!(
        "{}\n{}\n",
        json!({"type": "ai-title", "aiTitle": "Callers", "sessionId": second}),
        json!({"type": "agent-name", "agentName": "repo.dev", "sessionId": second}),
    );
    let path = s.transcript(second, &titled);
    on_thread(
        s.hook(at(started(second, "fork"), &path)),
        "SessionStart",
        "dev",
    );
    let agents = s.root.join("out/agents.json");
    fs::create_dir_all(s.root.join("out")).unwrap();
    fs::write(&agents, json!([{"sessionId": second}]).to_string()).unwrap();
    fails(
        s.ai(&["resume", "dev"]),
        &format!(
            "Cannot resume dev: session claude {second} is running. Go to it, or end it, then \
             try again.\nStart a new session instead: ai thread resume dev --new\n"
        ),
    );
    fs::write(&agents, "[]").unwrap();
    ok(s.ai(&["resume", "dev"]), "");
    assert_eq!(s.argv(), ["--resume", first, "--name=repo.dev"]);

    let after = ran_in(&fixture("moved/after.jsonl"), &s.repo());
    s.transcript(second, &(titled + &after));
    ok(s.ai(&["resume", "dev"]), "");
    assert_eq!(
        s.argv(),
        ["--resume", second, "--name=repo.dev"],
        "once used, the second goes on"
    );
}

#[test]
fn a_session_moved_to_the_background_from_no_thread_is_on_none() {
    let [first, second] = MOVED;
    let s = Sandbox::new();
    s.transcript(first, &before_move(&s));
    ok(
        s.ai_in(first, &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let on = |s: &Sandbox| s.store().attached("claude", second).unwrap().is_some();
    s.hook(started(second, "fork"));
    assert!(!on(&s));
    ok(s.ai_in(first, &["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_in(first, &["detach"]), "Detached from dev.\n");
    s.hook(started(second, "fork"));
    assert!(!on(&s), "the user took the first off the thread");
}

#[test]
fn a_fold_syncs_and_answers_with_the_view() {
    let s = Sandbox::new();
    let all = fixture("interject.jsonl");
    let first: String = all.split_inclusive('\n').take(14).collect();
    s.transcript("s-1", &first);
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    s.transcript("s-1", &all);
    let ends = turn_ends(&s, "dev");
    s.line("dev", 1, ends[0], "user asked to run the tests; two failed");
    let view = view_of(&s.hook(event("Fold", "s-1")), "Fold", "dev");
    assert!(view.starts_with("# Thread `dev`\n\nThis is the thread `dev`"));
    assert!(view.contains("`ai thread zoom 8+4`"));
    let ends = turn_ends(&s, "dev");
    assert_eq!(ends.len(), 4, "the fold synced the rest of the transcript");
    let list = section(&view, "Turns");
    assert_eq!(list[0], "0.0|user: Run the tests and fix what fails.");
    assert!(
        list[1].starts_with("0.1+3|ai: Running the tests. tool Bash: "),
        "the fold built the recent turns' work lines, free, without ids: {list:#?}"
    );
    assert_eq!(list[2], "1.0|user: Skip the network tests.");
    assert!(list[3].starts_with("1.1+6|ai: Skipping the network tests. tool Bash: "));
    assert!(
        !view.contains("user asked to run the tests"),
        "a recent turn shows its work lines, not its turn line"
    );
    assert_eq!(
        list[list.len() - 2..],
        [
            "3.0|user: Show me the diff instead.",
            "3.1|ai: The diff changes the test filter only."
        ],
        "the newest turn, ended, shows every item"
    );
    assert!(
        view.ends_with(
            "\n3\n.0|user: Show me the diff instead.\n.1|ai: The diff changes the test filter only.\n"
        ),
        "under its number: {view}"
    );
    assert_eq!(view.matches("\n## ").count(), 1, "one list: {view}");
    let start = s.hook(started("s-1", "startup"));
    assert_eq!(
        view_of(&start, "SessionStart", "dev"),
        view,
        "a new start reads the same"
    );
}

#[test]
fn a_commit_ai_cannot_ask_for_is_told_beside_what_the_event_did() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    s.transcript("s-1", &talk(2, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let queue = s.homes().repo.join(".git/ai-queue");
    if queue.exists() {
        fs::remove_dir_all(&queue).unwrap();
    }
    fs::write(&queue, "").unwrap();
    let uncommitted = "ai could not ask for the commit of ~/ai, so what it wrote for this event \
                       waits for the next commit: ";
    let told = |o: Output, name: &str, viewed: bool| {
        let a = answer(&o);
        let specific = &a["hookSpecificOutput"];
        assert_eq!(
            (&specific["hookEventName"], &specific["thread"]),
            (&json!(name), &json!("dev")),
            "{a}"
        );
        assert_eq!(specific["additionalContext"].is_string(), viewed, "{a}");
        let instructed = (name == "Fold").then(instructions);
        assert_eq!(
            specific["instructions"].as_str(),
            instructed.as_deref(),
            "{a}"
        );
        let failed = a["systemMessage"].as_str().unwrap_or_default();
        assert!(failed.starts_with(uncommitted), "{a}");
    };
    told(s.hook(started("s-1", "startup")), "SessionStart", true);
    told(s.hook(event("Fold", "s-1")), "Fold", true);
    told(s.hook(going_on("s-2", "s-1")), "SessionStart", false);
    assert!(s.store().attached("claude", "s-2").unwrap().is_some());
    told(s.hook(event("SessionEnd", "s-1")), "SessionEnd", false);
}

#[test]
fn a_sync_fails_with_its_reason() {
    let s = Sandbox::new();
    let path = s.root.join("out/p-1.jsonl");
    let p = path.to_str().unwrap();
    let flags = ["--harness", "codex", "--session", "p-1", "--transcript", p];
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(
        s.ai(&[&["attach", "dev"][..], &flags].concat()),
        "Attached to dev.\n",
    );
    let old = json!({
        "timestamp": "2026-12-12T10:00:00.000Z", "ordinal": 0, "type": "session_meta",
        "payload": {"id": "p-1", "cli_version": "0.150.0", "history_mode": "paginated"},
    });
    fs::write(&path, format!("{old}\n")).unwrap();
    fails(
        s.ai(&[&["sync"][..], &flags].concat()),
        &format!(
            "Cannot read codex session p-1: Codex 0.150.0 started it, and ai reads Codex sessions \
             started by 0.177.0 or later, which label where each part of a message came from: \
             {p}.\n"
        ),
    );
    let o = s.ai(&["attach", "dev", "--harness", "gemini", "--session", "p-2"]);
    assert_eq!(code(&o), 2, "a harness ai does not know: {}", stderr(&o));
    assert!(
        stderr(&o).contains("'gemini' is not a harness ai knows: claude, codex or pi."),
        "{}",
        stderr(&o)
    );
}

/// The id of the Codex session that the files of `tests/fixtures/codex` are of.
const CODEX_SESSION: &str = "0199c0de-0001-7000-8000-00000000c0de";

/// The text of a rollout file of [`CODEX_SESSION`] in `tests/fixtures/codex`.
fn codex_fixture(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex");
    fs::read_to_string(p.join(name)).unwrap()
}

impl Sandbox {
    /// The sandbox's Codex home, which `ai` is told of only through [`Sandbox::ai_codex`].
    fn codex_home(&self) -> PathBuf {
        self.root.join("codex")
    }

    /// Writes `text` as the rollout file of [`CODEX_SESSION`], where Codex keeps a session
    /// begun on 12 December 2026.
    fn rollout(&self, text: &str) -> PathBuf {
        let day = self.codex_home().join("sessions/2026/12/12");
        fs::create_dir_all(&day).unwrap();
        let p = day.join(format!("rollout-2026-12-12T10-00-00-{CODEX_SESSION}.jsonl"));
        fs::write(&p, text).unwrap();
        p
    }

    /// `ai thread args` for [`CODEX_SESSION`], run in the repository with `CODEX_HOME` set to
    /// the sandbox's Codex home.
    fn ai_codex(&self, args: &[&str]) -> Output {
        self.cmd(&self.repo())
            .env("CODEX_HOME", self.codex_home())
            .args(args)
            .args(["--harness", "codex", "--session", CODEX_SESSION])
            .output()
            .unwrap()
    }
}

impl Sandbox {
    /// `ai args` run in `dir` with `CODEX_HOME` set to the sandbox's Codex home, inside the
    /// sessions `env` names.
    fn named(&self, dir: &Path, env: &[(&str, &str)], args: &[&str]) -> Output {
        let mut c = self.bin(dir);
        c.env("CODEX_HOME", self.codex_home());
        c.envs(env.iter().copied()).args(args).output().unwrap()
    }
}

/// What a command says when the environment names a session of Claude Code and one of Codex.
const BOTH: &str = "Both CLAUDE_CODE_SESSION_ID and CODEX_THREAD_ID are set, as when one harness's session is started inside the other's, so ai cannot tell which session runs this command. Say which: --harness claude or --harness codex.\n";

#[test]
fn a_command_is_for_the_session_the_environment_names_of_either_harness() {
    let s = Sandbox::new();
    s.rollout(&codex_fixture("plain.jsonl"));
    let codex = |args: &[&str]| {
        let env = [("CODEX_THREAD_ID", CODEX_SESSION)];
        s.named(&s.repo(), &env, &[&["thread"][..], args].concat())
    };
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(codex(&["attach", "dev"]), "Attached to dev.\n");
    let marked = |o: Output| {
        let list = stdout(&o);
        let row = format!("\n  codex  {CODEX_SESSION}  attached  ");
        assert!(list.contains(&row), "{list}");
        list.ends_with("  this session\n")
    };
    assert!(marked(codex(&["list"])), "the Codex session is this one");
    assert!(
        !marked(s.ai_in("s-1", &["list"])),
        "a Claude Code one is not"
    );
    assert!(!marked(s.ai(&["list"])));
    // With two threads in the project, the session's is the one it is attached to.
    ok(
        s.ai(&["new", "other"]),
        "Created thread other. Start it: ai thread resume other\n",
    );
    let zoom = stdout(&s.ai(&["zoom", "-t", "dev", "0"]));
    assert!(zoom.starts_with("0.0|user: "), "{zoom}");
    ok(codex(&["zoom", "0"]), &zoom);
    assert_eq!(code(&s.ai(&["zoom", "0"])), 1, "no session, no thread");
    fails(
        s.named(
            &s.repo(),
            &[("CODEX_THREAD_ID", CODEX_SESSION)],
            &["thread", "reply"],
        ),
        "ai thread reply reads only Claude Code sessions, not codex.\n",
    );
    // --harness names one harness, and the environment its session.
    fails(
        codex(&["detach", "--harness", "claude"]),
        "No session: run this inside a session, or pass --harness and --session.\n",
    );
    ok(
        codex(&["detach", "--harness", "codex"]),
        "Detached from dev.\n",
    );
    // An id does not tell its harness.
    let o = s.ai(&["attach", "dev", "--session", CODEX_SESSION]);
    assert_eq!(code(&o), 2, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("required arguments were not provided:\n  --harness <HARNESS>"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn a_session_of_both_harnesses_is_refused_until_harness_says_which() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    s.transcript("s-1", &talk(2, |k| format!("question {k}")));
    s.rollout(&codex_fixture("plain.jsonl"));
    let env = [
        ("CLAUDE_CODE_SESSION_ID", "s-1"),
        ("CODEX_THREAD_ID", CODEX_SESSION),
    ];
    let both = |args: &[&str]| s.named(&s.repo(), &env, &[&["thread"][..], args].concat());
    let memory = |dir: &Path| {
        let o = s.named(dir, &env, &["view", "--whole"]);
        assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
        assert!(stdout(&o).starts_with("# Memory\n"), "{}", stdout(&o));
        assert!(!stdout(&o).contains("# Thread"), "{}", stdout(&o));
    };
    // A project with no thread holds none for a session to read, so no session is asked for.
    ok(
        both(&["list"]),
        "No threads in this project. Create one: ai thread new <name>\n",
    );
    memory(&s.repo());
    ok(
        both(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    for cmd in [
        &["attach", "dev"][..],
        &["detach"],
        &["list"],
        &["view"],
        &["view", "dev"],
        &["zoom", "-t", "dev", "0"],
        &["build"],
        &["build", "-t", "dev", "0"],
        &["sync"],
        &["pair-name"],
        &["reply"],
    ] {
        fails(both(cmd), BOTH);
    }
    fails_with(both(&["grep", "-t", "dev", "x"]), 2, BOTH);
    // The bare form takes no flags, so it names the command that does.
    let (told, _) = BOTH.split_once(" Say which").unwrap();
    let which = "ai thread view --harness claude or ai thread view --harness codex";
    fails(both(&[]), &format!("{told} Say which: {which}.\n"));
    fails(s.named(&s.repo(), &env, &["view"]), BOTH);
    let t = s.store().thread("dev").unwrap();
    assert!(t.snapshot().unwrap().bindings().unwrap().is_empty());

    // --harness says which.
    ok(
        both(&["attach", "dev", "--harness", "codex"]),
        "Attached to dev.\n",
    );
    let mine = |harness: &str| {
        let list = stdout(&both(&["list", "--harness", harness]));
        assert!(list.contains(&format!("  {CODEX_SESSION}  attached  ")));
        list.ends_with("  this session\n")
    };
    assert!(mine("codex") && !mine("claude"));
    ok(
        both(&["zoom", "0", "--harness", "claude"]),
        &stdout(&s.ai(&["zoom", "-t", "dev", "0"])),
    );
    ok(
        both(&["detach", "--harness", "codex"]),
        "Detached from dev.\n",
    );
    ok(
        both(&["attach", "dev", "--harness", "claude"]),
        "Attached to dev.\n",
    );

    // A command that reads no session runs: a build of a named thread's lines, as the
    // background summariser's is, the name of a named thread's other side, and `ai view`
    // outside a project.
    let o = both(&["build", "-t", "dev", "--dry-run"]);
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""), "{}", stdout(&o));
    ok(both(&["build", "-t", "dev", "--background"]), "");
    unpaired(
        both(&["pair-name", "dev"]),
        "Thread dev has no pair. Create it: ai thread new dev.pair\n",
    );
    memory(&s.root.join("out"));
}

/// A file opened as Codex opens a lock file, and locked as it locks one.
fn codex_lock(path: &Path) -> File {
    let file = File::options().read(true).write(true).open(path).unwrap();
    file.try_lock().unwrap();
    file
}

/// `rename` tells of the sessions ai names, and ai names no Codex session.
#[test]
fn remove_refuses_while_an_attached_codex_session_runs_and_rename_says_nothing_of_it() {
    let s = Sandbox::new();
    s.rollout(&codex_fixture("plain.jsonl"));
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_codex(&["attach", "dev"]), "Attached to dev.\n");
    let locks = s.codex_home().join("thread-writer-locks");
    fs::create_dir_all(&locks).unwrap();
    let coordination = locks.join(".coordination.lock");
    let session = locks.join(format!("{CODEX_SESSION}.lock"));
    fs::write(&coordination, "").unwrap();
    fs::write(&session, "").unwrap();

    // These runs are told of no Codex home: the session's is known from where its rollout
    // file sits, kept when the session was attached.
    let open = codex_lock(&session);
    fails(
        s.ai(&["remove", "dev"]),
        &format!(
            "Thread dev's session codex {CODEX_SESSION} is running. End it, then try again.\n"
        ),
    );
    ok(
        s.ai(&["rename", "dev", "reviewer"]),
        "Renamed thread dev to reviewer.\n",
    );

    let asking = codex_lock(&coordination);
    fails(
        s.ai(&["remove", "reviewer"]),
        &format!(
            "Cannot tell whether thread reviewer's sessions are running: another process has \
             held Codex's lock {} for 2s.\n",
            coordination.display()
        ),
    );
    // A Claude Code session of the thread runs too. Codex cannot tell, as its lock is held:
    // a rename still tells what Claude Code told, and a removal is refused.
    s.transcript("s-1", &talk(1, |k| format!("ask {k}")));
    ok(
        s.ai_in("s-1", &["attach", "reviewer"]),
        "Attached to reviewer.\n",
    );
    fs::write(
        s.root.join("out/agents.json"),
        r#"[{"sessionId":"s-1","name":"repo.reviewer"}]"#,
    )
    .unwrap();
    // Codex's coordination lock is held, so a rename that asked Codex would wait for it and
    // then say on stderr that it cannot tell. The exact stderr is how this test sees that it
    // did not ask.
    let o = s.ai(&["rename", "reviewer", "dev"]);
    assert_eq!(
        (code(&o), stdout(&o).as_str(), stderr(&o).as_str()),
        (
            0,
            "Renamed thread reviewer to dev.\n",
            "Session claude s-1 still runs as repo.reviewer. Name it again there: /rename \
             repo.dev\n"
        )
    );
    fails(
        s.ai(&["remove", "dev"]),
        &format!(
            "Cannot tell whether thread dev's sessions are running: another process has held \
             Codex's lock {} for 2s.\n",
            coordination.display()
        ),
    );
    ok(
        s.ai(&["rename", "dev", "reviewer"]),
        "Renamed thread dev to reviewer.\n",
    );
    drop(asking);
    fails(
        s.ai(&["remove", "reviewer"]),
        &format!(
            "Thread reviewer's sessions claude s-1 (repo.reviewer), codex {CODEX_SESSION} are \
             running. End them, then try again.\n"
        ),
    );
    fs::write(s.root.join("out/agents.json"), "[]").unwrap();
    fails(
        s.ai(&["remove", "reviewer"]),
        &format!(
            "Thread reviewer's session codex {CODEX_SESSION} is running. End it, then try \
             again.\n"
        ),
    );

    drop(open);
    let o = s.ai(&["remove", "reviewer"]);
    assert_eq!(
        code(&o),
        0,
        "a lock file nobody holds says nothing: {}",
        stderr(&o)
    );
    assert!(stdout(&o).starts_with("Removed thread reviewer. Restore it: "));
    assert!(session.exists(), "and ai removes none");
}

/// `resume.jsonl` holds two turns of one Codex session, which was resumed between them; its
/// first eight lines are the first turn. Each turn has a message a hook injected before the
/// prompt, which is no part of the conversation.
#[test]
fn a_codex_session_attached_to_a_thread_is_synced_and_read() {
    let s = Sandbox::new();
    let text = codex_fixture("resume.jsonl");
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let path = s.rollout(&lines[..8].concat());
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_codex(&["attach", "dev"]), "Attached to dev.\n");
    let first = "0.0|user: Add a changelog entry.\n0.1|ai: Added it under Unreleased.\n";
    ok(s.ai_codex(&["zoom", "0"]), first);
    let list = stdout(&s.ai_codex(&["list"]));
    assert!(list.starts_with("dev  1 turn  "), "{list}");
    assert!(
        list.contains(&format!("\n  codex  {CODEX_SESSION}  attached  ")),
        "{list}"
    );

    // Codex resumes the session and writes on in the same file, half of a line at first.
    let half = lines[8..12].concat() + &lines[12][..lines[12].len() / 2];
    fs::write(&path, lines[..8].concat() + &half).unwrap();
    synced(s.ai_codex(&["sync"]));
    ok(
        s.ai(&["zoom", "-t", "dev", "1"]),
        "1.0|user: Now tag the release.\n",
    );
    fs::write(&path, &text).unwrap();
    synced(s.ai_codex(&["sync"]));

    // The thread holds the session's turns: these runs name no session and no Codex home.
    let second = "1.0|user: Now tag the release.\n1.1|ai: Tagging.\n1.2|ai: Tagged v1.2.0.\n";
    ok(s.ai(&["zoom", "-t", "dev", "0"]), first);
    ok(s.ai(&["zoom", "-t", "dev", "1"]), second);
    let view = stdout(&s.ai(&["view", "dev"]));
    assert!(view.starts_with("# Thread `dev`\n"), "{view}");
    assert_eq!(
        section(&view, "Turns"),
        [
            "0.0|user: Add a changelog entry.",
            "0.1|ai: Added it under Unreleased.",
            "1.0|user: Now tag the release.",
            "1.1|ai: Tagging.",
            "1.2|ai: Tagged v1.2.0.",
        ]
    );
    ok(
        s.ai(&["grep", "-t", "dev", "-i", "tagged"]),
        "1.2|ai: Tagged v1.2.0.\n1 match.\n",
    );
    ok(
        s.ai(&["grep", "-t", "dev", "changelog"]),
        "0.0|user: Add a changelog entry.\n1 match.\n",
    );
    let injected = s.ai(&["grep", "-t", "dev", "awake"]);
    assert_eq!(
        (code(&injected), stdout(&injected).as_str()),
        (1, "No match.\n"),
        "what a hook injected is not in the thread"
    );
    let list = stdout(&s.ai(&["list"]));
    assert!(list.starts_with("dev  2 turns  "), "{list}");
}

/// The id of the Pi session that the files of `tests/fixtures/pi` are of.
const PI_SESSION: &str = "019d1e7c-5a00-7000-8000-00000000a1f0";

impl Sandbox {
    /// The sandbox's Pi agent folder, which `ai` is told of only through [`Sandbox::ai_pi`].
    fn pi_agent(&self) -> PathBuf {
        self.root.join("pi")
    }

    /// Writes `text` as the file of [`PI_SESSION`], where Pi keeps a session that ran in
    /// `/work/app`, made on 14 December 2026.
    fn pi_session(&self, text: &str) -> PathBuf {
        let dir = self.pi_agent().join("sessions/--work-app--");
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("2026-12-14T10-00-00-000Z_{PI_SESSION}.jsonl"));
        fs::write(&p, text).unwrap();
        p
    }

    /// `ai thread args` for [`PI_SESSION`], run in the repository with `PI_CODING_AGENT_DIR`
    /// set to the sandbox's Pi agent folder.
    fn ai_pi(&self, args: &[&str]) -> Output {
        self.cmd(&self.repo())
            .env("PI_CODING_AGENT_DIR", self.pi_agent())
            .args(args)
            .args(["--harness", "pi", "--session", PI_SESSION])
            .output()
            .unwrap()
    }
}

/// `plain.jsonl` holds two turns of one Pi session; its first eight lines are the first turn.
/// Each turn has ai's view before the prompt, which is no part of the conversation.
#[test]
fn a_pi_session_attached_to_a_thread_is_synced_and_read() {
    let s = Sandbox::new();
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pi/plain.jsonl");
    let text = fs::read_to_string(p).unwrap();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let path = s.pi_session(&lines[..8].concat());
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_pi(&["attach", "dev"]), "Attached to dev.\n");
    let first = "0.0|user: Add a changelog entry.\n0.1|ai: Added it under Unreleased.\n";
    ok(s.ai_pi(&["zoom", "0"]), first);
    let list = stdout(&s.ai_pi(&["list"]));
    assert!(list.starts_with("dev  1 turn  "), "{list}");
    assert!(
        list.contains(&format!("\n  pi  {PI_SESSION}  attached  ")),
        "{list}"
    );

    // Pi writes on, half of a line at first.
    let half = lines[8..10].concat() + &lines[10][..lines[10].len() / 2];
    fs::write(&path, lines[..8].concat() + &half).unwrap();
    ok(s.ai_pi(&["sync"]), "Copied 1 new item into thread dev.\n");
    ok(
        s.ai(&["zoom", "-t", "dev", "1"]),
        "1.0|user: Now tag the release.\n",
    );
    fs::write(&path, &text).unwrap();
    ok(s.ai_pi(&["sync"]), "Copied 4 new items into thread dev.\n");

    // The thread holds the session's turns: these runs name no session and no Pi folder.
    let second = "1.0|user: Now tag the release.\n1.1|ai: Tagging.\n1.2|tool bash: command=git tag \
                  v1.2.0\n1.3|output: (1 line, 11 bytes)\n1.4|ai: Tagged v1.2.0.\n";
    ok(s.ai(&["zoom", "-t", "dev", "0"]), first);
    ok(s.ai(&["zoom", "-t", "dev", "1"]), second);
    let view = stdout(&s.ai(&["view", "dev"]));
    assert!(view.starts_with("# Thread `dev`\n"), "{view}");
    assert_eq!(
        section(&view, "Turns"),
        [
            "0.0|user: Add a changelog entry.",
            "0.1|ai: Added it under Unreleased.",
            "1.0|user: Now tag the release.",
            "1.1|ai: Tagging.",
            "1.2|tool bash: command=git tag v1.2.0",
            "1.3|output: (1 line, 11 bytes)",
            "1.4|ai: Tagged v1.2.0.",
        ]
    );
    ok(
        s.ai(&["grep", "-t", "dev", "-i", "tagged"]),
        "1.4|ai: Tagged v1.2.0.\n1 match.\n",
    );
    ok(
        s.ai(&["grep", "-t", "dev", "changelog"]),
        "0.0|user: Add a changelog entry.\n1 match.\n",
    );
    let injected = s.ai(&["grep", "-t", "dev", "awake"]);
    assert_eq!(
        (code(&injected), stdout(&injected).as_str()),
        (1, "No match.\n"),
        "ai's view is not in the thread"
    );
    let list = stdout(&s.ai(&["list"]));
    assert!(list.starts_with("dev  2 turns  "), "{list}");

    // Inside a command Pi's model runs, the environment names the session.
    let named = |env: &[(&str, &str)], args: &[&str]| {
        let mut c = s.cmd(&s.repo());
        c.env("PI_CODING_AGENT_DIR", s.pi_agent())
            .env("PI_CODING_AGENT", "true")
            .envs(env.iter().copied());
        c.args(args).output().unwrap()
    };
    ok(
        named(&[("PI_SESSION_ID", PI_SESSION)], &["zoom", "0"]),
        first,
    );
    fails(
        named(
            &[
                ("PI_SESSION_ID", PI_SESSION),
                ("CLAUDE_CODE_SESSION_ID", "s-1"),
            ],
            &["zoom", "0"],
        ),
        "Both CLAUDE_CODE_SESSION_ID and PI_SESSION_ID are set, as when one harness's session is \
         started inside the other's, so ai cannot tell which session runs this command. Say \
         which: --harness claude or --harness pi.\n",
    );
}

/// Attaches [`PI_SESSION`] to a new thread `dev` with `env` set and no Pi folder named
/// otherwise, its file `plain.jsonl` written at `file`, and shows its first turn.
fn pi_session_found_at(file: impl Fn(&Sandbox) -> PathBuf, env: &[(&str, &str)]) {
    let s = Sandbox::new();
    let text =
        fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pi/plain.jsonl"));
    let file = file(&s);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, text.unwrap()).unwrap();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let pi = |args: &[&str]| {
        let mut c = s.cmd(&s.repo());
        c.envs(
            env.iter()
                .map(|&(k, v)| (k, v.replace("<root>", s.root.to_str().unwrap()))),
        );
        c.args(args)
            .args(["--harness", "pi", "--session", PI_SESSION])
            .output()
            .unwrap()
    };
    ok(pi(&["attach", "dev"]), "Attached to dev.\n");
    ok(
        pi(&["zoom", "0"]),
        "0.0|user: Add a changelog entry.\n0.1|ai: Added it under Unreleased.\n",
    );
}

#[test]
fn a_pi_sessions_file_is_found_in_pis_own_folder_in_the_home() {
    let name = format!("2026-12-14T10-00-00-000Z_{PI_SESSION}.jsonl");
    pi_session_found_at(
        |s| {
            s.root
                .join("home/.pi/agent/sessions/--work-app--")
                .join(&name)
        },
        &[],
    );
}

#[test]
fn a_pi_sessions_file_is_found_in_the_folder_pi_coding_agent_session_dir_names() {
    let name = format!("2026-12-14T10-00-00-000Z_{PI_SESSION}.jsonl");
    pi_session_found_at(
        |s| s.root.join("mine").join(&name),
        &[("PI_CODING_AGENT_SESSION_DIR", "<root>/mine")],
    );
}

/// `leaf.jsonl` goes back from its second turn to the first reply (`/tree`), labels it and
/// changes the model, and Pi writes nothing since. As after a Claude Code rewind, the thread
/// follows its newest item until Pi writes on the branch it went back to; then it follows that
/// branch, and the one Pi left is an ordinary branch.
#[test]
fn after_a_pi_tree_the_thread_follows_its_newest_item_until_pi_writes_on() {
    let s = Sandbox::new();
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pi/leaf.jsonl");
    let leaf = fs::read_to_string(p).unwrap();
    let path = s.pi_session(&leaf);
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_pi(&["attach", "dev"]), "Attached to dev.\n");
    let left = [
        "0.0|user: Add a retry to the fetch.",
        "0.1|ai: Added three retries.",
        "1.0|user: Make it ten.",
        "1.1|ai: Ten retries now.",
    ];
    for view in [s.ai(&["view", "dev"]), s.ai_pi(&["view"])] {
        let view = stdout(&view);
        assert_eq!(section(&view, "Turns"), left, "{view}");
        assert!(!view.contains("branches"), "{view}");
    }

    // Pi writes on from the model change, so on the branch of the first reply.
    let on = r#"{"type":"message","id":"b0000003","parentId":"3c000001","timestamp":"2026-12-14T15:00:07.000Z","message":{"role":"user","content":"Make it five.","timestamp":1797260407000}}
{"type":"message","id":"a0000003","parentId":"b0000003","timestamp":"2026-12-14T15:00:08.000Z","message":{"role":"assistant","content":[{"type":"text","text":"Five retries now."}],"api":"anthropic-messages","provider":"anthropic","model":"claude-opus-4-5","usage":{"input":1200,"output":40,"cacheRead":0,"cacheWrite":0,"totalTokens":1240,"cost":{"input":0.0036,"output":0.0006,"cacheRead":0,"cacheWrite":0,"total":0.0042}},"stopReason":"stop","timestamp":1797260408000}}
"#;
    fs::write(&path, leaf + on).unwrap();
    ok(s.ai_pi(&["sync"]), "Copied 2 new items into thread dev.\n");
    for (view, whose) in [
        (s.ai(&["view", "dev"]), "the newest"),
        (s.ai_pi(&["view"]), "your session's"),
    ] {
        let view = stdout(&view);
        assert_eq!(
            section(&view, "Turns"),
            [
                "0.0|user: Add a retry to the fetch.",
                "0.1|ai: Added three retries.",
                "1.0|user: Make it five.",
                "1.1|ai: Five retries now.",
            ],
            "{view}"
        );
        assert!(
            view.contains(&format!(
                "\nThe thread has 2 branches. This view follows {whose}, which ends at 1.1, \
                 written by pi session {PI_SESSION} at 2026-12-14 15:00.\n"
            )),
            "{view}"
        );
    }
    let list = stdout(&s.ai(&["list"]));
    assert!(list.starts_with("dev  2 turns  "), "{list}");
    assert!(
        list.lines().next().unwrap().contains("  2 branches"),
        "{list}"
    );
}

/// A Pi session named by hand whose file is not found is refused, saying where ai looked, and
/// is not attached.
#[test]
fn a_pi_session_named_by_hand_whose_file_is_not_found_is_not_attached() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let other = "019d1e7c-5a00-7000-8000-00000000b2e1";
    let o = s
        .cmd(&s.repo())
        .env("PI_CODING_AGENT_DIR", s.pi_agent())
        .args(["attach", "dev", "--harness", "pi", "--session", other])
        .output()
        .unwrap();
    fails(
        o,
        &format!(
            "Found no file of pi session {other}. ai looked in {}, in the folder of sessions \
             that ran in {}, then in every other. ai does not read Pi's --session-dir or its \
             sessionDir setting. Name its file with --transcript <path>.\n",
            s.pi_agent().join("sessions").display(),
            s.repo().display()
        ),
    );
    let snap = s.store().thread("dev").unwrap().snapshot().unwrap();
    assert_eq!(snap.binding("pi", other).unwrap(), None);
}

/// A Pi session attached by hand with a `--transcript` that names no file is refused, naming
/// the path, and is not attached: it would hold nothing, and every sync would say it holds
/// everything.
#[test]
fn a_pi_session_attached_by_hand_with_a_transcript_that_is_no_file_is_not_attached() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let typo = s.root.join("typo.jsonl");
    let o = s
        .cmd(&s.repo())
        .args(["attach", "dev", "--harness", "pi", "--session", PI_SESSION])
        .arg("--transcript")
        .arg(&typo)
        .output()
        .unwrap();
    fails(
        o,
        &format!(
            "Found no file at {}, which --transcript names as the file of pi session \
             {PI_SESSION}.\n",
            typo.display()
        ),
    );
    let snap = s.store().thread("dev").unwrap().snapshot().unwrap();
    assert_eq!(snap.binding("pi", PI_SESSION).unwrap(), None);
}

/// A file a newer Pi wrote, of a later version, with an entry ai does not know and one whose
/// parent the file does not hold: it is attached and synced as any other, ai says nothing of
/// what it does not know, and the thread keeps one branch.
#[test]
fn a_pi_session_with_what_ai_does_not_know_is_read_without_a_word() {
    let s = Sandbox::new();
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pi/plain.jsonl");
    let text = fs::read_to_string(p).unwrap();
    let new = r#"{"type":"bookmark","id":"f0000001","parentId":"a0000001","timestamp":"2026-12-14T10:00:06.000Z","note":"x"}"#;
    let text = text
        .replacen(r#""version":3"#, r#""version":4"#, 1)
        .replace(
            r#"{"type":"message","id":"b0000002","parentId":"#,
            &format!(
                "{new}\n{}",
                r#"{"type":"message","id":"b0000002","parentId":"#
            ),
        )
        .replace(r#""parentId":"b0000002""#, r#""parentId":"gone""#);
    assert!(text.contains("bookmark") && text.contains("gone"), "{text}");
    let path = s.pi_session("");
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_pi(&["attach", "dev"]), "Attached to dev.\n");
    fs::write(&path, text).unwrap();
    ok(s.ai_pi(&["sync"]), "Copied 7 new items into thread dev.\n");
    let view = stdout(&s.ai(&["view", "dev"]));
    assert_eq!(
        section(&view, "Turns"),
        [
            "0.0|user: Add a changelog entry.",
            "0.1|ai: Added it under Unreleased.",
            "1.0|user: Now tag the release.",
            "1.1|ai: Tagging.",
            "1.2|tool bash: command=git tag v1.2.0",
            "1.3|output: (1 line, 11 bytes)",
            "1.4|ai: Tagged v1.2.0.",
        ]
    );
    assert!(!view.contains("branches"), "{view}");
}

/// Pi's entry ids are random and differ only within a file, so two sessions of a thread can hold
/// different entries of one id. A fork's file begins with the entries of the session it was made
/// from, each with its id and its time.
#[test]
fn pi_entries_of_one_id_are_the_same_only_when_their_times_are() {
    let s = Sandbox::new();
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/pi/plain.jsonl");
    let first = fs::read_to_string(p).unwrap();
    s.pi_session(&first);
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_pi(&["attach", "dev"]), "Attached to dev.\n");
    let words = |session: &str| -> Vec<String> {
        let snap = s.store().thread("dev").unwrap().snapshot().unwrap();
        let items = snap.items().unwrap().into_iter();
        items
            .filter(|i| i.id.session == session)
            .filter_map(|i| match i.kind {
                Kind::User(said) | Kind::Text(said) => Some(said),
                _ => None,
            })
            .collect()
    };
    let attached = |session: &str, text: &str| {
        let path = s.root.join(format!("{session}.jsonl"));
        fs::write(&path, text.replace(PI_SESSION, session)).unwrap();
        let mut c = s.cmd(&s.repo());
        c.args(["attach", "dev", "--harness", "pi", "--session", session])
            .arg("--transcript")
            .arg(path);
        ok(c.output().unwrap(), "Attached to dev.\n");
        words(session)
    };
    assert_eq!(words(PI_SESSION).len(), 5);

    let other = first
        .replace("2026-12-14T", "2026-12-15T")
        .replace("Add a changelog entry.", "Fix the typo.");
    assert_eq!(
        attached("019d1e7c-5a00-7000-8000-00000000b2e1", &other),
        [
            "Fix the typo.",
            "Added it under Unreleased.",
            "Now tag the release.",
            "Tagging.",
            "Tagged v1.2.0.",
        ],
        "another session's entries of the same ids"
    );

    let on = r#"{"type":"message","id":"b0000003","parentId":"a0000003","timestamp":"2026-12-14T11:00:00.000Z","message":{"role":"user","content":"Push it.","timestamp":1797246000000}}"#;
    assert_eq!(
        attached(
            "019d1e7c-5a00-7000-8000-00000000c3d2",
            &format!("{first}{on}\n")
        ),
        ["Push it."],
        "a fork's copies are the entries the thread holds"
    );
}

/// Codex leaves the file a session began in as it was, and the session goes on in a new file,
/// named with a rollout id, in the folder of the day it was taken back.
#[test]
fn a_codex_session_taken_back_to_an_earlier_message_is_not_synced_from_its_old_file() {
    let s = Sandbox::new();
    let began = s.rollout(&codex_fixture("resume.jsonl"));
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_codex(&["attach", "dev"]), "Attached to dev.\n");
    synced(s.ai_codex(&["sync"]));

    let day = s.codex_home().join("sessions/2026/12/13");
    fs::create_dir_all(&day).unwrap();
    let on = day.join(format!(
        "rollout-2026-12-13T09-00-00-{CODEX_SESSION}_0199c0de-0002-7000-8000-00000000c0de.jsonl"
    ));
    let first = json!({
        "timestamp": "2026-12-13T09:00:00.000Z", "ordinal": 8, "type": "session_meta",
        "payload": {
            "id": CODEX_SESSION, "session_id": CODEX_SESSION, "cwd": "/work/app",
            "cli_version": "0.177.3", "source": "cli", "history_mode": "paginated",
            "history_base": {
                "thread_id": CODEX_SESSION, "end_ordinal_exclusive": 8, "end_byte_offset": 2600,
            },
        },
    });
    fs::write(&on, format!("{first}\n")).unwrap();
    let refused = format!(
        "Cannot read codex session {CODEX_SESSION}: it was taken back to an earlier message and \
         goes on in {}, and ai does not read such a session yet: {}.\n",
        on.display(),
        began.display()
    );
    // The sync is told of no transcript and no Codex home: it reads the path the thread
    // keeps, the file the session began in.
    let flags = ["--harness", "codex", "--session", CODEX_SESSION];
    fails(s.ai(&[&["sync"][..], &flags].concat()), &refused);
    fails(s.ai_codex(&["sync"]), &refused);
    ok(
        s.ai(&["zoom", "-t", "dev", "1"]),
        "1.0|user: Now tag the release.\n1.1|ai: Tagging.\n1.2|ai: Tagged v1.2.0.\n",
    );
    let again = stderr(&s.ai_codex(&["attach", "dev"]));
    assert!(
        again.starts_with(&format!(
            "Cannot read codex session {CODEX_SESSION}: it continues session {CODEX_SESSION} "
        )),
        "found by its name, the file it goes on in is refused by its first record: {again}"
    );
}

/// What `ai thread reply` adds to the error of a reference that fails.
const PART: &str = "To quote part of an answer, select it and run /reply.";

/// `reply.jsonl`'s turns are listed in `src/thread/reply.rs`'s tests: 7 "Tell me when they finish."
/// opens the latest answer.
#[test]
fn reply_quotes_answers_from_an_unattached_session_s_transcript_anywhere() {
    let s = Sandbox::new();
    let t = s.transcript("s-1", &fixture("reply.jsonl"));
    let t = t.to_str().unwrap();
    let latest = "> The docs fork is done.\n>\n> It added a README section.\n\n\
                  > The tests fork is done too.\n";
    ok(s.ai_in("s-1", &["reply"]), latest);
    ok(s.ai_in("s-1", &["reply", "-2"]), "> Two forks are on it.\n");
    ok(s.ai_in("s-1", &["reply", "7"]), latest);
    let outside = |args: &[&str]| {
        let flags = [
            "thread",
            "reply",
            "--harness",
            "claude",
            "--session",
            "s-1",
            "--transcript",
            t,
            "--",
        ];
        s.bin(&s.root.join("out"))
            .args(flags)
            .args(args)
            .output()
            .unwrap()
    };
    ok(outside(&["-2#1"]), "> Two forks are on it.\n");
    ok(outside(&["7#2"]), "> The tests fork is done too.\n");
    let no_10 = format!("This session has no turn 10: its turns run from 0 to 9. {PART}\n");
    fails(outside(&["10"]), &no_10);
    fails(s.ai_in("s-1", &["reply", "10"]), &no_10);
    let o = s.ai_in("s-1", &["reply", "--", "--help"]);
    assert_eq!((code(&o), stdout(&o).as_str()), (1, ""));
    assert!(
        stderr(&o).starts_with("Not a reply reference: --help."),
        "{}",
        stderr(&o)
    );
    let bare = s.outside(&["reply"]);
    fails(bare, "No Claude Code session: run this inside one.\n");
    fails(
        s.ai_in("s-2", &["reply"]),
        "Cannot find the transcript of session s-2.\n",
    );
    fails(
        s.top(
            None,
            &[
                "thread",
                "reply",
                "--harness",
                "codex",
                "--session",
                "p-1",
                "--transcript",
                t,
            ],
        ),
        "ai thread reply reads only Claude Code sessions, not codex.\n",
    );
}

#[test]
fn reply_reads_a_transcript_not_written_yet_as_a_session_with_no_replies() {
    let s = Sandbox::new();
    let reply = |t: &Path, refs: &[&str]| {
        let flags = [
            "thread",
            "reply",
            "--harness",
            "claude",
            "--session",
            "s-1",
            "--transcript",
        ];
        let out = s.root.join("out");
        let mut o = s.bin(&out);
        o.args(flags).arg(t).arg("--").args(refs).output().unwrap()
    };
    let unwritten = s.root.join("out/s-1.jsonl");
    fails(
        reply(&unwritten, &[]),
        &format!("This session has no replies yet, so -1 has nothing to quote. {PART}\n"),
    );
    fails(
        reply(&unwritten, &["0"]),
        &format!("This session has no turns yet, so 0 has nothing to quote. {PART}\n"),
    );
    let dir = s.root.join("out");
    fails(
        reply(&dir, &[]),
        &format!(
            "Cannot read {}. Is a directory (os error 21)\n",
            dir.display()
        ),
    );
}

#[test]
fn reply_quotes_several_references_in_order_and_none_if_one_fails() {
    let s = Sandbox::new();
    s.transcript("s-1", &fixture("reply.jsonl"));
    ok(
        s.ai_in("s-1", &["reply", "-2", "#2", "-2"]),
        "> Two forks are on it.\n\n> The tests fork is done too.\n\n> Two forks are on it.\n",
    );
    fails(
        s.ai_in("s-1", &["reply", "-1", "x"]),
        &format!(
            "Not a reply reference: x. Use -N, N, #k, -N#k or N#k; ai thread reply --help shows \
             each. {PART}\n"
        ),
    );
    fails(
        s.ai_in("s-1", &["reply", "-1", "#3"]),
        &format!("The latest answer has 2 replies, so #3 picks none. {PART}\n"),
    );
}

/// As `/reply` passes on what follows it, typed: in one argument, commas or spaces between the
/// references, quotes around them or around the lot.
#[test]
fn reply_takes_references_split_by_commas_or_spaces_and_drops_their_quotes() {
    let s = Sandbox::new();
    s.transcript("s-1", &fixture("reply.jsonl"));
    let both = "> Two forks are on it.\n\n> The tests fork is done too.\n";
    for args in [
        &["-2", "#2"][..],
        &["-2,#2"],
        &["-2, #2"],
        &["-2  #2 "],
        &["\"-2,#2\""],
        &["'-2', '#2'"],
        &["-2,", "'#2'"],
    ] {
        ok(s.ai_in("s-1", &[&["reply", "--"][..], args].concat()), both);
    }
    let latest = stdout(&s.ai_in("s-1", &["reply"]));
    ok(s.ai_in("s-1", &["reply", "--", " , ''"]), &latest);
    fails(
        s.ai_in("s-1", &["reply", "--", "1,2"]),
        &format!("Turn 1 is the report \"Check\", not your message, and it has no reply. {PART}\n"),
    );
}

/// One turn of session `id`: `ask`, then the final reply `answer`, entries `{n}` after `after`.
fn turn(id: &str, n: u32, after: Option<&str>, ask: &str, answer: &str) -> String {
    let at = |k: u32| format!("2026-11-03T10:{:02}:{:02}.000Z", n, k);
    let user = json!({
        "parentUuid": after, "isSidechain": false, "type": "user",
        "message": {"role": "user", "content": ask}, "origin": {"kind": "human"},
        "uuid": format!("{id}-u{n}"), "timestamp": at(0), "sessionId": id,
        "cwd": "/home/user/project", "version": "2.1.317",
    });
    let reply = json!({
        "parentUuid": format!("{id}-u{n}"), "isSidechain": false, "type": "assistant",
        "message": {"model": "claude-opus-5-5", "role": "assistant",
            "content": [{"type": "text", "text": answer}], "stop_reason": "end_turn"},
        "uuid": format!("{id}-a{n}"), "timestamp": at(1), "sessionId": id,
        "cwd": "/home/user/project", "version": "2.1.317",
    });
    format!("{user}\n{reply}\n")
}

/// Numbered as in `reply_quotes_answers_from_an_unattached_session_s_transcript_anywhere`, then
/// on: session s-2 continues the thread at turn 10.
#[test]
fn an_attached_session_numbers_turns_as_its_thread_does_synced_first() {
    let s = Sandbox::new();
    s.transcript("s-1", &fixture("reply.jsonl"));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let latest = stdout(&s.ai_in("s-1", &["reply"]));
    ok(s.ai_in("s-1", &["reply", "7"]), &latest);
    fails(
        s.ai_in("s-1", &["reply", "10"]),
        &format!("This branch has no turn 10: its turns run from 0 to 9. {PART}\n"),
    );
    ok(
        s.ai_in("s-1", &["reply", "6", "7#2", "-1#1"]),
        "> Two forks are on it.\n\n> The tests fork is done too.\n\n> The docs fork is done.\n>\n\
         > It added a README section.\n",
    );

    let mut text = turn("s-2", 0, None, "And now?", "Now this.");
    s.transcript("s-2", &text);
    ok(s.ai_in("s-2", &["reply", "0"]), "> Now this.\n");
    ok(s.ai_in("s-2", &["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_in("s-2", &["zoom", "10.0"]), "10.0|user: And now?\n");
    ok(s.ai_in("s-2", &["reply", "10"]), "> Now this.\n");
    ok(
        s.ai_in("s-2", &["reply", "0"]),
        &stdout(&s.ai_in("s-1", &["reply", "0"])),
    );
    text += &turn("s-2", 1, Some("s-2-a0"), "Then?", "Then this.");
    s.transcript("s-2", &text);
    ok(
        s.ai_in("s-2", &["reply", "11", "-1"]),
        "> Then this.\n\n> Then this.\n",
    );
}

/// What a fold leaves at the start of the session `id` it goes on in: `/clear`, as Claude Code
/// records a command it runs itself, then the view the plugin appends, entry `{id}-view`.
fn folded(id: &str) -> String {
    let row = |uuid: &str, after: Option<&str>, more: Value| {
        let mut v = json!({
            "parentUuid": after, "isSidechain": false, "type": "user",
            "uuid": format!("{id}-{uuid}"), "timestamp": "2026-11-03T10:00:00.000Z",
            "sessionId": id, "cwd": "/home/user/project", "version": "2.1.322",
        });
        v.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        format!("{v}\n")
    };
    let said = |content: &str| json!({"role": "user", "content": content});
    let caveat = "<local-command-caveat>The command below was run directly in Claude Code, not \
                  sent to you as a request.</local-command-caveat>";
    let clear = "<command-name>/clear</command-name>\n            \
                 <command-message>clear</command-message>\n            \
                 <command-args></command-args>";
    let view = "# Memory\n\nYou are awake.\n\n# Thread `dev`\n\n7.1|ai: The view's last reply.\n";
    [
        row(
            "caveat",
            None,
            json!({"isMeta": true, "message": said(caveat)}),
        ),
        row(
            "clear",
            Some(&format!("{id}-caveat")),
            json!({"message": said(clear)}),
        ),
        row(
            "view",
            Some(&format!("{id}-clear")),
            json!({"isMeta": true, "origin": {"kind": "plugin", "name": "ai"},
                "message": said(view)}),
        ),
    ]
    .concat()
}

/// The report of the fork `from` to session `id`, then the final reply `answer` to it, entries
/// `{id}-w{n}` and `{id}-a{n}` after `after`.
fn reported(id: &str, n: u32, after: &str, from: &str, answer: &str) -> String {
    let at = |k: u32| format!("2026-11-03T11:{:02}:{:02}.000Z", n, k);
    let notice = format!(
        "<task-notification>\n<task-id>w{n}</task-id>\n<status>completed</status>\n\
         <summary>Agent \"{from}\" finished</summary>\n<result>Done.</result>\n\
         </task-notification>"
    );
    let report = json!({
        "parentUuid": after, "isSidechain": false, "type": "user",
        "message": {"role": "user", "content": notice},
        "origin": {"kind": "task-notification", "producer": "session-task"},
        "promptSource": "system", "uuid": format!("{id}-w{n}"), "timestamp": at(0),
        "sessionId": id, "cwd": "/home/user/project", "version": "2.1.322",
    });
    let reply = json!({
        "parentUuid": format!("{id}-w{n}"), "isSidechain": false, "type": "assistant",
        "message": {"model": "claude-opus-5-5", "role": "assistant",
            "content": [{"type": "text", "text": answer}], "stop_reason": "end_turn"},
        "uuid": format!("{id}-a{n}"), "timestamp": at(1), "sessionId": id,
        "cwd": "/home/user/project", "version": "2.1.322",
    });
    format!("{report}\n{reply}\n")
}

/// Session s-2 goes on where s-1 folded: attached to its thread, its transcript holding the
/// fold's own rows and no answer.
#[test]
fn after_a_fold_an_attached_session_counts_answers_back_into_the_session_before() {
    let s = Sandbox::new();
    s.transcript("s-1", &fixture("reply.jsonl"));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let latest = stdout(&s.ai_in("s-1", &["reply"]));
    assert!(latest.ends_with("> The tests fork is done too.\n"));

    let mut text = folded("s-2");
    s.transcript("s-2", &text);
    fails(
        s.ai_in("s-2", &["reply"]),
        &format!("This session has no replies yet, so -1 has nothing to quote. {PART}\n"),
    );
    ok(s.ai_in("s-2", &["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_in("s-2", &["reply"]), &latest);
    ok(s.ai_in("s-2", &["reply", "7"]), &latest);
    ok(
        s.ai_in("s-2", &["reply", "-2", "#2"]),
        "> Two forks are on it.\n\n> The tests fork is done too.\n",
    );
    fails(
        s.ai_in("s-2", &["reply", "-6"]),
        &format!("-6 is past the oldest answer: this branch has 5 answers. {PART}\n"),
    );

    // A fork started before the fold reports to the session after it.
    text += &reported("s-2", 0, "s-2-view", "Late", "The late fork is done.");
    s.transcript("s-2", &text);
    ok(s.ai_in("s-2", &["reply"]), "> The late fork is done.\n");
    ok(s.ai_in("s-2", &["reply", "-2"]), &latest);
    fails(
        s.ai_in("s-2", &["reply", "10"]),
        &format!(
            "Turn 10 is the report \"Late\", not your message, and its reply follows a fold, in \
             no answer to a message of yours. {PART}\n"
        ),
    );

    text += &turn("s-2", 1, Some("s-2-a0"), "And now?", "Now this.");
    s.transcript("s-2", &text);
    ok(
        s.ai_in("s-2", &["reply", "-1", "-2", "-3"]),
        &format!("> Now this.\n\n> The late fork is done.\n\n{latest}"),
    );
    ok(s.ai_in("s-2", &["reply", "11"]), "> Now this.\n");
    fails(
        s.ai_in("s-2", &["reply", "-8"]),
        &format!("-8 is past the oldest answer: this branch has 7 answers. {PART}\n"),
    );
    ok(s.ai_in("s-1", &["reply"]), &latest);
}

/// A store of a format this ai does not read is refused whole, as threads an older ai kept are.
#[test]
fn reply_counts_back_in_the_transcript_alone_and_says_so_when_the_threads_cannot_be_read() {
    let s = Sandbox::new();
    s.transcript("s-1", &fixture("reply.jsonl"));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let latest = stdout(&s.ai_in("s-1", &["reply"]));
    fs::write(s.store().dir().join("format"), "99\n").unwrap();
    let refused = "This thread store is format 99; this ai reads up to ";

    let warned = |o: &Output| {
        let alone = "ai thread reply read this session's transcript alone, as it cannot read this \
                     project's threads: ";
        let e = stderr(o);
        assert!(
            e.starts_with(&format!("{alone}{refused}")) && e.ends_with(". Upgrade ai.\n"),
            "{e}"
        );
        assert_eq!(e.lines().count(), 1, "{e}");
    };
    let o = s.ai_in("s-1", &["reply"]);
    assert_eq!((code(&o), stdout(&o)), (0, latest.clone()));
    warned(&o);
    let o = s.ai_in("s-1", &["reply", "-2", "#2"]);
    assert_eq!(
        (code(&o), stdout(&o).as_str()),
        (
            0,
            "> Two forks are on it.\n\n> The tests fork is done too.\n"
        )
    );
    warned(&o);

    for refs in [&["7"][..], &["-1", "7"]] {
        let o = s.ai_in("s-1", &[&["reply"][..], refs].concat());
        assert_eq!((code(&o), stdout(&o).as_str()), (1, ""), "{refs:?}");
        let e = stderr(&o);
        assert!(
            e.starts_with(refused) && e.ends_with(". Upgrade ai.\n"),
            "a turn's number is the thread's: {e}"
        );
    }
}

#[test]
fn list_shows_this_repositorys_threads_newest_first_and_their_sessions() {
    let s = Sandbox::new();
    ok(
        s.ai(&["list"]),
        "No threads in this project. Create one: ai thread new <name>\n",
    );
    s.transcript("s-1", &fixture("rewind.jsonl"));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    s.transcript("s-2", &talk(100, |k| format!("question {k}")));
    ok(
        s.ai_in("s-2", &["new", "long-one"]),
        "Created thread long-one. Start it: ai thread resume long-one\n",
    );
    ok(
        s.ai_in("s-2", &["attach", "long-one"]),
        "Attached to long-one.\n",
    );
    s.transcript("s-10", &talk(1, |_| "later".into()));
    ok(s.ai_in("s-10", &["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_in("s-10", &["detach"]), "Detached from dev.\n");
    ok(
        s.ai_in("s-2", &["list"]),
        "long-one  100 turns  2026-10-14 10:01\n\
         \x20 claude  s-2  attached  2026-10-14 10:01  this session\n\
         dev         3 turns  2026-10-14 10:00  2 branches\n\
         \x20 claude  s-1   attached  2026-10-14 13:02\n\
         \x20 claude  s-10  detached  2026-10-14 10:00\n",
    );

    let toml = s.repo().join("ai.toml");
    let project = fs::read_to_string(&toml).unwrap();
    fs::write(
        &toml,
        format!(
            "{project}\n[threads.dev]\ndescription = \"Owns the source.\"\n\n[threads.gone]\ndescription = \"No such thread.\"\n"
        ),
    )
    .unwrap();
    ok(
        s.ai_in("s-2", &["list"]),
        "long-one  100 turns  2026-10-14 10:01\n\
         \x20 claude  s-2  attached  2026-10-14 10:01  this session\n\
         dev         3 turns  2026-10-14 10:00  2 branches  Owns the source.\n\
         \x20 claude  s-1   attached  2026-10-14 13:02\n\
         \x20 claude  s-10  detached  2026-10-14 10:00\n",
    );
}

/// `ai thread list` puts its threads in columns: names as wide as the widest, turn counts
/// right-aligned, then the newest times and descriptions one under another.
#[test]
fn list_aligns_its_threads_in_columns() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(1, |k| format!("question {k}")));
    s.transcript("s-2", &talk(12, |k| format!("question {k}")));
    for (session, name) in [("s-1", "a"), ("s-2", "longer-name")] {
        s.ai(&["new", name]);
        ok(
            s.ai_in(session, &["attach", name]),
            &format!("Attached to {name}.\n"),
        );
    }
    let toml = s.repo().join("ai.toml");
    let project = fs::read_to_string(&toml).unwrap();
    fs::write(
        &toml,
        format!(
            "{project}\n[threads.a]\ndescription = \"Short.\"\n\n[threads.longer-name]\ndescription = \"Long.\"\n"
        ),
    )
    .unwrap();
    ok(
        s.ai_in("s-2", &["list"]),
        "longer-name  12 turns  2026-10-14 10:00  Long.\n\
         \x20 claude  s-2  attached  2026-10-14 10:00  this session\n\
         a             1 turn   2026-10-14 10:00  Short.\n\
         \x20 claude  s-1  attached  2026-10-14 10:00\n",
    );
}

/// `ai thread list` is plain to a pipe, with a current thread to mark, and styled only when
/// CLICOLOR_FORCE asks for it and NO_COLOR does not forbid it.
#[test]
fn list_is_styled_only_when_asked() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(1, |k| format!("question {k}")));
    s.ai(&["new", "dev"]);
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let list = |env: &[(&str, &str)]| {
        let mut c = s.cmd(&s.repo());
        c.env("CLAUDE_CODE_SESSION_ID", "s-1")
            .envs(env.iter().copied());
        stdout(&c.arg("list").output().unwrap())
    };
    let plain = list(&[]);
    assert!(
        plain.contains("this session") && !plain.contains('\x1b'),
        "{plain:?}"
    );
    let forced = list(&[("CLICOLOR_FORCE", "1")]);
    assert_eq!(
        forced,
        "\x1b[1mdev\x1b[0m  1 turn  \x1b[2m2026-10-14 10:00\x1b[0m\n\
         \x20 claude  \x1b[2ms-1\x1b[0m  attached  \x1b[2m2026-10-14 10:00\x1b[0m  \
         \x1b[1mthis session\x1b[0m\n",
    );
    assert_eq!(list(&[("CLICOLOR_FORCE", "1"), ("NO_COLOR", "1")]), plain);
}

#[test]
fn view_prints_a_thread_in_parts_from_one_state() {
    let s = Sandbox::new();
    let ask = |k| {
        format!(
            "question {k} {}",
            "q".repeat(if k == 99 { 4_000 } else { 200 })
        )
    };
    s.transcript("s-2", &talk(100, ask));
    ok(
        s.ai_in("s-2", &["new", "long-one"]),
        "Created thread long-one. Start it: ai thread resume long-one\n",
    );
    ok(
        s.ai_in("s-2", &["attach", "long-one"]),
        "Attached to long-one.\n",
    );
    let ends = turn_ends(&s, "long-one");
    let text = |k: usize| format!("{k} {}", "w".repeat(700));
    for (k, &end) in ends.iter().enumerate() {
        s.line("long-one", 1, end, &text(k));
    }
    // The 96 turns before the recent three fold to 60 lines: the 24 oldest in nodes of 4, the
    // next 36 in pairs.
    for i in 0..30 {
        s.line("long-one", 2, ends[2 * i + 1], &text(i));
    }
    for i in 0..6 {
        s.line("long-one", 3, ends[4 * i + 3], &text(i));
    }
    let view = view_of(&s.hook(event("Fold", "s-2")), "Fold", "long-one");
    assert!(
        view.len() > 2 * 20_000 && view.len() < 3 * 19_000,
        "{}",
        view.len()
    );
    let first = stdout(&s.ai_in("s-2", &["view"]));
    let (header, body, next) = part(&first);
    assert_eq!(header, "ai thread view long-one, part 1 of 3.");
    assert_eq!(
        head_and_turns(&paged(&s, None, &["thread", "view", "long-one"])).1,
        head_and_turns(&view).1,
        "outside the session: the thread's newest branch, here the same"
    );
    let mut parts = body.to_string();
    s.transcript("s-2", &talk(101, ask));
    synced(s.ai_in("s-2", &["sync"]));
    assert_ne!(
        paged(&s, Some("s-2"), &["thread", "view"]),
        view,
        "the thread moved on"
    );
    let second = stdout(&s.top(None, &["page", next.unwrap()]));
    let (header, body, next) = part(&second);
    assert_eq!(header, "ai thread view long-one, part 2 of 3.");
    parts += body;
    let third = stdout(&s.top(None, &["page", next.unwrap()]));
    let (header, body, next) = part(&third);
    assert_eq!(
        (header, next),
        ("ai thread view long-one, part 3 of 3.", None)
    );
    parts += body;
    assert_eq!(parts, view, "the parts come from one state");
    fails(
        s.top(None, &["page", "99:1"]),
        "View 99 is gone: run the command again.\n",
    );
    fails(
        s.top(None, &["page", "2"]),
        "'2' is not a page. Copy it as printed, like 17:2.\n",
    );
}

/// A part of paged output: its header, its body and the page its `Next` line names, if any.
fn part(out: &str) -> (&str, &str, Option<&str>) {
    let (header, rest) = out.split_once('\n').expect(out);
    match rest.rsplit_once("Next: ai page ") {
        Some((body, next)) => (header, body, Some(next.trim_end())),
        None => (header, rest, None),
    }
}

#[test]
fn thread_alone_prints_the_view() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(2, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let view = stdout(&s.ai_in("s-1", &["view"]));
    assert!(view.contains("question 1"), "{view}");
    ok(s.ai_in("s-1", &[]), &view);
}

/// Every file under `dir`, by its path there, with its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for e in fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            match p.is_dir() {
                true => dirs.push(p),
                false => {
                    let bytes = fs::read(&p).unwrap();
                    found.insert(p.strip_prefix(dir).unwrap().to_path_buf(), bytes);
                }
            }
        }
    }
    found
}

/// The output of `c`, which must end within a minute: a command that waits on a lock the test
/// holds fails the test, and ends once the test lets the lock go.
fn ends(mut c: Command, what: &str) -> Output {
    let child = c
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || tx.send(child.wait_with_output().unwrap()));
    rx.recv_timeout(Duration::from_secs(60))
        .unwrap_or_else(|_| panic!("waited a minute for {what}"))
}

#[test]
fn a_view_only_reads_the_thread_and_leaves_the_store_as_it_was() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    s.transcript("s-1", &talk(2, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    s.transcript("s-2", &talk(1, |k| format!("other {k}")));
    ok(
        s.ai_in("s-2", &["new", "other"]),
        "Created thread other. Start it: ai thread resume other\n",
    );
    ok(s.ai_in("s-2", &["attach", "other"]), "Attached to other.\n");
    let lines = |s: &Sandbox| {
        let t = s.store().thread("dev").unwrap();
        t.snapshot().unwrap().all_lines().unwrap().len()
    };
    let ai = s.homes().repo;
    until("the committer to end", || !repo::committing(&ai).unwrap());
    let state = || {
        (
            git(&ai, &["rev-parse", "HEAD"]),
            git(&ai, &["for-each-ref"]),
            files(&ai),
        )
    };
    s.transcript("s-1", &talk(4, |k| format!("question {k}")));
    let before = state();

    let id = Project::find(&s.homes(), &s.repo()).unwrap().unwrap().id;
    let write = s
        .homes()
        .machine
        .join("projects")
        .join(&id)
        .join("threads/dev/write.lock");
    let writing = ai_tools::file::lock(&write).unwrap();
    let session = |mut c: Command| {
        c.env("CLAUDE_CODE_SESSION_ID", "s-1");
        c
    };
    let mut inside = s.cmd(&s.repo());
    inside.arg("view");
    let mut named = s.cmd(&s.repo());
    named.args(["view", "dev"]);
    let mut whole = s.bin(&s.repo());
    whole.args(["view", "--whole"]);
    for (what, c) in [
        ("ai thread view in the session", session(inside)),
        ("ai thread view dev outside it", named),
        ("ai view in the session", session(whole)),
    ] {
        let o = ends(c, what);
        assert_eq!(code(&o), 0, "{what}: {}", stderr(&o));
        assert_eq!(
            stdout(&o).contains("\n# Threads\n"),
            what.starts_with("ai view"),
            "only ai view lists the project's threads"
        );
        let turns: Vec<String> = section(&stdout(&o), "Turns")
            .into_iter()
            .take_while(|l| !l.is_empty())
            .collect();
        assert_eq!(
            turns,
            [
                "0.0|user: question 0",
                "0.1|(not summarised yet)",
                "1.0|user: question 1",
                "1.1|ai: reply 1",
            ],
            "{what} shows the turns synced, not the two the session has had since"
        );
        assert!(
            state() == before,
            "{what} leaves ~/ai as it was: its files, HEAD and refs"
        );
    }
    drop(writing);

    synced(s.ai_in("s-1", &["sync"]));
    let synced = stdout(&s.ai_in("s-1", &["view"]));
    assert_eq!(
        section(&synced, "Turns")[4..],
        [
            "2.0|user: question 2",
            "2.1|(not summarised yet)",
            "3.0|user: question 3",
            "3.1|ai: reply 3",
        ],
        "a sync brings the session's new turns: {synced}"
    );
    assert_eq!(lines(&s), 0, "view writes no line");

    let o = s.hook(event("Fold", "s-1"));
    assert_eq!(
        lines(&s),
        3,
        "a fold writes the lines its view needs: the recent turns' work lines"
    );
    let view = view_of(&o, "Fold", "dev");
    assert!(
        !section(&view, "Turns")
            .iter()
            .any(|l| l.contains("not summarised yet")),
        "{view}"
    );
}

#[test]
fn ai_view_prints_the_whole_memory_then_a_thread() {
    let s = Sandbox::new();
    let memory = |args: &[&str]| s.top(None, &[&["memory"][..], args].concat());
    assert_eq!(code(&s.top(None, &["init"])), 0);
    for k in 0..80 {
        let note = format!("note {k} {}", "n".repeat(260));
        assert_eq!(code(&memory(&["note", &note])), 0);
    }

    let alone = s.top(None, &["view", "--whole"]);
    assert_eq!((code(&alone), stderr(&alone).as_str()), (0, ""));
    let alone = stdout(&alone);
    assert!(alone.starts_with("# Memory\n\n"), "{alone}");
    assert!(alone.contains("\n0|note 0 n") && alone.contains("\n79|note 79 n"));
    assert!(!alone.contains("\nPart "), "{alone}");
    assert!(
        alone.ends_with("\nYou are awake.\n"),
        "with no thread, only the memory: {alone}"
    );
    assert_eq!(
        paged(&s, None, &["view"]),
        alone,
        "an agent reads it in parts"
    );

    s.transcript("s-1", &talk(2, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let both = stdout(&s.top(Some("s-1"), &["view", "--whole"]));
    let (mem, thread) = both.split_once("\n# Thread `dev`\n").expect(&both);
    assert_eq!(
        format!("{mem}You are awake.\n"),
        alone,
        "the memory's closing line moves after the thread"
    );
    assert!(
        thread.contains("|user: question 1") && thread.ends_with("\n\nYou are awake.\n"),
        "{thread}"
    );
    let first = stdout(&s.top(Some("s-1"), &["view"]));
    assert!(
        first.starts_with("ai view dev, part 1 of 2.\n# Memory\n"),
        "{first}"
    );
    assert!(
        Regex::new(r"\nNext: ai page \d+:2\n$")
            .unwrap()
            .is_match(&first),
        "{first}"
    );
    assert_eq!(paged(&s, Some("s-1"), &["view"]), both);
    let named = stdout(&s.top(None, &["view", "dev", "--whole"]));
    assert_eq!(
        stdout(&s.top(None, &["view", "--whole"])),
        named,
        "outside a session, the repository's only thread"
    );
    let (mem, other) = named.split_once("\n# Thread `dev`\n").expect(&named);
    assert_eq!(
        format!("{mem}You are awake.\n"),
        alone,
        "a view of a thread from elsewhere has the whole memory too"
    );
    assert_eq!(head_and_turns(other).1, head_and_turns(thread).1);
    assert_eq!(
        stdout(&s.top(Some("s-2"), &["view", "--whole"])),
        alone,
        "a session attached to none reads no thread unless named"
    );
    assert_eq!(
        stdout(&s.top(Some("s-2"), &["view", "dev", "--whole"])),
        named
    );

    s.transcript("s-3", &talk(3, |k| format!("other {k}")));
    ok(
        s.ai_in("s-3", &["new", "other"]),
        "Created thread other. Start it: ai thread resume other\n",
    );
    ok(s.ai_in("s-3", &["attach", "other"]), "Attached to other.\n");
    fails(
        s.top(None, &["view"]),
        "Name a thread: ai view <name>. This project's threads, newest first:\n  other  3 turns  2026-10-14 10:00\n  dev    2 turns  2026-10-14 10:00\n",
    );

    let usage = fs::read_to_string(s.root.join("home/.ai/memory/usage.jsonl")).unwrap();
    assert_eq!(
        usage
            .lines()
            .filter(|l| l.contains(r#""cmd":"view","args":["--whole"]"#))
            .count(),
        9,
        "each ai view reads the memory once, after its thread is known: {usage}"
    );
}

#[test]
fn ai_view_lists_the_projects_threads_when_there_are_several() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    s.transcript("s-1", &talk(2, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let view = |session: Option<&str>, args: &[&str]| {
        let o = s.top(session, &[&["view", "--whole"][..], args].concat());
        assert_eq!((code(&o), stderr(&o).as_str()), (0, ""), "{args:?}");
        stdout(&o)
    };
    let alone = view(Some("s-1"), &[]);
    assert!(
        !alone.contains("# Threads"),
        "no list with one thread: {alone}"
    );

    let later = talk(3, |k| format!("other {k}")).replace("T10:", "T11:");
    s.transcript("s-2", &later);
    ok(
        s.ai_in("s-2", &["new", "coding-2"]),
        "Created thread coding-2. Start it: ai thread resume coding-2\n",
    );
    ok(
        s.ai_in("s-2", &["attach", "coding-2"]),
        "Attached to coding-2.\n",
    );
    ok(
        s.ai(&["new", "empty"]),
        "Created thread empty. Start it: ai thread resume empty\n",
    );

    let both = view(Some("s-1"), &[]);
    let (memory, rest) = both.split_once("\n# Threads\n").expect(&both);
    let (threads, thread) = rest.split_once("\n# Thread `dev`\n").expect(rest);
    assert_eq!(
        format!("{memory}\n# Thread `dev`\n{thread}"),
        alone,
        "the list comes between the memory and the thread, and changes neither"
    );
    insta::assert_snapshot!(format!("# Threads\n{threads}"));

    let other = view(Some("s-2"), &[]);
    assert!(
        other.contains("You are in `coding-2`,\nthe line marked `*`. ")
            && other.contains("\n* coding-2  2026-10-14 11:00  3 turns\n")
            && other.contains("\n  dev       2026-10-14 10:00  2 turns\n"),
        "each session's view marks its own thread: {other}"
    );
    assert_eq!(view(Some("s-2"), &["coding-2"]), other, "named or not");
    let list = |view: &str| {
        let (_, rest) = view.split_once("\n# Threads\n").expect(view);
        let (threads, _) = rest.split_once("\n# Thread `coding-2`\n").expect(rest);
        threads.to_string()
    };
    assert_eq!(
        list(&view(Some("s-1"), &["coding-2"])),
        threads,
        "a view of another thread marks the session's own"
    );
    let unmarked = list(&view(None, &["coding-2"]));
    insta::assert_snapshot!(
        "threads_to_a_reader_in_none",
        format!("# Threads\n{unmarked}")
    );
    assert_eq!(list(&view(Some("s-3"), &["coding-2"])), unmarked);
    let thread_view = stdout(&s.ai_in("s-1", &["view"]));
    assert!(
        !thread_view.contains("# Threads"),
        "ai thread view has no list: {thread_view}"
    );
}

#[test]
fn ai_view_lists_each_threads_description_after_its_turns() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    s.transcript("s-1", &talk(2, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    s.transcript(
        "s-2",
        &talk(3, |k| format!("other {k}")).replace("T10:", "T11:"),
    );
    ok(
        s.ai_in("s-2", &["new", "coding-2"]),
        "Created thread coding-2. Start it: ai thread resume coding-2\n",
    );
    ok(
        s.ai_in("s-2", &["attach", "coding-2"]),
        "Attached to coding-2.\n",
    );
    let toml = s.repo().join("ai.toml");
    let project = fs::read_to_string(&toml).unwrap();
    fs::write(
        &toml,
        format!(
            "{project}\n[threads.dev]\ndescription = \"Owns the source: structure, refactors, fixes.\"\n\n[threads.gone]\ndescription = \"No such thread.\"\n"
        ),
    )
    .unwrap();

    let o = s.top(Some("s-1"), &["view", "--whole"]);
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
    let view = stdout(&o);
    let (_, rest) = view.split_once("\n# Threads\n").expect(&view);
    let (threads, _) = rest.split_once("\n# Thread `dev`\n").expect(rest);
    assert!(
        !threads.contains(" \n"),
        "no line ends in spaces: {threads:?}"
    );
    insta::assert_snapshot!(format!("# Threads\n{threads}"));
}

/// `ai view`, run in this process, whose own homes are the user's.
#[derive(Parser)]
struct ViewCli {
    #[command(flatten)]
    view: view::Cli,
}

#[test]
fn ai_view_reads_the_thread_in_the_homes_it_is_given() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    s.transcript("s-1", &talk(2, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");

    let cli =
        ViewCli::parse_from(["view", "--whole", "--harness", "claude", "--session", "s-1"]).view;
    let mut out = Vec::new();
    let exit = cli
        .run(&Site(s.homes()), &s.repo(), &mut out, false, Who::default)
        .unwrap();
    assert_eq!(exit, ExitCode::SUCCESS);
    let out = String::from_utf8(out).unwrap();
    let (_, thread) = out.split_once("\n# Thread `dev`\n").expect(&out);
    assert!(thread.contains("|user: question 1"), "{thread}");
    assert_eq!(
        out,
        stdout(&s.top(Some("s-1"), &["view", "--whole"])),
        "as ai view prints it with these homes for the user's"
    );
}

/// The output of `args` run as `ai` in `session`, then of each `ai page` its parts name: the
/// parts joined, without their headers and `Next` lines.
fn paged(s: &Sandbox, session: Option<&str>, args: &[&str]) -> String {
    let header = Regex::new(r"^.*, part \d+ of \d+[.,].*\n").unwrap();
    let mut out = String::new();
    let mut o = s.top(session, args);
    loop {
        assert_eq!(code(&o), 0, "{}", stderr(&o));
        let text = stdout(&o);
        let Some(h) = header.find(&text) else {
            return out + &text;
        };
        let body = &text[h.end()..];
        let Some((body, next)) = body.rsplit_once("Next: ai page ") else {
            return out + body;
        };
        out += body;
        o = s.top(None, &["page", next.trim_end()]);
    }
}

#[test]
fn zoom_opens_lines_and_items() {
    let s = Sandbox::new();
    let mut text = talk(4, |k| format!("question {k}"));
    let long = json!({
        "type": "user", "uuid": "u4", "parentUuid": "a3",
        "timestamp": "2026-10-14T11:00:00.000Z", "origin": {"kind": "human"},
        "message": {"role": "user", "content": "paste ".repeat(5_000)},
    });
    text += &format!("{long}\n");
    s.transcript("s-1", &text);
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    s.line("dev", 1, 1, "first");
    s.line("dev", 1, 3, "second");
    s.line("dev", 2, 3, "first two");
    ok(s.ai_in("s-1", &["zoom", "0+2"]), "0|first\n1|second\n");
    ok(s.ai(&["zoom", "-t", "dev", "0+2"]), "0|first\n1|second\n");
    ok(
        s.ai_in("s-1", &["zoom", "0+4"]),
        "0|first\n1|second\n2|(not summarised yet)\n3|(not summarised yet)\n",
    );
    ok(
        s.ai_in("s-1", &["zoom", "1+3"]),
        "1|second\n2+2|(not summarised yet)\n",
    );
    ok(
        s.ai_in("s-1", &["zoom", "2"]),
        "2.0|user: question 2\n2.1|ai: reply 2\n",
    );
    ok(
        s.ai_in("s-1", &["zoom", "2", "--tool-output"]),
        "2.0|user: question 2\n2.1|ai: reply 2\n",
    );
    ok(s.ai_in("s-1", &["zoom", "2.1"]), "2.1|ai: reply 2\n");
    let both = |args: &[&str], command: &str| -> String {
        let out = stdout(&s.ai_in("s-1", args));
        let body = out
            .strip_prefix(&format!("{command}, part 1 of 2.\n"))
            .expect(&out);
        let (body, next) = body.split_once("\nNext: ai page ").expect(&out);
        let rest = stdout(&s.top(None, &["page", next.trim_end()]));
        let rest = rest
            .strip_prefix(&format!("{command}, part 2 of 2.\n"))
            .expect(&rest);
        format!("{body}{rest}")
    };
    assert_eq!(
        both(&["zoom", "4.0"], "ai thread zoom -t dev 4.0"),
        format!("4.0|user: {}\n", "paste ".repeat(5_000).trim_end())
    );
    both(
        &["zoom", "4", "--tool-output"],
        "ai thread zoom -t dev 4 --tool-output",
    );
    for (id, err) in [
        (
            "x",
            "'x' is not an id. Ids look like 12 (a turn), 8+4 (turns 8 to 11) or 12.3 (an item).\n",
        ),
        ("0+8", "This branch has no 0+8.\n"),
        ("5", "This branch has no 5.\n"),
        ("2.2", "This branch has no 2.2.\n"),
    ] {
        fails(s.ai_in("s-1", &["zoom", id]), err);
    }
}

#[test]
fn grep_pages_the_newest_matches_first() {
    let s = Sandbox::new();
    s.transcript(
        "s-1",
        &talk(300, |k| format!("question {k} {}", "w".repeat(100))),
    );
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    ok(
        s.ai_in("s-1", &["grep", "reply 7$"]),
        "7.1|ai: reply 7\n1 match.\n",
    );
    ok(
        s.ai(&["grep", "-t", "dev", "reply 7$"]),
        "7.1|ai: reply 7\n1 match.\n",
    );
    let none = s.ai_in("s-1", &["grep", "nothing"]);
    assert_eq!((code(&none), stdout(&none).as_str()), (1, "No match.\n"));
    let mut seen = Vec::new();
    let mut out = stdout(&s.ai_in("s-1", &["grep", "Question", "-i"]));
    let header = Regex::new(
        r"^ai thread grep -t dev 'Question' -i, part (\d+) of (\d+), newest first: (\d+) of 300 matches\.$",
    )
    .unwrap();
    let (mut k, mut view) = (0, String::new());
    loop {
        k += 1;
        let (head, body, next) = part(&out);
        let page: Vec<&str> = body.lines().collect();
        assert!(body.len() < 20_000);
        seen.extend(
            page.iter()
                .map(|l| l.split('|').next().unwrap().to_string()),
        );
        let caps = header.captures(head).expect(head);
        assert_eq!(
            (&caps[1], &caps[3]),
            (k.to_string().as_str(), page.len().to_string().as_str())
        );
        let Some(next) = next else {
            assert_eq!(&caps[2], k.to_string());
            break;
        };
        let (v, p) = next.split_once(':').unwrap();
        assert_eq!(p, (k + 1).to_string());
        view = v.to_string();
        out = stdout(&s.top(None, &["page", next]));
    }
    assert!(k > 1);
    let want: Vec<String> = (0..300).rev().map(|k| format!("{k}.0")).collect();
    assert_eq!(seen, want, "every match once, newest first");
    fails(
        s.top(None, &["page", &format!("{view}:{}", k + 1)]),
        &format!("View {view} has no part {}: it has {k}.\n", k + 1),
    );
}

#[test]
fn grep_counts_limits_and_shows_neighbours_as_grep_does() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(5, |k| format!("question {k}")));
    stdout(&s.ai_in("s-1", &["new", "dev"]));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let q = |k| format!("{k}.0|user: question {k}\n");
    let r = |k| format!("{k}.1|ai: reply {k}\n");
    ok(s.ai_in("s-1", &["grep", "-c", "question"]), "5 matches.\n");
    ok(
        s.ai_in("s-1", &["grep", "-c", "-m", "2", "question"]),
        "2 matches.\n",
    );
    ok(
        s.ai_in("s-1", &["grep", "-m", "2", "question"]),
        &format!("{}{}Newest 2 of 5 matches.\n", q(4), q(3)),
    );
    ok(
        s.ai_in("s-1", &["grep", "-A", "1", "question 2$"]),
        &format!("{}{}1 match.\n", q(2), r(2)),
    );
    ok(
        s.ai_in("s-1", &["grep", "-B", "1", "question 2$"]),
        &format!("{}{}1 match.\n", r(1), q(2)),
    );
    ok(
        s.ai_in("s-1", &["grep", "-A", "1", r"question [13]$"]),
        &format!("{}{}--\n{}{}2 matches.\n", q(3), r(3), q(1), r(1)),
    );
    // Neighbours that meet read as one passage, in order.
    ok(
        s.ai_in("s-1", &["grep", "-C", "1", r"question [23]$"]),
        &format!("{}{}{}{}{}2 matches.\n", r(1), q(2), r(2), q(3), r(3)),
    );
}

#[test]
fn grep_searches_each_thread_named() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(2, |k| format!("dev asks {k}")));
    s.transcript("s-2", &talk(2, |k| format!("ops asks {k}")));
    let long = |who: &'static str| move |k| format!("{who} says {k} {}", "w".repeat(100));
    s.transcript("s-3", &talk(150, long("one")));
    s.transcript("s-4", &talk(150, long("two")));
    for (session, name) in [
        ("s-1", "dev"),
        ("s-2", "ops"),
        ("s-3", "one"),
        ("s-4", "two"),
    ] {
        stdout(&s.ai_in(session, &["new", name]));
        ok(
            s.ai_in(session, &["attach", name]),
            &format!("Attached to {name}.\n"),
        );
    }
    ok(
        s.ai(&["grep", "-t", "ops", "-t", "dev", "asks 1"]),
        "ops 1.0|user: ops asks 1\ndev 1.0|user: dev asks 1\n2 matches.\n",
    );
    ok(
        s.ai(&["grep", "-t", "dev", "-t", "dev", "asks 1"]),
        "1.0|user: dev asks 1\n1 match.\n",
    );
    ok(
        s.ai(&["grep", "-c", "-t", "ops", "-t", "dev", "asks"]),
        "ops: 2 matches.\ndev: 2 matches.\n",
    );
    ok(
        s.ai(&["grep", "-m", "1", "-t", "ops", "-t", "dev", "asks"]),
        "ops 1.0|user: ops asks 1\ndev 1.0|user: dev asks 1\nNewest 2 of 4 matches.\n",
    );
    fails_with(
        s.ai(&["grep", "-t", "dev", "-t", "qa", "asks"]),
        2,
        "No thread qa in this project. Create it: ai thread new qa\n",
    );
    let mut out = stdout(&s.ai(&["grep", "-t", "one", "-t", "two", "says"]));
    let mut seen = Vec::new();
    let mut parts = 0;
    for k in 1.. {
        parts = k;
        let (header, body, next) = part(&out);
        let want = format!("ai thread grep -t one -t two 'says', part {k} of ");
        assert!(header.starts_with(&want), "{header}");
        seen.extend(
            body.lines()
                .map(|l| l.split('|').next().unwrap().to_string()),
        );
        let Some(next) = next else {
            break;
        };
        out = stdout(&s.top(None, &["page", next]));
    }
    let want: Vec<String> = ["one", "two"]
        .iter()
        .flat_map(|a| (0..150).rev().map(move |k| format!("{a} {k}.0")))
        .collect();
    assert!(parts > 1);
    assert_eq!(
        seen, want,
        "every match once, thread by thread, newest first in each"
    );
}

#[test]
fn resuming_a_new_thread_binds_a_new_session_and_starts_claude() {
    let s = Sandbox::new();
    fails(
        s.ai(&["resume", "dev"]),
        "No thread dev in this project. Create it: ai thread new dev\n",
    );
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai(&["resume", "dev", "--", "--model", "haiku"]), "");
    let argv = s.argv();
    assert_eq!(argv[0], "--session-id");
    assert_eq!(argv[2..], ["--name=repo.dev", "--model", "haiku"]);
    assert_eq!(s.claude_dir(), s.repo());
    let id = &argv[1];
    assert_eq!(id.len(), 36);
    let t = s.store().thread("dev").unwrap();
    let b = t
        .snapshot()
        .unwrap()
        .binding("claude", id)
        .unwrap()
        .unwrap();
    assert!(b.is_attached());
    let want = s.project(&s.repo()).join(format!("{id}.jsonl"));
    let from_home = want.strip_prefix(s.root.join("claude")).unwrap();
    assert!(
        b.transcript
            .as_deref()
            .is_some_and(|p| p.ends_with(from_home)),
        "the transcript is recorded from Claude Code's home, as {from_home:?}: {:?}",
        b.transcript
    );
    assert_eq!((b.graft, b.tip), (None, None));
    on_thread(s.hook(started(id, "startup")), "SessionStart", "dev");
    ok(s.ai_in(id, &["view"]), "Thread dev holds nothing yet.\n");

    fs::create_dir_all(want.parent().unwrap()).unwrap();
    fs::write(&want, fixture("plain.jsonl")).unwrap();
    no_thread(s.hook(event("Stop", "other")));
    synced(s.ai_in(id, &["sync"]));
    fs::remove_file(&want).unwrap();
    let o = s.ai(&["resume", "dev"]);
    assert_eq!(
        (code(&o), stderr(&o)),
        (
            1,
            format!(
                "Cannot resume dev: {}, a file of session {id}, is gone; the thread read {} of \
                 it.\nIt can't be put back: there is no backup to bring it back from: `ai backup \
                 run` makes one.\nStart a new session instead: ai thread resume dev --new\n",
                want.display(),
                human(fixture("plain.jsonl").len() as u64)
            )
        )
    );
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
    ok(s.ai(&["resume", "dev", "--new"]), "");
    let second = &s.argv()[1];
    assert_ne!(second, id);
    let b = t
        .snapshot()
        .unwrap()
        .binding("claude", second)
        .unwrap()
        .unwrap();
    assert_eq!(
        b.graft,
        Some(3),
        "a new session hangs on the thread's newest item"
    );
    let seed = view_of(&s.hook(started(second, "startup")), "SessionStart", "dev");
    assert!(seed.starts_with("# Thread `dev`"), "{seed}");
    assert!(
        section(&seed, "Turns")
            .last()
            .is_some_and(|l| l.starts_with("1.1|")),
        "a new session's view ends at its graft, the previous session's ended turn: {seed}"
    );

    let o = s.ai(&["resume", "a b"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).contains("is not a thread name"));
}

#[test]
fn resume_continues_the_newest_session_in_its_directory_or_starts_one() {
    let s = Sandbox::new();
    fails(
        s.ai(&["resume", "dev"]),
        "No thread dev in this project. Create it: ai thread new dev\n",
    );
    s.transcript("s-1", &ran_in(&fixture("plain.jsonl"), &s.repo()));
    let newest = s.transcript("s-2", &ran_in(&talk(1, |_| "later".into()), &s.repo()));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_in("s-2", &["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_in("s-2", &["detach"]), "Detached from dev.\n");

    ok(s.ai(&["resume", "dev", "--", "--model", "haiku"]), "");
    assert_eq!(
        s.argv(),
        ["--resume", "s-2", "--name=repo.dev", "--model", "haiku"]
    );
    assert_eq!(s.claude_dir(), s.repo());
    let t = s.store().thread("dev").unwrap();
    let b = t
        .snapshot()
        .unwrap()
        .binding("claude", "s-2")
        .unwrap()
        .unwrap();
    assert!(b.is_attached(), "resuming re-attaches it");

    let sub = s.repo().join("sub");
    fs::create_dir(&sub).unwrap();
    let o = s.cmd(&sub).args(["resume", "dev"]).output().unwrap();
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
    assert_eq!(s.argv(), ["--resume", "s-2", "--name=repo.dev"]);
    assert_eq!(
        s.claude_dir(),
        s.repo(),
        "resumed where the session ran, from a subdirectory"
    );

    let new = "Start a new session instead: ai thread resume dev --new\n";
    let no_backup = "It can't be put back: there is no backup to bring it back from: `ai backup run` \
                     makes one.\n";
    let read = fs::metadata(&newest).unwrap().len();
    let away = s.root.join("out");
    let shorter = ran_in(&talk(1, |_| "later".into()), &away);
    fs::write(&newest, &shorter).unwrap();
    fails(
        s.ai(&["resume", "dev"]),
        &format!(
            "Cannot resume dev: {}, a file of session s-2, holds {} of the {} the thread \
             read.\n{no_backup}{new}",
            newest.display(),
            human(shorter.len() as u64),
            human(read)
        ),
    );
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );

    fs::remove_file(&newest).unwrap();
    fails(
        s.ai(&["resume", "dev"]),
        &format!(
            "Cannot resume dev: {}, a file of session s-2, is gone; the thread read {} of \
             it.\n{no_backup}{new}",
            newest.display(),
            human(read)
        ),
    );

    s.transcript("s-3", &ran_in(&talk(2, |k| format!("away {k}")), &away));
    ok(s.ai_in("s-3", &["attach", "dev"]), "Attached to dev.\n");
    let o = s.cmd(&sub).args(["resume", "dev"]).output().unwrap();
    assert_eq!(
        (code(&o), stdout(&o).as_str(), stderr(&o)),
        (
            0,
            "",
            format!(
                "Session s-3 ran in {}; resuming it in {}.\n",
                away.display(),
                sub.display()
            )
        )
    );
    assert_eq!(s.argv(), ["--resume", "s-3", "--name=repo.dev"]);
    assert_eq!(
        s.claude_dir(),
        sub,
        "a session that ran outside the project resumes where a new one would start"
    );

    ok(
        s.ai(&["resume", "dev", "--new", "--", "--model", "haiku"]),
        "",
    );
    let argv = s.argv();
    assert_eq!(argv[0], "--session-id");
    assert_eq!(argv[2..], ["--name=repo.dev", "--model", "haiku"]);
    let b = t
        .snapshot()
        .unwrap()
        .binding("claude", &argv[1])
        .unwrap()
        .unwrap();
    assert!(b.is_attached() && b.graft.is_some());
}

/// Resuming a session that runs would start a second Claude Code on it.
#[test]
fn resume_refuses_while_the_newest_session_runs_and_new_starts_another() {
    let s = Sandbox::new();
    s.transcript("s-1", &ran_in(&fixture("plain.jsonl"), &s.repo()));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_in("s-1", &["detach"]), "Detached from dev.\n");
    let ai = s.homes().repo;
    let before = git(&ai, &["log", "--format=%H"]);
    let attached = || {
        let t = s.store().thread("dev").unwrap();
        let b = t.snapshot().unwrap().binding("claude", "s-1").unwrap();
        b.unwrap().is_attached()
    };
    let agents = s.root.join("out/agents.json");
    let argv = s.root.join("out/argv");
    let runs = r#"[{"cwd":"/r","kind":"interactive","startedAt":1,"pid":1,"status":"idle","sessionId":"s-1","name":"repo.dev"}]"#;

    fs::create_dir_all(s.root.join("out")).unwrap();
    fs::write(&agents, runs).unwrap();
    fails(
        s.ai(&["resume", "dev"]),
        &format!(
            "Cannot resume dev: session claude s-1 (repo.dev) is running in {}. Go to it, or \
             end it, then try again.\nStart a new session instead: ai thread resume dev --new\n",
            s.repo().display()
        ),
    );
    assert!(!argv.exists(), "Claude Code did not start");
    assert!(!attached(), "the session was not attached again");
    assert_eq!(git(&ai, &["log", "--format=%H"]), before);
    assert_eq!(git(&ai, &["status", "--porcelain"]), "");

    ok(s.ai(&["resume", "dev", "--new"]), "");
    assert_eq!(
        s.argv()[0],
        "--session-id",
        "a new session starts beside it"
    );

    fs::write(&agents, "[]").unwrap();
    ok(s.ai(&["resume", "dev"]), "");
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);
    assert!(attached());

    // A harness that fails to tell is taken as it was before ai asked.
    fs::write(&agents, runs).unwrap();
    fs::write(s.root.join("out/agents.fail"), "").unwrap();
    let o = s.ai(&["resume", "dev"]);
    assert_eq!(
        (code(&o), stderr(&o).as_str()),
        (
            0,
            "Cannot tell whether thread dev's sessions are running: claude agents --json \
             failed: boom. Resuming session s-1 anyway.\n"
        )
    );
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);
}

/// As a program runs it, with nobody there to read a warning.
#[test]
fn resume_continue_only_starts_no_new_session_and_none_that_may_run() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let argv = s.root.join("out/argv");
    fails(
        s.ai(&["resume", "dev", "--continue-only"]),
        "Thread dev has no claude session to continue. Start one: ai thread resume dev\n",
    );
    assert!(!argv.exists(), "no new session");

    s.transcript("s-1", &ran_in(&fixture("plain.jsonl"), &s.repo()));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    fs::write(s.root.join("out/agents.fail"), "").unwrap();
    fails(
        s.ai(&["resume", "dev", "--continue-only"]),
        "Cannot tell whether thread dev's sessions are running: claude agents --json failed: \
         boom.\n",
    );
    assert!(!argv.exists(), "it may run");

    fs::remove_file(s.root.join("out/agents.fail")).unwrap();
    ok(s.ai(&["resume", "dev", "--continue-only"]), "");
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);
}

#[test]
fn a_session_synced_with_a_transcript_path_that_names_no_file_still_resumes() {
    let s = Sandbox::new();
    let real = s.transcript("s-1", &ran_in(&fixture("plain.jsonl"), &s.repo()));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    // Resumed from a worktree, Claude Code names at the session's start the file the session
    // would have in the worktree's folder, while it goes on writing the one it ran in.
    let absent = s.project(&s.repo().join("worktree")).join("s-1.jsonl");
    on_thread(s.hook(at(event("Stop", "s-1"), &absent)), "Stop", "dev");
    assert!(real.is_file() && !absent.exists());

    ok(s.ai(&["resume", "dev"]), "");
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);
    assert_eq!(s.claude_dir(), s.repo());
}

/// Session s-1 of the subagent fixture, ran in the repository, with its subagent's transcript
/// and meta file, attached to thread dev; then its meta file rewritten longer and synced, and
/// rewritten back, as Claude Code does as the subagent's state changes. Returns the
/// transcript, what was written to it and the meta file.
fn meta_rewritten_shorter() -> (Sandbox, PathBuf, String, PathBuf) {
    const AGENT: &str = "a1b2c3d4e5f6a7b8c";
    let s = Sandbox::new();
    let text = ran_in(&fixture("subagent.jsonl"), &s.repo());
    let transcript = s.transcript("s-1", &text);
    let dir = transcript.with_extension("").join("subagents");
    fs::create_dir_all(&dir).unwrap();
    let sub = format!("subagent/subagents/agent-{AGENT}");
    fs::write(
        dir.join(format!("agent-{AGENT}.jsonl")),
        fixture(&format!("{sub}.jsonl")),
    )
    .unwrap();
    let meta = dir.join(format!("agent-{AGENT}.meta.json"));
    let first = fixture(&format!("{sub}.meta.json"));
    fs::write(&meta, &first).unwrap();
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    fs::write(&meta, first.replace('}', ",\"status\":\"running\"}")).unwrap();
    synced(s.ai_in("s-1", &["sync"]));
    fs::write(&meta, &first).unwrap();
    (s, transcript, text, meta)
}

#[test]
fn a_subagent_meta_file_claude_code_rewrote_shorter_never_stops_a_resume() {
    let (s, _, _, _) = meta_rewritten_shorter();
    ok(s.ai(&["resume", "dev"]), "");
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);

    let o = s.ai_in("s-1", &["list"]);
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
    let line = stdout(&o)
        .lines()
        .find(|l| l.contains("  s-1  "))
        .unwrap()
        .to_owned();
    assert!(line.ends_with("this session"), "{line}");
}

#[test]
fn a_damaged_transcript_beside_a_rewritten_meta_file_still_stops_a_resume() {
    let (s, transcript, text, meta) = meta_rewritten_shorter();
    let new = "Start a new session instead: ai thread resume dev --new\n";
    let no_backup = "It can't be put back: there is no backup to bring it back from: `ai backup run` \
                     makes one.\n";
    let cut: String = text.split_inclusive('\n').take(2).collect();
    fs::write(&transcript, &cut).unwrap();
    fails(
        s.ai(&["resume", "dev"]),
        &format!(
            "Cannot resume dev: {}, a file of session s-1, holds {} of the {} the thread \
             read.\n{no_backup}{new}",
            transcript.display(),
            human(cut.len() as u64),
            human(text.len() as u64)
        ),
    );

    // A meta file that is gone is no rewrite: as sync warns of it, resume refuses.
    fs::write(&transcript, &text).unwrap();
    let read = fs::metadata(&meta).unwrap().len() + ",\"status\":\"running\"".len() as u64;
    fs::remove_file(&meta).unwrap();
    fails(
        s.ai(&["resume", "dev"]),
        &format!(
            "Cannot resume dev: {}, a file of session s-1, is gone; the thread read {} of \
             it.\n{no_backup}{new}",
            meta.display(),
            human(read)
        ),
    );
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
}

#[test]
fn ai_resume_is_ai_thread_resume() {
    let s = Sandbox::new();
    let o = s.top(None, &["resume", "dev"]);
    assert_eq!(code(&o), 1);
    assert_eq!(
        stderr(&o),
        "No thread dev in this project. Create it: ai thread new dev\n"
    );
    s.transcript("s-1", &ran_in(&fixture("plain.jsonl"), &s.repo()));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_in("s-1", &["detach"]), "Detached from dev.\n");

    let o = s.top(None, &["resume", "dev", "--", "--model", "haiku"]);
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
    assert_eq!(
        s.argv(),
        ["--resume", "s-1", "--name=repo.dev", "--model", "haiku"]
    );
    assert_eq!(s.claude_dir(), s.repo());
}

#[test]
fn resume_without_a_name_resumes_the_default_thread() {
    let s = Sandbox::new();
    let started = |args: &[&str], thread: &str| {
        let o = s.top(None, args);
        assert_eq!((code(&o), stderr(&o).as_str()), (0, ""), "{args:?}");
        assert_eq!(s.argv()[2..], [format!("--name=repo.{thread}")], "{args:?}");
    };
    for args in [&["resume"][..], &["thread", "resume"]] {
        fails(
            s.top(None, args),
            "No thread main in this project. Create it: ai thread new main\n",
        );
    }
    ok(
        s.ai(&["new", "main"]),
        "Created thread main. Start it: ai thread resume main\n",
    );
    started(&["resume"], "main");
    started(&["thread", "resume"], "main");

    fs::write(
        s.root.join("home/.ai/ai.toml"),
        "[thread]\nsummarise-in-background = false\nharness = \"claude\"\ndefault = \"lead\"\n",
    )
    .unwrap();
    fails(
        s.top(None, &["resume"]),
        "No thread lead in this project. Create it: ai thread new lead\n",
    );
    ok(
        s.ai(&["new", "lead"]),
        "Created thread lead. Start it: ai thread resume lead\n",
    );
    started(&["resume"], "lead");

    let toml = s.repo().join("ai.toml");
    let project = fs::read_to_string(&toml).unwrap();
    fs::write(&toml, format!("{project}\n[thread]\ndefault = \"dev\"\n")).unwrap();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    started(&["thread", "resume"], "dev");
    started(&["resume", "main"], "main");
    started(&["thread", "resume", "lead"], "lead");

    fs::write(&toml, format!("{project}\n[thread]\ndefault = \"a b\"\n")).unwrap();
    for args in [&["resume"][..], &["thread", "resume"]] {
        let o = s.top(None, args);
        let err = stderr(&o);
        assert!(
            code(&o) == 1
                && err.starts_with(&format!(
                    "{}:5: thread.default: 'a b' is not a thread name",
                    toml.display()
                )),
            "{args:?}: {err}"
        );
    }
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
}

/// How `ai thread resume dev` refuses to start a Codex session, until it can: `from`, where Codex
/// came from, then the command that starts a Claude Code session instead, with `--new` when
/// `new`.
fn no_codex_start(from: &str, new: bool) -> String {
    let new = if new { " --new" } else { "" };
    format!(
        "{from}. ai thread cannot start codex sessions yet. Start a session in another harness: \
         ai thread resume dev{new} --harness claude\n"
    )
}

/// How `ai thread resume dev` refuses to continue dev's newest session, a Codex one, until it
/// can.
const NO_CODEX_RESUME: &str = "Thread dev's newest session is a codex one. ai thread cannot \
                               resume codex sessions yet. Start a new session from the thread's \
                               view: ai thread resume dev --harness claude\n";

/// A thread with no session to continue starts in the harness `--harness` names, else the one
/// `[thread] harness` names, the project's over the user's; with neither it is refused, naming
/// `ai init`. A session that was started and holds nothing yet is passed over, so the thread is
/// still one with none.
#[test]
fn a_threads_first_session_starts_in_the_harness_named_else_the_settings_else_none() {
    let s = Sandbox::new();
    let quiet = "[thread]\nsummarise-in-background = false\n";
    let user = s.root.join("home/.ai/ai.toml");
    let toml = s.repo().join("ai.toml");
    let project = fs::read_to_string(&toml).unwrap();
    let started = |args: &[&str]| {
        let o = s.ai(args);
        assert_eq!((code(&o), stderr(&o).as_str()), (0, ""), "{args:?}");
        assert_eq!(s.argv()[0], "--session-id", "{args:?}");
    };
    let refused = |args: &[&str], err: &str| {
        fails(s.ai(args), err);
        assert!(!s.root.join("out/argv").exists(), "{args:?} started none");
    };
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );

    fs::write(&user, quiet).unwrap();
    let unset = |new: &str| {
        format!(
            "Thread dev has no session to continue, and no ai.toml sets [thread] harness, the \
             harness a thread's first session starts in. Choose one with `ai init`, or name one: \
             ai thread resume dev{new} --harness claude\n"
        )
    };
    ok(
        s.ai(&["new", "lead"]),
        "Created thread lead. No ai.toml sets [thread] harness, the harness its first session \
         starts in: choose one with `ai init`, or start it now: ai thread resume lead --harness \
         claude\n",
    );
    let before = thread_files(&s.homes(), false);
    refused(&["resume", "dev"], &unset(""));
    refused(&["resume", "dev", "--new"], &unset(" --new"));
    assert_eq!(
        thread_files(&s.homes(), false),
        before,
        "a refused resume changes nothing"
    );
    fs::write(&user, format!("{quiet}harness = \"claude\"\n")).unwrap();

    started(&["resume", "dev"]);
    let flag = "--harness names codex";
    refused(
        &["resume", "dev", "--harness", "codex"],
        &no_codex_start(flag, false),
    );
    refused(
        &["resume", "dev", "--new", "--harness", "codex"],
        &no_codex_start(flag, true),
    );
    let t = s.store().thread("dev").unwrap();
    let bindings = t.snapshot().unwrap().bindings().unwrap();
    assert!(
        bindings.iter().all(|b| b.harness == "claude"),
        "a session that did not start is not attached: {bindings:?}"
    );
    let o = s.ai(&["resume", "dev", "--harness", "gemini"]);
    assert_eq!(code(&o), 2);
    assert!(
        stderr(&o).contains("'gemini' is not a harness ai knows: claude, codex or pi."),
        "{}",
        stderr(&o)
    );

    fs::write(&user, format!("{quiet}harness = \"codex\"\n")).unwrap();
    ok(
        s.ai(&["new", "other"]),
        "Created thread other. Start it: ai thread resume other --harness claude\n",
    );
    let setting =
        "Thread dev has no session to continue, and thread.harness in ai.toml names codex";
    refused(&["resume", "dev"], &no_codex_start(setting, false));
    refused(&["resume", "dev", "--new"], &no_codex_start(setting, true));
    started(&["resume", "dev", "--harness", "claude"]);

    fs::write(
        &toml,
        format!("{project}\n[thread]\nharness = \"claude\"\n"),
    )
    .unwrap();
    started(&["resume", "dev"]);

    // A name this ai knows no harness by stops the resume that would start a session in it,
    // and nothing else that reads `[thread]`.
    fs::write(
        &toml,
        format!("{project}\n[thread]\nharness = \"gemini\"\n"),
    )
    .unwrap();
    refused(
        &["resume", "dev"],
        &format!(
            "{}:5: thread.harness: 'gemini' is not a harness ai knows: claude, codex or pi.\n",
            toml.display()
        ),
    );
    started(&["resume", "dev", "--harness", "claude"]);
    ok(s.ai(&["view", "dev"]), "Thread dev holds nothing yet.\n");

    fs::write(&user, format!("{quiet}harness = \"gemini\"\n")).unwrap();
    fs::write(
        &toml,
        format!("{project}\n[thread]\nharness = \"claude\"\n"),
    )
    .unwrap();
    started(&["resume", "dev"]);
}

/// With no `--harness`, a thread goes on in the harness of its newest session, whichever that
/// is, and `--new` starts a session there whatever `[thread] harness` names. `--harness` with
/// another harness than the newest session's starts a new session there, and says so: an older
/// session of that harness is not continued.
#[test]
fn resume_goes_on_in_the_newest_sessions_harness_until_harness_names_another() {
    let s = Sandbox::new();
    s.transcript("s-1", &ran_in(&fixture("plain.jsonl"), &s.repo()));
    s.rollout(&codex_fixture("plain.jsonl"));
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_codex(&["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_codex(&["detach"]), "Detached from dev.\n");
    let t = s.store().thread("dev").unwrap();
    let binding = |harness: &str, session: &str| {
        let b = t.snapshot().unwrap().binding(harness, session).unwrap();
        b.unwrap()
    };
    let refused = |args: &[&str], err: &str| {
        fails(s.ai(args), err);
        assert!(!s.root.join("out/argv").exists(), "{args:?} started none");
    };

    // The Codex session is the newest, and ai cannot continue one yet: the refusal says whose
    // the session is, and the session stays detached.
    refused(&["resume", "dev"], NO_CODEX_RESUME);
    assert!(!binding("codex", CODEX_SESSION).is_attached());
    refused(&["resume", "dev", "--harness", "codex"], NO_CODEX_RESUME);
    let newest = "Thread dev's newest session is a codex one";
    refused(&["resume", "dev", "--new"], &no_codex_start(newest, true));

    let o = s.ai(&["resume", "dev", "--harness", "claude"]);
    assert_eq!(
        (code(&o), stdout(&o).as_str(), stderr(&o).as_str()),
        (
            0,
            "",
            "Thread dev's newest session is a codex one; starting a new claude session from the \
             thread's view.\n"
        )
    );
    let argv = s.argv();
    assert_eq!(
        (argv[0].as_str(), &argv[2..]),
        ("--session-id", &["--name=repo.dev".to_string()][..]),
        "a new session, not s-1 again"
    );
    let id = argv[1].as_str();
    assert_eq!(
        binding("claude", id).graft,
        binding("codex", CODEX_SESSION).tip,
        "the new session goes on from the thread's newest item"
    );

    // Once it holds a turn, the new session is the newest.
    s.transcript(id, &ran_in(&talk(1, |_| "on".into()), &s.repo()));
    synced(s.ai_in(id, &["sync"]));
    for args in [
        &["resume", "dev"][..],
        &["resume", "dev", "--harness", "claude"],
    ] {
        ok(s.ai(args), "");
        assert_eq!(s.argv(), ["--resume", id, "--name=repo.dev"], "{args:?}");
    }
    // A session that cannot start is refused before ai says it starts one.
    let flag = "--harness names codex";
    refused(
        &["resume", "dev", "--harness", "codex"],
        &no_codex_start(flag, false),
    );
    refused(
        &["resume", "dev", "--new", "--harness", "codex"],
        &no_codex_start(flag, true),
    );

    fs::write(
        s.root.join("home/.ai/ai.toml"),
        "[thread]\nsummarise-in-background = false\nharness = \"codex\"\n",
    )
    .unwrap();
    ok(s.ai(&["resume", "dev"]), "");
    assert_eq!(s.argv(), ["--resume", id, "--name=repo.dev"]);
    ok(s.ai(&["resume", "dev", "--new"]), "");
    assert_eq!(s.argv()[0], "--session-id");
}

/// A store may hold a session of a harness a later ai knows and this one does not. It is not
/// continued, and a new session starts only in a harness that `--harness` names.
#[test]
fn a_newest_session_of_a_harness_this_ai_does_not_know_is_not_continued() {
    let s = Sandbox::new();
    s.transcript("s-1", &ran_in(&fixture("plain.jsonl"), &s.repo()));
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    // The session, as an ai that knows a harness gemini would have recorded it.
    let thread = s.homes().repo.join("projects/repo/threads/dev");
    for file in ["sessions.jsonl", "attachments.jsonl", "items.jsonl"] {
        let ours = fs::read_to_string(thread.join(file)).unwrap();
        let theirs = ours.replace(r#""harness":"claude""#, r#""harness":"gemini""#);
        assert_ne!(ours, theirs, "{file}");
        fs::write(thread.join(file), theirs).unwrap();
    }

    for args in [&["resume", "dev"][..], &["resume", "dev", "--new"]] {
        fails(
            s.ai(args),
            "Thread dev's newest session is a gemini one, a harness this ai does not know. Start a \
             new session in one it can run: ai thread resume dev --harness claude\n",
        );
    }
    assert!(!s.root.join("out/argv").exists(), "nothing started");
    let o = s.ai(&["resume", "dev", "--harness", "claude"]);
    assert_eq!(
        (code(&o), stderr(&o).as_str()),
        (
            0,
            "Thread dev's newest session is a gemini one; starting a new claude session from the \
             thread's view.\n"
        )
    );
    assert_eq!(s.argv()[0], "--session-id");
}

/// A newest session of a harness ai cannot resume is refused before its files are looked at:
/// `--restore` puts nothing back, and a damaged or missing file gets the refusal, not advice
/// that ends in it.
#[test]
fn restore_puts_back_nothing_of_a_session_ai_cannot_resume() {
    let s = Sandbox::new();
    let config = s.root.join("home/.ai/ai.toml");
    let mut settings = fs::read_to_string(&config).unwrap();
    settings.push_str(&format!(
        "[backup]\nextra-folders = [\"{}\"]\n",
        s.codex_home().display()
    ));
    fs::write(&config, settings).unwrap();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let rollout = s.rollout(&codex_fixture("plain.jsonl"));
    ok(s.ai_codex(&["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_codex(&["detach"]), "Detached from dev.\n");
    let o = s.top(None, &["backup", "run"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));

    fs::write(&rollout, "damaged rollout\n").unwrap();
    for args in [&["resume", "dev"][..], &["resume", "dev", "--restore"]] {
        fails(s.ai(args), NO_CODEX_RESUME);
    }
    assert_eq!(fs::read_to_string(&rollout).unwrap(), "damaged rollout\n");
    let aside = PathBuf::from(format!("{}.damaged", rollout.display()));
    assert!(!aside.exists(), "nothing is set aside");
    fs::remove_file(&rollout).unwrap();
    fails(s.ai(&["resume", "dev", "--restore"]), NO_CODEX_RESUME);
    assert!(!rollout.exists(), "nothing is put back");
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
}

#[test]
fn a_session_is_named_by_its_threads_address() {
    let s = Sandbox::new();
    fails(
        s.ai(&["session-name", "dev"]),
        "No thread dev in this project. Create it: ai thread new dev\n",
    );
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai(&["session-name", "dev"]), "repo.dev\n");
    ok(s.ai(&["resume", "dev", "--", "--name", "mine"]), "");
    assert_eq!(
        s.argv()[2..],
        ["--name=repo.dev", "--name", "mine"],
        "the user's --name comes last, so Claude Code keeps it"
    );
    let o = s.ai(&["session-name", "a.b.c"]);
    assert_eq!(code(&o), 1);
    assert!(
        stderr(&o).contains("is not a thread name"),
        "{}",
        stderr(&o)
    );

    let dotted = s.root.join("quran.thayyil.net");
    fs::create_dir(&dotted).unwrap();
    fs::write(dotted.join("ai.toml"), "[project]\nname = \"quran\"\n").unwrap();
    s.init(&dotted);
    let at = |args: &[&str]| s.cmd(&dotted).args(args).output().unwrap();
    ok(
        at(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(at(&["session-name", "dev"]), "quran.dev\n");

    // An address of 200 characters fits, until the project's folder takes a longer name.
    let long = "l".repeat(195);
    ok(
        s.ai(&["new", &long]),
        &format!("Created thread {long}. Start it: ai thread resume {long}\n"),
    );
    ok(s.ai(&["session-name", &long]), &format!("repo.{long}\n"));
    let folder = s.homes().repo.join("projects/repo");
    let longer = s.homes().repo.join("projects/repo2");
    fs::rename(&folder, &longer).unwrap();
    let refused = format!(
        "Claude Code cuts a session's name at 200 characters, and this thread's sessions would \
         be named repo2.{long}, 201 characters: its address, <project>.<thread>, the name of the \
         project's folder in ~/ai, a dot, then the thread's. Give the thread, or the project's \
         folder, a shorter name.\n"
    );
    fails(s.ai(&["session-name", &long]), &refused);
    fails(s.ai(&["resume", &long]), &refused);
    assert!(!s.root.join("out/argv").exists(), "nothing started");
    let t = s.store().thread(&long).unwrap();
    assert!(
        t.snapshot().unwrap().bindings().unwrap().is_empty(),
        "no session was bound"
    );
    fs::rename(&longer, &folder).unwrap();

    let odd = s.homes().repo.join("projects/re po");
    fs::rename(&folder, &odd).unwrap();
    let refusal = stderr(&s.ai(&["session-name", "dev"]));
    assert!(
        refusal.starts_with(
            "The project's folder ~/ai/projects/re po has a name a thread's address can't begin \
             with: use letters, digits, '-' and '_'. Rename "
        ),
        "{refusal}"
    );
    fs::rename(&odd, s.homes().repo.join("projects/renamed")).unwrap();
    ok(s.ai(&["session-name", "dev"]), "renamed.dev\n");
}

/// The folders of `projects/` the last commit of `~/ai` holds.
fn committed_projects(s: &Sandbox) -> String {
    common::committed(&s.homes().repo);
    git(
        &s.homes().repo,
        &["ls-tree", "--name-only", "HEAD", "projects/"],
    )
}

/// A folder of a project that the last commit of `~/ai` holds and the disk does not may be another
/// computer's, fetched and not written yet, or away for a moment: `ai` commits the project's folder
/// that is there, and never the removal of the other.
#[test]
fn a_project_folder_missing_from_disk_stays_in_the_last_commit() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    assert_eq!(committed_projects(&s), "projects/repo\n");
    let projects = s.homes().repo.join("projects");
    fs::rename(projects.join("repo"), projects.join("renamed")).unwrap();
    ok(
        s.ai(&["new", "docs"]),
        "Created thread docs. Start it: ai thread resume docs\n",
    );
    assert_eq!(committed_projects(&s), "projects/renamed\nprojects/repo\n");
}

/// Runs the command that ends `refusal`, as the user would paste it into a shell.
fn paste(s: &Sandbox, refusal: &str) {
    let (_, command) = refusal.split_once("The command: ").expect(refusal);
    let mut c = common::isolated("sh", &s.root);
    for role in ["AUTHOR", "COMMITTER"] {
        c.env(format!("GIT_{role}_NAME"), "t")
            .env(format!("GIT_{role}_EMAIL"), "t@t");
    }
    let o = c.args(["-c", command]).output().unwrap();
    assert!(o.status.success(), "{command}\n{}", common::text(&o));
}

/// Writes `text` to `rel` in `~/ai`, making its directory.
fn put(s: &Sandbox, rel: &str, text: &str) {
    let p = s.homes().repo.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// The names of the project's threads on a second computer: with its own clone of `~/ai` and of the
/// project, in a directory `name`.
fn cloned_threads(s: &Sandbox, name: &str) -> Vec<String> {
    let home = s.root.join("second");
    let repo = home.join("work").join(name);
    fs::create_dir_all(&repo).unwrap();
    fs::copy(s.repo().join("ai.toml"), repo.join("ai.toml")).unwrap();
    git(&s.root, &["clone", "-q", "home/ai", "second/ai"]);
    let o = s
        .cmd(&repo)
        .arg("list")
        .env("HOME", &home)
        .env("AI_HOME", &home)
        .output()
        .unwrap();
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""), "{}", stdout(&o));
    let threads = Store::find_in(&Homes::at(&home), &repo).unwrap().unwrap();
    let threads = threads.threads().unwrap();
    threads.iter().map(|t| t.name().to_string()).collect()
}

/// Two folders that hold one project's id, with a thread `dev` each, made one as the refusal says:
/// every thread is the project's, there and in a second clone of `~/ai`, and nothing else that
/// waits in `~/ai` is committed. So whether both folders are committed, as when two computers made
/// one each, or one is a copy no commit holds.
#[test]
fn two_folders_of_a_project_are_made_one_as_the_refusal_says() {
    for committed in [true, false] {
        let s = Sandbox::new();
        ok(
            s.ai(&["new", "dev"]),
            "Created thread dev. Start it: ai thread resume dev\n",
        );
        put(&s, "projects/repo/threads/dev/items.jsonl", "");
        put(&s, "projects/repo/ai.toml", "[memory.view]\nlines = 9\n");
        for file in ["id", "format"] {
            let text = fs::read_to_string(s.homes().repo.join("projects/repo").join(file));
            put(&s, &format!("projects/copy/{file}"), &text.unwrap());
        }
        for thread in ["dev", "dev.pair", "docs"] {
            put(
                &s,
                &format!("projects/copy/threads/{thread}/items.jsonl"),
                "",
            );
        }
        put(&s, "projects/copy/ai.toml", "");
        common::committed(&s.homes().repo);
        let paths: &[&Path] = match committed {
            true => &[Path::new("projects")],
            false => &[Path::new("projects/repo")],
        };
        repo::commit_paths(&s.homes().repo, paths, "ai", "two").unwrap();
        put(&s, "projects/else/staged", "");
        git(&s.homes().repo, &["add", "projects/else/staged"]);
        put(&s, "projects/else/new", "");

        let id = Project::find(&s.homes(), &s.repo()).unwrap().unwrap().id;
        let refusal = stderr(&s.ai(&["list"]));
        let gone = if committed { "projects/copy " } else { "" };
        assert_eq!(
            refusal,
            format!(
                "2 folders of ~/ai/projects hold the id of this project ({id}, at {}): \
                 ~/ai/projects/copy, ~/ai/projects/repo. Make them one by hand, keeping \
                 ~/ai/projects/repo. First bring ~/ai up to date on every computer that shares \
                 it: a thread added there later to a folder you remove would not be found. Move \
                 the threads in the others' threads/ into the kept one's, renaming one whose \
                 name is taken, and its child threads with it (main to main-2, main.pair to \
                 main-2.pair). Copy what you need of the others' private settings, ai.toml, into \
                 the kept one's. Remove the others and commit with the command that ends this, \
                 then run `ai init` in each checkout of the project, which links its private \
                 settings there again. The command: git -C ~/ai add --all -- {gone}projects/repo \
                 && git -C ~/ai commit --no-verify -m 'Make the folders of project repo one' -- \
                 {gone}projects/repo\n",
                s.repo().display()
            )
        );

        let threads = |folder: &str| s.homes().repo.join("projects").join(folder).join("threads");
        for (from, to) in [
            ("dev", "dev-2"),
            ("dev.pair", "dev-2.pair"),
            ("docs", "docs"),
        ] {
            fs::rename(threads("copy").join(from), threads("repo").join(to)).unwrap();
        }
        fs::remove_dir_all(s.homes().repo.join("projects/copy")).unwrap();
        paste(&s, &refusal);
        let init = s.top(None, &["init"]);
        assert_eq!(code(&init), 0, "{}", common::text(&init));
        common::committed(&s.homes().repo);

        assert_eq!(committed_projects(&s), "projects/repo\n");
        assert_eq!(
            git(&s.homes().repo, &["status", "--porcelain"]),
            "A  projects/else/staged\n?? projects/else/new\n"
        );
        assert_eq!(
            git(&s.homes().repo, &["show", "HEAD:projects/repo/ai.toml"]),
            "[memory.view]\nlines = 9\n"
        );
        let all = ["dev", "dev-2", "dev-2.pair", "docs"];
        let here = s.store().threads().unwrap();
        assert_eq!(here.iter().map(|t| t.name()).collect::<Vec<_>>(), all);
        assert_eq!(cloned_threads(&s, "clone"), all);
    }
}

/// A project's folder whose name no address can begin with, renamed as the refusal says: a second
/// clone of `~/ai` gets the renamed folder alone, and nothing else that waits in `~/ai` is
/// committed. So whether the last commit holds the folder under that name or not.
#[test]
fn a_project_folder_no_address_can_name_is_renamed_as_the_refusal_says() {
    for committed in [true, false] {
        let s = Sandbox::new();
        let projects = s.homes().repo.join("projects");
        fs::rename(projects.join("repo"), projects.join("re po")).unwrap();
        fs::create_dir_all(projects.join("re-po")).unwrap();
        ok(
            s.ai(&["new", "dev"]),
            "Created thread dev. Start it: ai thread resume dev\n",
        );
        put(&s, "projects/re po/threads/dev/items.jsonl", "");
        common::committed(&s.homes().repo);
        if committed {
            let path = Path::new("projects/re po");
            repo::commit_paths(&s.homes().repo, &[path], "ai", "odd").unwrap();
        } else {
            git(&s.homes().repo, &["rm", "-r", "-q", "--cached", "."]);
            git(
                &s.homes().repo,
                &["commit", "-q", "--no-verify", "-m", "none"],
            );
        }
        put(&s, "projects/else/new", "");

        let refusal = stderr(&s.ai(&["session-name", "dev"]));
        let old = if committed { "'projects/re po' " } else { "" };
        assert_eq!(
            refusal,
            format!(
                "The project's folder ~/ai/projects/re po has a name a thread's address can't \
                 begin with: use letters, digits, '-' and '_'. Rename it by hand. First bring \
                 ~/ai up to date on every computer that shares it: a thread added there later \
                 under the old name would not be found. Then run the command that ends this, and \
                 `ai init` in each checkout of the project, which links its private settings \
                 there again; ai finds the folder by its id. The command: mv ~/ai/'projects/re \
                 po' ~/ai/projects/re-po-2 && git -C ~/ai add --all -- {old}projects/re-po-2 && \
                 git -C ~/ai commit --no-verify -m 'Rename project re po to re-po-2' -- \
                 {old}projects/re-po-2\n"
            )
        );
        paste(&s, &refusal);
        let init = s.top(None, &["init"]);
        assert_eq!(code(&init), 0, "{}", common::text(&init));
        ok(s.ai(&["session-name", "dev"]), "re-po-2.dev\n");

        assert_eq!(committed_projects(&s), "projects/re-po-2\n");
        assert_eq!(
            git(&s.homes().repo, &["status", "--porcelain", "projects"]),
            "?? projects/else/\n"
        );
        assert_eq!(cloned_threads(&s, "clone"), ["dev"]);
    }
}

/// A project's folder an earlier ai named with a dot: every command that reads its threads, from
/// a checkout, by an address or across `~/ai`, refuses it and says how to rename it, and once
/// renamed as it says, the threads are read again.
#[test]
fn a_project_folder_with_a_dot_is_refused_until_renamed() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let other = s.other();
    let ai = s.homes().repo;
    let dotted = ai.join("projects/re.po");
    fs::rename(ai.join("projects/repo"), &dotted).unwrap();
    git(&ai, &["add", "--all"]);
    git(
        &ai,
        &["commit", "-q", "--no-verify", "-m", "an earlier ai's name"],
    );
    let refused = "The project's folder ~/ai/projects/re.po has a name a thread's address can't \
                   begin with: use letters, digits, '-' and '_'. Rename it by hand. First bring \
                   ~/ai up to date on every computer that shares it: a thread added there later \
                   under the old name would not be found. Then run the command that ends this, and \
                   `ai init` in each checkout of the project, which links its private settings \
                   there again; ai finds the folder by its id. The command: mv \
                   ~/ai/projects/re.po ~/ai/projects/re-po && git -C ~/ai add --all -- \
                   projects/re.po projects/re-po && git -C ~/ai commit --no-verify -m 'Rename \
                   project re.po to re-po' -- projects/re.po projects/re-po\n";
    fails(s.ai(&["list"]), refused);
    fails(s.ai(&["new", "two"]), refused);
    fails(s.ai(&["session-name", "dev"]), refused);
    fails(s.ai(&["backup"]), refused);
    ok(
        s.cmd(&other).args(["new", "main"]).output().unwrap(),
        "Created thread main. Start it: ai thread resume main\n",
    );
    fails(
        s.cmd(&other)
            .args(["move", "other.main", "re.po"])
            .output()
            .unwrap(),
        refused,
    );
    fails(
        s.cmd(&other)
            .args(["move", "re.po.dev", "other"])
            .output()
            .unwrap(),
        refused,
    );
    assert!(dotted.join("threads/dev").is_dir(), "nothing moved");
    assert!(
        ai.join("projects/other/threads/main").is_dir(),
        "nothing moved"
    );

    fs::rename(&dotted, ai.join("projects/re-po")).unwrap();
    let paths = ["--", "projects/re.po", "projects/re-po"];
    git(&ai, &[&["add", "--all"][..], &paths].concat());
    let commit = [
        "commit",
        "-q",
        "--no-verify",
        "-m",
        "Rename project re.po to re-po",
    ];
    git(&ai, &[&commit[..], &paths].concat());
    ok(s.ai(&["session-name", "dev"]), "re-po.dev\n");
    assert_eq!(
        fs::read_link(s.repo().join("ai.local.toml")).unwrap(),
        ai.join("projects/repo/ai.toml"),
        "the link still names the folder as it was first named"
    );
    assert_eq!(code(&s.top(None, &["init"])), 0);
    assert_eq!(
        fs::read_link(s.repo().join("ai.local.toml")).unwrap(),
        ai.join("projects/re-po/ai.toml")
    );
    assert!(stdout(&s.ai(&["list"])).starts_with("dev  0 turns"));
    // The init set up the memory too, which a committer commits in the background.
    common::committed(&ai);
    assert_eq!(git(&ai, &["status", "--porcelain"]), "");
}

#[test]
fn a_mistake_in_any_threads_table_stops_the_commands_that_read_them_alone() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    s.transcript("s-1", &ran_in(&fixture("plain.jsonl"), &s.repo()));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let view = stdout(&s.ai_in("s-1", &["view"]));
    let toml = s.repo().join("ai.toml");
    let project = fs::read_to_string(&toml).unwrap();
    let text =
        format!("{project}\n[summariser]\nmodle = \"haiku\"\n\n[threads.qa]\nworktree = \"\"\n");
    fs::write(&toml, &text).unwrap();
    ok(s.ai_in("s-1", &["view"]), &view);
    synced(s.ai_in("s-1", &["sync"]));
    let alone = s.top(Some("s-1"), &["view", "--whole"]);
    assert_eq!(
        (code(&alone), stderr(&alone).as_str()),
        (0, ""),
        "with one thread, ai view lists none and reads no thread's table"
    );
    let line = text.lines().position(|l| l == "worktree = \"\"").unwrap() + 1;
    let says = format!(
        "{}:{line}: threads.qa.worktree: is empty: name a path, or leave the key out\n",
        toml.display()
    );
    fails(s.ai(&["resume", "dev"]), &says);
    fails(s.ai(&["list"]), &says);

    ok(
        s.ai(&["new", "other"]),
        "Created thread other. Start it: ai thread resume other\n",
    );
    fails(s.top(Some("s-1"), &["view", "--whole"]), &says);
    ok(s.ai_in("s-1", &["view"]), &view);
}

#[test]
fn a_thread_runs_in_its_worktree_with_its_instructions() {
    let s = Sandbox::new();
    let toml = s.repo().join("ai.toml");
    let project = fs::read_to_string(&toml).unwrap();
    fs::write(
        &toml,
        format!(
            "{project}\n[threads.dev]\ninstructions = \"agents/dev.md\"\nworktree = \"../dev-wt\"\n"
        ),
    )
    .unwrap();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );

    let given = s.repo().join("../dev-wt");
    fails(
        s.ai(&["resume", "dev"]),
        &format!(
            "Thread dev's worktree {0} does not exist. Create it: git worktree add {0}\n",
            given.display()
        ),
    );
    let wt = s.root.join("dev-wt");
    fs::create_dir(&wt).unwrap();
    let id = Project::find(&s.homes(), &s.repo()).unwrap().unwrap().id;
    let unshared = format!(
        "Thread dev's worktree {} does not share this project's threads: make it a checkout \
         of {}, holding an ai.toml with the id {id}.\n",
        wt.display(),
        s.repo().display()
    );
    fails(s.ai(&["resume", "dev"]), &unshared);
    fs::write(wt.join("ai.toml"), &project).unwrap();
    fails(
        s.ai(&["resume", "dev"]),
        &format!(
            "Cannot read thread dev's instructions: {}: No such file or directory.\n",
            s.repo().join("agents/dev.md").display()
        ),
    );
    assert!(
        !s.root.join("out/argv").exists(),
        "a clone holding the project's id shares its threads, and nothing started"
    );
    fs::remove_dir_all(&wt).unwrap();
    git(&s.repo(), &["init", "-q"]);
    git(&s.repo(), &["add", "."]);
    git(&s.repo(), &["commit", "-qm", "init"]);
    git(&s.repo(), &["worktree", "add", "-q", "../dev-wt"]);
    fails(
        s.ai(&["resume", "dev"]),
        &format!(
            "Cannot read thread dev's instructions: {}: No such file or directory.\n",
            s.repo().join("agents/dev.md").display()
        ),
    );
    assert!(!s.root.join("out/argv").exists(), "nothing started");

    fs::create_dir(s.repo().join("agents")).unwrap();
    fs::write(s.repo().join("agents/dev.md"), "Keep it short.").unwrap();
    let o = s.ai(&["resume", "dev", "--harness", "gemini"]);
    assert_eq!(code(&o), 2, "only claude is a harness yet");
    ok(
        s.ai(&[
            "resume",
            "dev",
            "--harness",
            "claude",
            "--",
            "--model",
            "haiku",
        ]),
        "",
    );
    let argv = s.argv();
    let session = argv[1].clone();
    assert_eq!(
        argv,
        [
            "--session-id",
            &session,
            "--name=repo.dev",
            "--append-system-prompt",
            "Keep it short.",
            "--model",
            "haiku"
        ],
        "a session in the worktree takes the project's name, not the worktree's"
    );
    assert_eq!(s.claude_dir(), wt);
    ok(
        s.cmd(&wt).args(["session-name", "dev"]).output().unwrap(),
        "repo.dev\n",
    );
    let t = s.store().thread("dev").unwrap();
    let b = t
        .snapshot()
        .unwrap()
        .binding("claude", &session)
        .unwrap()
        .unwrap();
    let transcript = s.project(&wt).join(format!("{session}.jsonl"));
    let from_home = transcript.strip_prefix(s.root.join("claude")).unwrap();
    assert!(
        b.transcript
            .as_deref()
            .is_some_and(|p| p.ends_with(from_home)),
        "Claude Code keeps the session under the worktree: {:?}",
        b.transcript
    );
    ok(
        s.ai_at(&wt, &session, &["view"]),
        "Thread dev holds nothing yet.\n",
    );

    fs::create_dir_all(transcript.parent().unwrap()).unwrap();
    fs::write(&transcript, ran_in(&fixture("plain.jsonl"), &wt)).unwrap();
    synced(s.ai_at(&wt, &session, &["sync"]));
    ok(s.ai(&["resume", "dev"]), "");
    assert_eq!(
        s.argv(),
        [
            "--resume",
            &session,
            "--name=repo.dev",
            "--append-system-prompt",
            "Keep it short."
        ]
    );
    assert_eq!(s.claude_dir(), wt);

    fs::write(
        s.repo().join("ai.local.toml"),
        "[threads.dev]\ninstructions = \"agents/mine.md\"\n",
    )
    .unwrap();
    fs::write(s.repo().join("agents/mine.md"), "Say why.").unwrap();
    ok(s.ai(&["resume", "dev"]), "");
    let argv = s.argv();
    assert_eq!(
        argv[..4],
        [
            "--resume",
            &session,
            "--name=repo.dev",
            "--append-system-prompt"
        ]
    );
    assert_eq!(
        argv[4..].join("\n"),
        "Keep it short.\n\nSay why.",
        "the project's instructions, then the local ones (argv is saved a line per argument)"
    );

    let away = s.root.join("out");
    s.transcript_in(&away, "s-away", &ran_in(&fixture("plain.jsonl"), &away));
    ok(s.ai_in("s-away", &["attach", "dev"]), "Attached to dev.\n");
    let o = s.ai(&["resume", "dev"]);
    assert_eq!(
        (code(&o), stdout(&o).as_str(), stderr(&o)),
        (
            0,
            "",
            format!(
                "Session s-away ran in {}; resuming it in {}.\n",
                away.display(),
                wt.display()
            )
        )
    );
    assert_eq!(s.argv()[..3], ["--resume", "s-away", "--name=repo.dev"]);
    assert_eq!(
        s.claude_dir(),
        wt,
        "a session that ran outside the project resumes in the thread's worktree"
    );
}

#[test]
fn threads_resolve_in_the_current_repository_only() {
    let s = Sandbox::new();
    let other = s.root.join("other");
    s.init(&other);
    s.transcript("s-1", &ran_in(&talk(2, |k| format!("here {k}")), &s.repo()));
    s.transcript_in(
        &other,
        "s-2",
        &ran_in(&talk(1, |k| format!("there {k}")), &other),
    );
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    ok(
        s.ai_at(&other, "s-2", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(
        s.ai_at(&other, "s-2", &["attach", "dev"]),
        "Attached to dev.\n",
    );
    let list = |dir: &Path| stdout(&s.cmd(dir).arg("list").output().unwrap());
    assert!(list(&s.repo()).contains("  s-1  ") && !list(&s.repo()).contains("s-2"));
    assert!(list(&other).contains("  s-2  ") && !list(&other).contains("s-1"));
    let here = stdout(&s.ai(&["zoom", "-t", "dev", "0.0"]));
    let there = stdout(
        &s.cmd(&other)
            .args(["zoom", "-t", "dev", "0.0"])
            .output()
            .unwrap(),
    );
    assert_eq!(
        (here.as_str(), there.as_str()),
        ("0.0|user: here 0\n", "0.0|user: there 0\n")
    );
    let o = s.cmd(&other).args(["resume", "dev"]).output().unwrap();
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
    assert_eq!(s.argv(), ["--resume", "s-2", "--name=other.dev"]);
    assert_eq!(s.claude_dir(), other);
}

#[test]
fn build_writes_rewrites_and_previews_the_lines() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(3, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    s.line("dev", 1, 1, "first, by hand");
    let fresh = "0|user: question 0 ai: reply 0\n";
    let o = s.ai_in("s-1", &["build", "--preview", "--model", "opus"]);
    let shown = stdout(&o);
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
    assert!(
        !shown.contains(fresh),
        "the line written by hand stays: {shown}"
    );
    assert!(
        shown.ends_with("Preview: 4 lines, 0 by the model; nothing stored.\n"),
        "{shown}"
    );
    let all = |s: &Sandbox| {
        let t = s.store().thread("dev").unwrap();
        t.snapshot().unwrap().all_lines().unwrap().len()
    };
    assert_eq!(all(&s), 1, "a preview stores nothing");
    let log = fs::read_to_string(s.store().thread("dev").unwrap().log_path()).unwrap();
    assert!(
        log.contains("preview{pid=") && log.contains("model=\"opus\""),
        "{log}"
    );

    build_ends(
        s.ai_in("s-1", &["build"]),
        "Built 4 lines: 0 by the model, 4 joined.\n",
    );
    ok(s.ai(&["build", "-t", "dev"]), "Nothing to write.\n");
    let o = s.ai_in("s-1", &["build", "--rebuild", "--preview"]);
    let shown = stdout(&o);
    assert!(
        shown.starts_with(&format!(
            "0.1|ai: reply 0\n  was: ai: reply 0\n{fresh}  was: first, by hand\n"
        )),
        "{shown}"
    );
    assert!(shown.ends_with("Preview: 5 lines, 0 by the model; nothing stored.\n"));
    build_ends(
        s.ai_in("s-1", &["build", "--rebuild"]),
        "Built 5 lines: 0 by the model, 5 joined. Dropped 5 lines first.\n",
    );
    let t = s.store().thread("dev").unwrap();
    let line = t
        .snapshot()
        .unwrap()
        .line(Key { level: 1, last: 1 })
        .unwrap()
        .unwrap();
    assert_eq!(format!("0|{}\n", line.text), fresh);
}

#[test]
fn a_build_that_finds_another_at_work_runs_no_key_s_command() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(3, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let ran = s.root.join("ran");
    fs::write(
        s.root.join("home/.ai/ai.toml"),
        format!(
            "[thread]\nsummarise-in-background = false\n\n[summariser]\nbackend = \"api\"\nmodel = \"heabsy/qwen38\"\n\n[summariser.key-commands]\nheabsy = \"touch '{}'; exit 1\"\n",
            ran.display()
        ),
    )
    .unwrap();
    let lock = s.store().thread("dev").unwrap().try_lock().unwrap();
    assert!(lock.is_some());
    let r = s.ai_in("s-1", &["build"]);
    assert_eq!(code(&r), 0, "{}", stderr(&r));
    assert!(
        stdout(&r).contains("A summariser is already running on dev; it writes these lines too."),
        "{}",
        stdout(&r)
    );
    assert!(!ran.exists(), "the key's command ran behind another build");
    drop(lock);

    let r = s.ai_in("s-1", &["build"]);
    assert_eq!(code(&r), 1, "{}", stdout(&r));
    assert!(
        stderr(&r).contains("` failed: exit status: 1."),
        "{}",
        stderr(&r)
    );
    assert!(ran.exists());
}

#[test]
fn build_writes_or_rewrites_one_line() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(5, |k| format!("question {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let ends = turn_ends(&s, "dev");
    s.line("dev", 1, ends[0], "by hand");
    build_ends(
        s.ai_in("s-1", &["build", "0+2"]),
        "Built 3 lines: 0 by the model, 3 joined.\n",
    );
    ok(
        s.ai_in("s-1", &["build", "0"]),
        "0 is written already. Rewrite it with --rebuild.\n",
    );
    ok(
        s.ai_in("s-1", &["build", "0", "--rebuild", "--preview"]),
        "0.1|ai: reply 0\n0|user: question 0 ai: reply 0\n  was: by hand\n\
         Preview: 2 lines, 0 by the model; nothing stored.\n",
    );
    let shown = stdout(&s.ai(&["build", "-t", "dev", "2+2", "--preview"]));
    let ids: Vec<&str> = shown
        .lines()
        .map(|l| l.split('|').next().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "2.1",
            "2",
            "3.1",
            "3",
            "2+2",
            "Preview: 5 lines, 0 by the model; nothing stored."
        ],
        "{shown}"
    );
    build_ends(
        s.ai_in("s-1", &["build"]),
        "Built 7 lines: 0 by the model, 7 joined.\n",
    );
    build_ends(
        s.ai_in("s-1", &["build", "0", "--rebuild"]),
        "Built 1 line: 0 by the model, 1 joined. Dropped 3 lines first.\n\
         The next ai thread build -t dev writes the 2 lines above 0 again.\n",
    );
    let t = s.store().thread("dev").unwrap();
    let snap = t.snapshot().unwrap();
    let line = |level, last| snap.line(Key { level, last }).unwrap();
    assert_eq!(
        line(1, ends[0]).unwrap().text,
        "user: question 0 ai: reply 0"
    );
    assert!(line(2, ends[1]).is_none() && line(3, ends[3]).is_none());
    assert!(line(2, ends[3]).is_some(), "2+2 is not above 0");
    build_ends(
        s.ai_in("s-1", &["build"]),
        "Built 2 lines: 0 by the model, 2 joined.\n",
    );
    fails(
        s.ai_in("s-1", &["build", "4"]),
        "4 is not a line on this branch. Lines are closed turns (12), aligned nodes over closed turns (8+4) and their work (12.1+7).\n",
    );
    fails(
        s.ai_in("s-1", &["build", "1+3"]),
        "1+3 is not a line on this branch. Lines are closed turns (12), aligned nodes over closed turns (8+4) and their work (12.1+7).\n",
    );
    fails(
        s.ai_in("s-1", &["build", "x"]),
        "'x' is not an id. Ids look like 12 (a turn), 8+4 (turns 8 to 11) or 12.1+7 (the work of turn 12).\n",
    );
}

/// A question too long to be its own line, so its turn's line takes a call.
fn long(tag: &str, k: usize) -> String {
    format!("{tag} question {k} {}", "q".repeat(600))
}

/// Thread dev, attached to session s-1: `n` closed turns that each take a call, the first
/// failing, and one open.
fn failing(s: &Sandbox, n: usize) -> Vec<u64> {
    s.fake_compactor("0.5");
    let tag = |k| if k == 0 { "BAD" } else { "ok" };
    s.transcript("s-1", &talk(n + 1, |k| long(tag(k), k)));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    turn_ends(s, "dev")
}

/// Whether each of the first `n` turns of dev has its line.
fn built(s: &Sandbox, ends: &[u64], n: usize) -> Vec<bool> {
    ends[..n].iter().map(|&e| s.has_line("dev", 1, e)).collect()
}

/// The plan `o` printed, up to its log line, after a run that succeeded and printed nothing
/// else.
fn plan_of(o: &Output) -> String {
    assert_eq!((code(o), stderr(o).as_str()), (0, ""), "{}", stdout(o));
    let out = stdout(o);
    let (plan, log) = out.rsplit_once("Log: ").expect("a log line");
    assert!(
        log.ends_with(".log\n") && !log.trim_end().contains('\n'),
        "{out}"
    );
    plan.to_string()
}

#[test]
fn a_dry_run_prints_the_plan_and_calls_no_model() {
    let s = Sandbox::new();
    s.fake_compactor("0");
    s.transcript("s-1", &talk(3, |k| long("ok", k)));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let table = |written: [u64; 3], left: [u64; 3]| {
        format!(
            "  level           lines  written  to write\n\
             \x20 L0  work            2  {:>7}  {:>8}\n\
             \x20 L1  1 turn          2  {:>7}  {:>8}\n\
             \x20 L2  2 turns         1  {:>7}  {:>8}\n",
            written[0], left[0], written[1], left[1], written[2], left[2]
        )
    };
    assert_eq!(
        plan_of(&s.ai_in("s-1", &["build", "--dry-run"])),
        format!(
            "Building thread dev with sonnet, 8 calls at once.\n{}\
             Up to 5 model calls: a line whose sources fit in one is joined without a call.\n\
             No past calls to estimate cost and time from.\n",
            table([0; 3], [2, 2, 1])
        )
    );
    assert!(
        plan_of(&s.ai_in("s-1", &["build", "--dry-run", "--model", "opus"]))
            .starts_with("Building thread dev with opus, 8 calls at once.\n")
    );
    assert_eq!(s.calls(), 0, "a dry run calls no model");
    let lines = |s: &Sandbox| {
        let t = s.store().thread("dev").unwrap();
        t.snapshot().unwrap().all_lines().unwrap().len()
    };
    assert_eq!(lines(&s), 0, "a dry run stores nothing");

    build_ends(
        s.ai_in("s-1", &["build"]),
        "Built 5 lines: 2 by the model, 3 joined.\n",
    );
    let calls = s.calls();
    ok(
        s.ai_in("s-1", &["build", "--dry-run"]),
        "Nothing to write.\n",
    );
    ok(
        s.ai_in("s-1", &["build", "0", "--dry-run"]),
        "0 is written already. Rewrite it with --rebuild.\n",
    );
    let rewrite = plan_of(&s.ai_in("s-1", &["build", "0", "--rebuild", "--dry-run"]));
    assert!(
        rewrite.starts_with(&format!(
            "Rewriting line 0 of thread dev with sonnet, 8 calls at once.\n{}\
             Up to 1 model call:",
            table([2, 1, 0], [0, 1, 0])
        )),
        "{rewrite}"
    );
    assert!(
        rewrite.ends_with("at the average of the last 2 calls.\n"),
        "past calls give the estimate: {rewrite}"
    );
    fs::remove_file(s.root.join("bin/claude")).unwrap();
    let rebuild = plan_of(&s.ai_in("s-1", &["build", "--rebuild", "--dry-run"]));
    assert!(
        rebuild.starts_with(&format!(
            "Rebuilding thread dev with sonnet, 8 calls at once.\n{}",
            table([0; 3], [2, 2, 1])
        )),
        "a dry run needs no claude: {rebuild}"
    );
    assert_eq!(s.calls(), calls, "no dry run called the model");
    assert_eq!(lines(&s), 5, "no dry run dropped a line");
}

#[test]
fn dry_run_and_preview_cannot_be_used_together() {
    let s = Sandbox::new();
    let o = s.ai(&["build", "-t", "dev", "--dry-run", "--preview"]);
    assert_eq!(code(&o), 2, "{}", stderr(&o));
    assert!(
        stderr(&o).contains("'--dry-run' cannot be used with '--preview'"),
        "{}",
        stderr(&o)
    );
}

#[test]
fn build_stops_at_the_first_line_that_fails() {
    let s = Sandbox::new();
    let ends = failing(&s, 10);
    let o = s.ai_in("s-1", &["build"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    assert!(
        stdout(&o).ends_with("Failed 0: claude: overloaded\n"),
        "{}",
        stdout(&o)
    );
    assert_eq!(
        built(&s, &ends, 10),
        [
            false, true, true, true, true, true, true, true, false, false
        ],
        "8 calls run at once: the 7 running beside the failure are kept, the rest never start"
    );
}

#[test]
fn the_background_summariser_builds_past_a_failed_line() {
    let s = Sandbox::new();
    let ends = failing(&s, 10);
    let o = s.ai(&["build", "-t", "dev", "--background"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    assert_eq!(
        built(&s, &ends, 10),
        [false, true, true, true, true, true, true, true, true, true]
    );
    let o = s.ai(&["build", "-t", "dev", "--background", "--rebuild"]);
    assert_eq!(code(&o), 2, "only for the background run");
}

#[test]
fn attaching_starts_a_background_summariser_that_builds() {
    let s = Sandbox::new();
    fs::write(
        s.repo().join("ai.local.toml"),
        "[thread]\nsummarise-in-background = true\n",
    )
    .unwrap();
    s.fake_compactor("0");
    s.transcript("s-1", &talk(3, |k| long("ok", k)));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let ends = turn_ends(&s, "dev");
    let log = s.store().thread("dev").unwrap().log_path();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let text = fs::read_to_string(&log).unwrap_or_default();
        if text.contains(" end ") {
            break;
        }
        assert!(!text.contains("error:"), "the summariser failed: {text}");
        assert!(
            Instant::now() < deadline,
            "the summariser never ended: {text}"
        );
        thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(built(&s, &ends, 2), [true, true]);
}

#[test]
fn build_off_a_terminal_prints_its_plan_each_line_and_its_end() {
    let s = Sandbox::new();
    s.fake_compactor("0.2");
    s.transcript("s-1", &talk(3, |k| long("ok", k)));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    // The two lines built by the model end in either order.
    let mut redactions = common::redactions();
    redactions.add_filter(r"built [01] ", "built [0 or 1] ");
    redactions.bind(|| {
        insta_cmd::assert_cmd_snapshot!(
            s.cmd(&s.repo())
                .env("CLAUDE_CODE_SESSION_ID", "s-1")
                .arg("build"),
            @"
        success: true
        exit_code: 0
        ----- stdout -----
        Building thread dev with sonnet, 8 calls at once.
          level           lines  written  to write
          L0  work            2        0         2
          L1  1 turn          2        0         2
          L2  2 turns         1        0         1
        Up to 5 model calls: a line whose sources fit in one is joined without a call.
        No past calls to estimate cost and time from.
        Log: ~/.ai/projects/project_[ID]/threads/dev/compact.log
        [1/5]  joined 0.1
        [2/5]  joined 1.1
        [3/5]   built [0 or 1]          [DURATION]  6 chars  $0.0000
        [4/5]   built [0 or 1]          [DURATION]  6 chars  $0.0000
        [5/5]  joined 0+2
        Built 5 lines in [DURATION]: 2 by the model, 3 joined.
        2 calls (0 to shorten a line, 0 after a failure), $0.0000, 0 tokens.
        Log: ~/.ai/projects/project_[ID]/threads/dev/compact.log

        ----- stderr -----
        "
        )
    });
    // The estimate's time comes from how long those calls took, so it varies with the load.
    let past = stdout(&s.ai_in("s-1", &["build", "--rebuild"]));
    let estimate = past.lines().find(|l| l.starts_with("About "));
    common::snapshot!(
        estimate.unwrap_or(&past),
        @"About $0.0000 and [DURATION], at the average of the last 2 calls."
    );
}

#[test]
fn a_line_still_over_the_limit_fails_and_is_not_stored() {
    let s = Sandbox::new();
    s.fake_compactor("0");
    s.transcript("s-1", &talk(2, |k| long("LONG", k)));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let ends = turn_ends(&s, "dev");
    let o = s.ai_in("s-1", &["build"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    assert!(
        stdout(&o)
            .ends_with("Failed 0: 600 characters after 5 tries; this line holds at most 512\n"),
        "{}",
        stdout(&o)
    );
    assert!(!s.has_line("dev", 1, ends[0]));
}

#[test]
fn a_failed_line_stops_compaction_and_a_new_session() {
    let s = Sandbox::new();
    let ends = failing(&s, 20);
    // A harness ai cannot start is refused before a line is asked for: nothing is written,
    // committed or bound.
    let ai = s.homes().repo;
    let before = git(&ai, &["log", "--format=%H"]);
    fails(
        s.ai(&["resume", "dev", "--new", "--harness", "codex"]),
        &no_codex_start("--harness names codex", true),
    );
    assert_eq!(s.calls(), 0, "no line was asked for");
    assert_eq!(built(&s, &ends, 20), [false; 20]);
    assert_eq!(git(&ai, &["log", "--format=%H"]), before, "no commit");
    let failed = "Cannot build the view of thread dev: 1 line failed.\n\
                  Failed 0: claude: overloaded\n\
                  Write them, then try again: ai thread build -t dev\n";
    let why = failed.trim_end();
    assert_eq!(
        answer(&s.hook(event("Fold", "s-1"))),
        json!({
            "systemMessage": format!("ai could not build the thread's view: {why}"),
            "hookSpecificOutput": {"hookEventName": "Fold", "instructions": instructions()},
        }),
        "a failed fold still has its instructions"
    );
    hook_failed(
        s.hook(started("s-1", "startup")),
        &format!("ai could not build the thread's view, so this session starts without it: {why}"),
    );
    fails(
        s.ai(&["resume", "dev"]),
        "Cannot resume dev: the transcript of session s-1 names no directory.\n\
         Start a new session instead: ai thread resume dev --new\n",
    );
    fails(s.ai(&["resume", "dev", "--new"]), failed);
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
    let t = s.store().thread("dev").unwrap();
    assert_eq!(
        t.snapshot().unwrap().bindings().unwrap().len(),
        1,
        "no session was bound"
    );
}

/// Whether process `pid` runs, a zombie not counted.
fn running(pid: i32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.split_whitespace().nth(2).is_none_or(|state| state != "Z"))
}

/// Waits for `child` up to `secs` seconds; its exit code.
fn exits_within(mut child: std::process::Child, secs: u64) -> i32 {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code().unwrap_or(-1);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("it still ran after {secs} s");
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_killed_fold_stops_its_calls_and_the_next_goes_on() {
    let s = Sandbox::new();
    s.fake_compactor("0");
    let tag = |k| if k == 1 { "SLOW" } else { "ok" };
    s.transcript("s-1", &talk(21, |k| long(tag(k), k)));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let ends = turn_ends(&s, "dev");
    let (hang, pid) = (s.root.join("out/hang"), s.root.join("out/slow.pid"));
    fs::write(&hang, "").unwrap();
    let compact = || s.hook_child(&s.repo(), event("Fold", "s-1"));
    let child = compact();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !(pid.exists() && s.has_line("dev", 1, ends[0])) {
        assert!(Instant::now() < deadline, "the slow call never started");
        thread::sleep(Duration::from_millis(20));
    }
    let slow: i32 = fs::read_to_string(&pid).unwrap().trim().parse().unwrap();
    assert!(running(slow));
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
    assert_eq!(exits_within(child, 60), -1, "ended by the signal");
    let deadline = Instant::now() + Duration::from_secs(60);
    while running(slow) {
        assert!(Instant::now() < deadline, "the call outlived the fold");
        thread::sleep(Duration::from_millis(20));
    }
    assert!(s.has_line("dev", 1, ends[0]), "a written line stays");
    assert!(!s.has_line("dev", 1, ends[1]));
    fs::remove_file(&hang).unwrap();
    assert_eq!(
        exits_within(compact(), 30),
        0,
        "the next compaction goes on"
    );
    assert!(s.has_line("dev", 1, ends[1]));
}

#[test]
fn an_ai_toml_without_an_id_has_no_threads() {
    let s = Sandbox::new();
    let bare = s.root.join("bare");
    fs::create_dir(&bare).unwrap();
    fs::write(bare.join("ai.toml"), "[summariser]\nmodel = \"haiku\"\n").unwrap();
    let out = s.ai_at(&bare, "s-1", &["attach", "dev"]);
    assert!(!out.status.success());
    assert_eq!(
        stderr(&out),
        format!(
            "{0}/ai.toml has no project id. Run `ai init` in {0}.\n",
            bare.display()
        )
    );
}

#[test]
fn the_users_repository_holds_the_threads_committed_on_events() {
    let s = Sandbox::new();
    let ai = s.homes().repo;
    let folder = ai.join("projects/repo");
    let threads = folder.join("threads");
    let id = Project::find(&s.homes(), &s.repo()).unwrap().unwrap().id;
    assert_eq!(
        fs::read_to_string(folder.join("id")).unwrap(),
        format!("{id}\n"),
        "ai init claims the project's folder"
    );
    assert_eq!(
        fs::read_link(s.repo().join("ai.local.toml")).unwrap(),
        folder.join("ai.toml")
    );
    ok(
        s.ai(&["list"]),
        "No threads in this project. Create one: ai thread new <name>\n",
    );
    assert!(!threads.exists(), "a read makes no thread");
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    assert!(
        !s.repo().join(".ai").exists(),
        "nothing of ai in the project"
    );
    let log = || git(&ai, &["log", "--format=%an: %s"]);
    assert_eq!(log(), "ai: ai thread new dev\n");

    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    assert_eq!(
        log(),
        "ai: ai thread attach dev\nai: ai thread new dev\n",
        "a write that changes nothing makes no commit"
    );
    let files = git(&ai, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(
        files.contains("\nprojects/repo/threads/dev/items.jsonl\n"),
        "{files}"
    );
    let sources = fs::read_to_string(threads.join("dev/sources.jsonl")).unwrap();
    let transcript = s.project(&s.repo()).join("s-1.jsonl");
    assert!(
        sources.contains(&format!("\"path\":\"{}\"", transcript.display())),
        "a transcript is recorded where it really sits: {sources}"
    );
    assert!(
        s.homes()
            .machine
            .join("projects")
            .join(&id)
            .join("threads/dev/write.lock")
            .is_file()
    );
    assert!(!files.contains(".lock"), "{files}");
    assert_eq!(git(&ai, &["status", "--porcelain"]), "");
}

#[test]
fn a_projects_name_held_by_another_project_is_refused() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let other = s.root.join("elsewhere/repo");
    fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q"]);
    let o = s.bin(&other).arg("init").output().unwrap();
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    let id = Project::find(&s.homes(), &s.repo()).unwrap().unwrap().id;
    assert_eq!(
        stderr(&o),
        format!(
            "Another project ({id}) holds the name repo in ~/ai/projects, so the project at {} \
             can't take it. Give this one another name: set [project] name in {}.\n",
            other.display(),
            other.join("ai.toml").display()
        )
    );
    assert!(
        !other.join("ai.toml").exists(),
        "a refused init mints no id"
    );
    fs::write(other.join("ai.toml"), "[project]\n").unwrap();
    fs::write(
        other.join("ai.toml"),
        format!(
            "{}name = \"repo-2\"\n",
            fs::read_to_string(other.join("ai.toml")).unwrap()
        ),
    )
    .unwrap();
    assert_eq!(code(&s.bin(&other).arg("init").output().unwrap()), 0);
    assert!(s.homes().repo.join("projects/repo-2/id").is_file());
}

#[test]
fn a_project_whose_name_another_holds_reads_its_settings_and_only_its_threads_fail() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    let held = Project::find(&s.homes(), &s.repo()).unwrap().unwrap().id;
    let other = s.root.join("elsewhere/repo");
    fs::create_dir_all(&other).unwrap();
    let id = "project_01h455vb4pex5vsknk084sn02q";
    fs::write(other.join("ai.toml"), format!("[project]\nid = \"{id}\"\n")).unwrap();

    let note = s
        .bin(&other)
        .args(["memory", "note", "a fact"])
        .output()
        .unwrap();
    assert_eq!(code(&note), 0, "{}", stderr(&note));
    let view = s.bin(&other).args(["memory", "view"]).output().unwrap();
    assert_eq!(code(&view), 0, "{}", stderr(&view));
    assert!(stdout(&view).contains("a fact"), "{}", stdout(&view));

    fails(
        s.cmd(&other).arg("list").output().unwrap(),
        &format!(
            "Another project ({held}) holds the name repo in ~/ai/projects, so this project \
             ({id}, at {}) can't take it. Give this one another name: set [project] name in {}.\n",
            other.display(),
            other.join("ai.toml").display()
        ),
    );
}

#[test]
fn a_turns_sync_waits_for_the_next_event_to_be_committed() {
    let s = Sandbox::new();
    s.fake_compactor("0");
    assert_eq!(code(&s.top(None, &["init"])), 0);
    let ai = s.homes().repo;
    let log = || git(&ai, &["log", "--format=%s"]);
    let clean = || git(&ai, &["status", "--porcelain"]).is_empty();
    let turns = |n| s.transcript("s-1", &talk(n, |k| long("ok", k)));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    turns(1);
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let events = log();

    turns(3);
    synced(s.ai_in("s-1", &["sync"]));
    assert!(
        s.ai(&["build", "-t", "dev", "--background"])
            .status
            .success()
    );
    assert!(s.has_line("dev", 1, turn_ends(&s, "dev")[0]));
    assert_eq!(
        log(),
        events,
        "a turn's sync and the background summariser commit nothing"
    );
    assert!(!clean(), "what they wrote waits on disk");
    on_thread(s.hook(event("SessionEnd", "s-1")), "SessionEnd", "dev");
    until("the session's end to be committed", || log() != events);
    assert_eq!(log(), format!("ai thread hook claude end\n{events}"));
    until("its committer to end", || !repo::committing(&ai).unwrap());
    assert!(clean(), "the next event commits it");

    let top = || log().lines().next().unwrap().to_string();
    for (n, args, msg) in [
        (6, &["hook"][..], "ai thread hook claude fold"),
        (7, &["build"], "ai thread build"),
        (8, &["detach"], "ai thread detach"),
    ] {
        turns(n);
        synced(s.ai_in("s-1", &["sync"]));
        let o = match args {
            ["hook"] => s.hook(event("Fold", "s-1")),
            args => s.ai_in("s-1", args),
        };
        assert!(o.status.success(), "{msg}: {}", stderr(&o));
        until(msg, || top() == msg);
        until("its committer to end", || !repo::committing(&ai).unwrap());
        assert!(clean(), "{msg} commits the turn synced before it");
    }
    s.ai(&["resume", "dev", "--new"]);
    assert_eq!(top(), "ai thread resume dev");
}

#[test]
fn a_commit_a_stale_git_lock_stops_names_the_lock_on_one_line() {
    let s = Sandbox::new();
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let lock = branch_lock(&s.homes().repo);
    fs::write(&lock, "").unwrap();
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    let o = s.ai_in("s-1", &["attach", "dev"]);
    let e = stderr(&o);
    assert_eq!(code(&o), 1, "{e}");
    let began = "Cannot commit ~/ai/projects/repo: git commit failed (exit status: 128): ";
    assert!(e.starts_with(began), "{e}");
    assert!(
        e.contains(&format!("'{}'", lock.display())),
        "what git said is told: {e}"
    );
    assert_eq!(e.lines().count(), 1, "{e}");
}

/// A thread `dev` with session `s-1` attached, two turns in; `~/ai`.
fn attached_dev(s: &Sandbox) -> PathBuf {
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    s.homes().repo
}

/// `ai thread hook claude` for the end of session `s-1`, started as the leader of a process
/// group of its own, as Claude Code starts a hook.
fn end_session_hook(s: &Sandbox) -> std::process::Child {
    let mut c = s.cmd(&s.repo());
    c.env("CLAUDE_CODE_SESSION_ID", "s-1")
        .args(["hook", "claude"])
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let e = event("SessionEnd", "s-1");
    stdin.write_all(format!("{e}\n").as_bytes()).unwrap();
    child
}

/// Sends `sig` to process group `pgid`; the error if it reached no process.
fn kill_group(pgid: u32, sig: libc::c_int) -> Option<io::Error> {
    // SAFETY: kill takes a process group and a signal.
    let r = unsafe { libc::kill(-(pgid as libc::pid_t), sig) };
    (r != 0).then(io::Error::last_os_error)
}

/// The lock files git and gix make in `~/ai`'s git directory, of those that are there.
fn git_locks(ai: &Path) -> Vec<String> {
    let git_dir = ai.join(".git");
    let mut found = Vec::new();
    for e in ignore::WalkBuilder::new(&git_dir)
        .standard_filters(false)
        .build()
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        // ai's own locks are OS locks on files that stay, released when their process ends.
        if name.ends_with(".lock") && !name.starts_with("ai-") {
            found.push(
                e.path()
                    .strip_prefix(&git_dir)
                    .unwrap()
                    .display()
                    .to_string(),
            );
        }
    }
    found
}

#[test]
fn a_hooks_commit_is_made_outside_its_processes_so_ending_them_leaves_no_lock() {
    let s = Sandbox::new();
    let ai = attached_dev(&s);
    let log = || git(&ai, &["log", "--format=%s"]);
    let before = log();
    // Holds the lock of HEAD's branch, which a commit's ref update waits on for a minute.
    let git_dir = ai.join(".git");
    let mut config = fs::OpenOptions::new()
        .append(true)
        .open(git_dir.join("config"))
        .unwrap();
    writeln!(config, "[core]\n\tfilesRefLockTimeout = 60000").unwrap();
    let head = fs::read_to_string(git_dir.join("HEAD")).unwrap();
    let held = git_dir.join(format!(
        "{}.lock",
        head.trim().strip_prefix("ref: ").unwrap()
    ));
    fs::write(&held, "").unwrap();

    s.transcript("s-1", &talk(3, |k| format!("ask {k}")));
    let hook = end_session_hook(&s);
    let pgid = hook.id();
    let o = hook.wait_with_output().unwrap();
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
    until("the committer's commit to begin", || {
        git_dir.join("HEAD.lock").exists()
    });
    assert!(repo::committing(&ai).unwrap());
    assert_eq!(
        log(),
        before,
        "the hook returned before its commit was made"
    );
    let gone = kill_group(pgid, libc::SIGKILL).expect("nothing is left in the hook's group");
    assert_eq!(gone.raw_os_error(), Some(libc::ESRCH));

    fs::remove_file(&held).unwrap();
    until("the committer's commit", || log() != before);
    assert_eq!(log(), format!("ai thread hook claude end\n{before}"));
    until("the committer to end", || !repo::committing(&ai).unwrap());
    assert_eq!(git_locks(&ai), Vec::<String>::new());
    assert_eq!(git(&ai, &["status", "--porcelain"]), "");
}

#[cfg(target_os = "linux")]
#[test]
fn a_hook_killed_mid_run_leaves_no_lock_and_the_next_event_commits_what_it_wrote() {
    use std::os::unix::process::ExitStatusExt;

    let s = Sandbox::new();
    let ai = attached_dev(&s);
    let log = || git(&ai, &["log", "--format=%s"]);
    let before = log();
    let id = Project::find(&s.homes(), &s.repo()).unwrap().unwrap().id;
    let write = s
        .homes()
        .machine
        .join("projects")
        .join(&id)
        .join("threads/dev/write.lock");
    let thread = ai_tools::file::lock(&write).unwrap();

    s.transcript("s-1", &talk(3, |k| format!("ask {k}")));
    let mut hook = end_session_hook(&s);
    let fds = format!("/proc/{}/fd", hook.id());
    until("the hook to wait on the thread's lock", || {
        fs::read_dir(&fds).is_ok_and(|d| {
            d.flatten()
                .any(|e| fs::read_link(e.path()).is_ok_and(|l| l == write))
        })
    });
    assert!(kill_group(hook.id(), libc::SIGKILL).is_none());
    assert_eq!(hook.wait().unwrap().signal(), Some(libc::SIGKILL));
    drop(thread);
    assert_eq!(git_locks(&ai), Vec::<String>::new());
    assert_eq!(repo::failed(&ai).unwrap(), None);
    assert_eq!(log(), before);

    let o = end_session_hook(&s).wait_with_output().unwrap();
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
    until("the next event's commit", || log() != before);
    assert_eq!(log(), format!("ai thread hook claude end\n{before}"));
    until("the committer to end", || !repo::committing(&ai).unwrap());
    assert_eq!(git(&ai, &["status", "--porcelain"]), "");
    assert_eq!(turn_ends(&s, "dev").len(), 3);
}

#[test]
fn a_failed_commit_is_told_by_every_command_until_one_succeeds() {
    let s = Sandbox::new();
    let ai = attached_dev(&s);
    let stale = branch_lock(&ai);
    fs::write(&stale, "").unwrap();
    s.transcript("s-1", &talk(3, |k| format!("ask {k}")));
    on_thread(s.hook(event("SessionEnd", "s-1")), "SessionEnd", "dev");
    until("the committer's failure", || {
        repo::failed(&ai).unwrap().is_some()
    });
    let told = |e: &str| {
        assert!(
            e.starts_with(
                "The last commit of ~/ai failed, so what ai wrote since waits uncommitted: \
                 Cannot commit ~/ai/projects/repo: "
            ),
            "{e}"
        );
        assert!(e.contains(&stale.display().to_string()), "{e}");
        assert!(
            e.ends_with(" Once that is fixed, the next event commits it, or run: ai commit"),
            "{e}"
        );
    };
    // A command tells it on stderr, as its one line there.
    let on_stderr = |o: &Output| {
        assert_eq!(code(o), 0, "{}", stderr(o));
        let e = stderr(o);
        assert_eq!(e.matches('\n').count(), 1, "{e}");
        told(e.strip_suffix('\n').unwrap());
    };
    let list = s.ai(&["list"]);
    assert!(stdout(&list).starts_with("dev  "), "{}", stdout(&list));
    on_stderr(&list);
    s.transcript("s-1", &talk(4, |k| format!("ask {k}")));
    let sync = s.ai_in("s-1", &["sync"]);
    assert!(stdout(&sync).starts_with("Copied "), "{}", stdout(&sync));
    on_stderr(&sync);
    // `ai thread hook` tells it in its answer, once, and nothing on stderr.
    for name in ["Stop", "SessionEnd"] {
        let a = answer(&s.hook(event(name, "s-1")));
        let specific = &a["hookSpecificOutput"];
        assert_eq!(
            (&specific["hookEventName"], &specific["thread"]),
            (&json!(name), &json!("dev")),
            "{a}"
        );
        match specific["told"].as_array().map(Vec::as_slice) {
            Some([line]) => told(line.as_str().unwrap()),
            _ => panic!("{a}"),
        }
    }
    let o = s.top(None, &["commit"]);
    assert_eq!(code(&o), 1);
    assert!(
        stderr(&o).starts_with("Cannot commit ~/ai/projects/repo: "),
        "{}",
        stderr(&o)
    );

    fs::remove_file(&stale).unwrap();
    assert_eq!(code(&s.top(None, &["commit"])), 0);
    until("the committers to end", || !repo::committing(&ai).unwrap());
    assert_eq!(
        git(&ai, &["log", "-1", "--format=%s"]),
        "ai thread hook claude end\n"
    );
    assert_eq!(git(&ai, &["status", "--porcelain"]), "");
    assert_eq!(repo::failed(&ai).unwrap(), None);
    let list = s.ai(&["list"]);
    assert_eq!(stderr(&list), "");
    ok(
        s.top(None, &["commit"]),
        "Nothing waits to be committed to ~/ai.\n",
    );
}

/// A session ai starts or resumes keeps its temporary files in `.ai/tmp` of the project's main
/// checkout, whatever the environment names and whichever checkout it runs in. The folder is the
/// user's alone, and git shows nothing of it, neither the project's, whose `.gitignore` names no
/// `.ai`, nor that of a repository the user keeps in `.ai`.
#[test]
fn every_checkouts_sessions_keep_their_temporary_files_in_the_projects_ai_tmp_out_of_git() {
    use std::os::unix::fs::PermissionsExt;
    let s = Sandbox::new();
    fs::write(s.repo().join(".gitignore"), "/ai.local.toml\n").unwrap();
    git(&s.repo(), &["init", "-q"]);
    git(&s.repo(), &["add", "."]);
    git(&s.repo(), &["commit", "-qm", "init"]);
    let wt = s.root.join("wt");
    git(&s.repo(), &["worktree", "add", "-q", wt.to_str().unwrap()]);
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let tmp = s.repo().join(".ai/tmp");
    let given = |dir: &Path, args: &[&str]| {
        let mut c = s.cmd(dir);
        c.env("CLAUDE_CODE_TMPDIR", s.root.join("out/shared"));
        ok(c.args(args).output().unwrap(), "");
        (s.argv()[0].clone(), s.claude_tmp())
    };

    assert_eq!(
        given(&wt, &["resume", "dev"]),
        ("--session-id".into(), tmp.clone())
    );
    assert!(!wt.join(".ai").exists());
    let mode = fs::metadata(&tmp).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    fs::write(tmp.join("report.md"), "Done.").unwrap();
    assert_eq!(git(&s.repo(), &["status", "--porcelain"]), "");

    git(&s.repo().join(".ai"), &["init", "-q"]);
    s.transcript("s-1", &ran_in(&fixture("plain.jsonl"), &s.repo()));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    assert_eq!(
        given(&s.repo(), &["resume", "dev"]),
        ("--resume".into(), tmp.clone())
    );
    assert_eq!(git(&s.repo().join(".ai"), &["status", "--porcelain"]), "");
}

/// Where the project's folder for temporary files can't be made, ai says why, and Claude Code
/// starts all the same, its temporary files where the environment puts them.
#[test]
fn a_session_starts_with_the_environments_temporary_folder_when_the_projects_cannot_be_made() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let tmp = s.repo().join(".ai/tmp");
    fs::create_dir(tmp.parent().unwrap()).unwrap();
    fs::write(&tmp, "a file of the user's").unwrap();
    let shared = s.root.join("out/shared");
    let mut c = s.cmd(&s.repo());
    c.env("CLAUDE_CODE_TMPDIR", &shared);
    let o = c.args(["resume", "dev"]).output().unwrap();
    assert_eq!(
        (code(&o), stderr(&o)),
        (
            0,
            format!(
                "Cannot keep the session's temporary files in the project's .ai/tmp: {}: File \
                 exists.\n",
                tmp.display()
            )
        )
    );
    assert_eq!(s.claude_tmp(), shared);
}

#[test]
fn a_linked_worktree_commits_to_the_main_checkouts_store() {
    let s = Sandbox::new();
    git(&s.repo(), &["init", "-q"]);
    git(&s.repo(), &["add", "."]);
    git(&s.repo(), &["commit", "-qm", "init"]);
    let wt = s.root.join("wt");
    git(&s.repo(), &["worktree", "add", "-q", wt.to_str().unwrap()]);
    ok(
        s.cmd(&wt).args(["new", "dev"]).output().unwrap(),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    assert!(!wt.join(".ai").exists());
    let ai = s.homes().repo;
    assert_eq!(git(&ai, &["log", "--format=%s"]), "ai thread new dev\n");
    assert!(ai.join("projects/repo/threads/dev").is_dir());
    assert_eq!(git(&s.repo(), &["status", "--porcelain"]), "");
}

#[test]
fn a_store_ai_0_17_kept_is_refused_naming_the_converter() {
    let s = Sandbox::new();
    // As ai 0.17 left it: no folder of the project in ~/ai.
    fs::remove_dir_all(s.homes().repo.join("projects/repo")).unwrap();
    let old_store = s.repo().join(".ai/local/agents");
    fs::create_dir_all(old_store.join("threads/dev")).unwrap();
    fs::write(old_store.join("format"), "4\n").unwrap();
    let refused = format!(
        "This project's threads and private settings are still in {}, where ai 0.17 kept them. \
         Convert them to ~/ai/projects with `ai convert {}`.\n",
        s.repo().join(".ai/local").display(),
        s.repo().display(),
    );
    fails(s.ai(&["list"]), &refused);
    fails(s.ai(&["new", "other"]), &refused);
    assert!(!s.homes().repo.join("projects/repo").exists());
}

#[test]
fn threads_kept_as_format_6_are_refused_naming_the_converter() {
    let s = Sandbox::new();
    let folder = s.homes().repo.join("projects/repo");
    let old = folder.join("agents");
    fs::create_dir_all(old.join("threads/dev")).unwrap();
    fs::write(old.join("format"), "6\n").unwrap();
    let refused = "The threads of project repo are still in ~/ai/projects/repo/agents, where an \
                   earlier ai kept them; this ai keeps them in ~/ai/projects/repo/threads. To \
                   move them there, run: ai convert\n";
    fails(s.ai(&["list"]), refused);
    fails(s.ai(&["new", "other"]), refused);
    fails(s.ai(&["view", "dev"]), refused);
    assert!(!folder.join("threads").exists() && !folder.join("format").exists());

    fs::remove_dir_all(&old).unwrap();
    let id = Project::find(&s.homes(), &s.repo()).unwrap().unwrap().id;
    let machine = s.homes().machine;
    fs::create_dir_all(machine.join("agents").join(&id).join("threads/dev")).unwrap();
    let refused = format!(
        "This machine's files for the threads of project repo are still in ~/.ai/agents/{id}, \
         where an earlier ai kept them; this ai keeps them in ~/.ai/projects/{id}. To move them \
         there, run: ai convert\n"
    );
    fails(s.ai(&["list"]), &refused);
    fails(s.ai(&["new", "other"]), &refused);
    assert!(!folder.join("threads").exists() && !machine.join("projects").exists());
}

#[test]
fn ai_convert_moves_what_ai_0_17_kept_to_the_project_s_folder() {
    let s = Sandbox::new();
    // As ai 0.17 left it: no folder of the project in ~/ai, private settings in .ai/local.
    let folder = s.homes().repo.join("projects/repo");
    fs::remove_dir_all(&folder).unwrap();
    let local = s.repo().join(".ai/local");
    fs::create_dir_all(&local).unwrap();
    let settings = "[summariser]\nmodel = \"opus\"\n";
    fs::write(local.join("ai.toml"), settings).unwrap();
    let said = |verb: &str| {
        format!(
            "repo: {verb} private settings from {} to \
             ~/ai/projects/repo.\n",
            local.display()
        )
    };

    ok(
        s.top(None, &["convert", "--dry-run"]),
        &said("would convert"),
    );
    assert!(!folder.exists());

    ok(
        s.top(None, &["convert"]),
        &format!(
            "{}  {} is unchanged; its threads are no longer read, and once you have checked the \
             conversion, are yours to delete.\n",
            said("converted"),
            local.display()
        ),
    );
    assert_eq!(
        fs::read_to_string(folder.join("ai.toml")).unwrap(),
        settings
    );
    assert_eq!(fs::read_to_string(local.join("ai.toml")).unwrap(), settings);
    ok(
        s.ai(&["list"]),
        "No threads in this project. Create one: ai thread new <name>\n",
    );

    ok(
        s.top(None, &["convert"]),
        "repo: already converted to ~/ai/projects/repo.\n",
    );
}

/// Every file under `dir`, by its path there, `.git` left out.
fn files_under(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.file_name() == Some(".git".as_ref()) {
                continue;
            }
            match p.is_dir() {
                true => walk(root, &p, out),
                false => {
                    let rel = p.strip_prefix(root).unwrap().to_path_buf();
                    out.insert(rel, fs::read(&p).unwrap());
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    if dir.exists() {
        walk(dir, dir, &mut out);
    }
    out
}

/// Every file of the threads in `homes`: `~/ai/projects` and `~/.ai/projects`, or with
/// `old`, `~/.ai/agents`.
fn thread_files(homes: &Homes, old: bool) -> [BTreeMap<PathBuf, Vec<u8>>; 2] {
    let machine = match old {
        true => homes.machine.join("agents"),
        false => homes.machine.join("projects"),
    };
    [
        files_under(&homes.repo.join("projects")),
        files_under(&machine),
    ]
}

/// Puts the threads of every project in `homes` as the thread store of format 6 kept them, and
/// commits `~/ai` so.
fn as_format_6(homes: &Homes) {
    for e in fs::read_dir(homes.repo.join("projects")).unwrap() {
        let folder = e.unwrap().path();
        let old = folder.join("agents");
        fs::create_dir(&old).unwrap();
        fs::remove_file(folder.join("format")).unwrap();
        fs::write(old.join("format"), "6\n").unwrap();
        fs::rename(folder.join("threads"), old.join("threads")).unwrap();
        for t in fs::read_dir(old.join("threads")).unwrap() {
            let t = t.unwrap().path();
            for (now, was) in [("subagents.jsonl", "agents.jsonl"), ("subagents", "agents")] {
                if t.join(now).exists() {
                    fs::rename(t.join(now), t.join(was)).unwrap();
                }
            }
        }
    }
    fs::rename(homes.machine.join("projects"), homes.machine.join("agents")).unwrap();
    repo::commit_paths(&homes.repo, &[Path::new("projects")], "ai", "format 6").unwrap();
}

#[test]
fn ai_convert_moves_threads_kept_as_format_6_into_threads() {
    const AGENT: &str = "a1b2c3d4e5f6a7b8c";
    let s = Sandbox::new();
    let other = s.root.join("other");
    s.init(&other);
    s.transcript("s-1", &ran_in(&fixture("subagent.jsonl"), &s.repo()));
    let subagents = s.project(&s.repo()).join("s-1/subagents");
    fs::create_dir_all(&subagents).unwrap();
    for f in [
        format!("agent-{AGENT}.jsonl"),
        format!("agent-{AGENT}.meta.json"),
    ] {
        let text = fixture(&format!("subagent/subagents/{f}"));
        fs::write(subagents.join(f), text).unwrap();
    }
    s.transcript("s-2", &talk(2, |k| format!("ask {k}")));
    s.transcript_in(&other, "s-3", &talk(3, |k| format!("other {k}")));
    for (dir, session, thread) in [
        (s.repo(), "s-1", "dev"),
        (s.repo(), "s-2", "main"),
        (other.clone(), "s-3", "dev"),
    ] {
        let created = format!("Created thread {thread}. Start it: ai thread resume {thread}\n");
        ok(s.ai_at(&dir, session, &["new", thread]), &created);
        let attached = format!("Attached to {thread}.\n");
        ok(s.ai_at(&dir, session, &["attach", thread]), &attached);
    }
    let homes = s.homes();
    let dev = homes.repo.join("projects/repo/threads/dev");
    assert!(dev.join("subagents.jsonl").is_file());
    assert!(
        dev.join(format!("subagents/claude/{AGENT}.jsonl"))
            .is_file()
    );
    let shows = |dir: &Path| -> Vec<Output> {
        let run = |args: &[&str]| s.cmd(dir).args(args).output().unwrap();
        vec![
            run(&["list"]),
            run(&["view", "dev"]),
            run(&["zoom", "-t", "dev", "0"]),
        ]
    };
    let printed = |outs: Vec<Output>| -> Vec<String> {
        outs.into_iter()
            .map(|o| {
                assert_eq!((code(&o), stderr(&o).as_str()), (0, ""), "{}", stdout(&o));
                stdout(&o)
            })
            .collect()
    };
    let before = [printed(shows(&s.repo())), printed(shows(&other))];
    let converted = thread_files(&homes, false);

    as_format_6(&homes);
    let old = thread_files(&homes, true);
    let head = git(&homes.repo, &["rev-parse", "HEAD"]);
    let refused = "The threads of project repo are still in ~/ai/projects/repo/agents, where an \
                   earlier ai kept them; this ai keeps them in ~/ai/projects/repo/threads. To \
                   move them there, run: ai convert\n";
    fails(s.ai(&["list"]), refused);

    let said = |convert: &str, moved: &str| {
        format!(
            "threads: {convert} 1 thread from ~/ai/projects/other/agents to \
             ~/ai/projects/other/threads.\n\
             threads: {convert} 2 threads from ~/ai/projects/repo/agents to \
             ~/ai/projects/repo/threads.\n\
             threads: {moved} this machine's files for the threads of 2 projects from \
             ~/.ai/agents to ~/.ai/projects.\n\
             repo: .ai/local holds no threads and no private settings, nothing to convert.\n"
        )
    };
    ok(
        s.top(None, &["convert", "--dry-run"]),
        &said("would convert", "would move"),
    );
    assert_eq!(thread_files(&homes, true), old, "a dry run changes nothing");
    assert_eq!(git(&homes.repo, &["rev-parse", "HEAD"]), head);

    ok(s.top(None, &["convert"]), &said("converted", "moved"));
    assert_eq!(
        thread_files(&homes, false),
        converted,
        "every file in its place"
    );
    assert!(!homes.machine.join("agents").exists());
    assert_eq!(
        git(&homes.repo, &["log", "-1", "--format=%s"]),
        "ai convert: each project's threads from agents/ to threads/\n"
    );
    assert_eq!(git(&homes.repo, &["status", "--porcelain"]), "");
    let after = [printed(shows(&s.repo())), printed(shows(&other))];
    assert_eq!(after, before, "the threads read as before");

    let head = git(&homes.repo, &["rev-parse", "HEAD"]);
    ok(
        s.top(None, &["convert"]),
        "repo: .ai/local holds no threads and no private settings, nothing to convert.\n",
    );
    assert_eq!(
        thread_files(&homes, false),
        converted,
        "a second run changes nothing"
    );
    assert_eq!(git(&homes.repo, &["rev-parse", "HEAD"]), head);
}

#[test]
fn ai_convert_commits_the_threads_a_run_cut_short_moved_but_did_not_commit() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let homes = s.homes();
    let converted = thread_files(&homes, false);
    as_format_6(&homes);
    // As a run cut short before its commit left it.
    let folder = homes.repo.join("projects/repo");
    fs::rename(folder.join("agents/threads"), folder.join("threads")).unwrap();
    fs::remove_dir_all(folder.join("agents")).unwrap();
    fs::write(folder.join("format"), "7\n").unwrap();

    ok(
        s.top(None, &["convert"]),
        "threads: moved this machine's files for the threads of 1 project from ~/.ai/agents to \
         ~/.ai/projects.\n\
         repo: .ai/local holds no threads and no private settings, nothing to convert.\n",
    );
    assert_eq!(thread_files(&homes, false), converted);
    assert_eq!(git(&homes.repo, &["status", "--porcelain"]), "");
    let files = git(&homes.repo, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(
        files.contains("projects/repo/threads/dev/items.jsonl\n"),
        "{files}"
    );
    assert!(!files.contains("/agents/"), "{files}");
}

#[test]
fn ai_convert_moves_a_restored_thread_beside_the_threads_and_refuses_a_taken_name() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    ok(
        s.ai(&["new", "spare"]),
        "Created thread spare. Start it: ai thread resume spare\n",
    );
    let homes = s.homes();
    let folder = homes.repo.join("projects/repo");
    // A thread of format 6 restored from ~/ai's history beside the threads: its folder alone.
    let restored = folder.join("agents/threads/old");
    fs::create_dir_all(restored.parent().unwrap()).unwrap();
    fs::rename(folder.join("threads/spare"), &restored).unwrap();
    fs::write(restored.join("agents.jsonl"), "").unwrap();
    let refused = "The threads of project repo are still in ~/ai/projects/repo/agents, where an \
                   earlier ai kept them; this ai keeps them in ~/ai/projects/repo/threads. To \
                   move them there, run: ai convert\n";
    fails(s.ai(&["list"]), refused);

    ok(
        s.top(None, &["convert"]),
        "threads: converted 1 thread from ~/ai/projects/repo/agents to \
         ~/ai/projects/repo/threads.\n\
         repo: .ai/local holds no threads and no private settings, nothing to convert.\n",
    );
    assert!(!folder.join("agents").exists());
    assert!(folder.join("threads/old/subagents.jsonl").is_file());
    assert_eq!(fs::read_to_string(folder.join("format")).unwrap(), "7\n");
    let names: Vec<String> = s
        .store()
        .threads()
        .unwrap()
        .iter()
        .map(|t| t.name().to_string())
        .collect();
    assert_eq!(names, ["dev", "old"]);

    let taken = folder.join("agents/threads/dev");
    fs::create_dir_all(&taken).unwrap();
    fs::write(taken.join("items.jsonl"), "").unwrap();
    let before = thread_files(&homes, false);
    let o = s.top(None, &["convert"]);
    assert_eq!(code(&o), 1);
    assert_eq!(
        stderr(&o),
        "threads: Cannot convert ~/ai/projects/repo/agents/threads/dev: \
         ~/ai/projects/repo/threads/dev is a thread of the same name. Move one of them to a \
         name no thread has, then run ai convert again. Nothing was converted.\n"
    );
    assert_eq!(thread_files(&homes, false), before, "nothing changed");
}

#[test]
fn ai_convert_over_several_directories_tells_of_each_project_and_counts_the_rest() {
    let s = Sandbox::new();
    fs::remove_dir_all(s.homes().repo.join("projects/repo")).unwrap();
    let local = s.repo().join(".ai/local");
    fs::create_dir_all(&local).unwrap();
    fs::write(local.join("ai.toml"), "[summariser]\nmodel = \"opus\"\n").unwrap();
    let empty = s.root.join("empty");
    s.init(&empty);
    let plain = s.root.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let out = s.root.join("out");
    let arg = |p: &Path| p.display().to_string();

    ok(
        s.top(
            None,
            &[
                "convert",
                "--dry-run",
                &arg(&s.repo()),
                &arg(&plain),
                &arg(&empty),
                &arg(&out),
            ],
        ),
        &format!(
            "repo: would convert private settings from {} to \
             ~/ai/projects/repo.\nSkipped 2 directories that hold no ai project, and 1 project \
             with nothing to convert in .ai/local.\n",
            local.display()
        ),
    );
    ok(
        s.top(None, &["convert", "--dry-run", &arg(&plain), &arg(&empty)]),
        "Skipped 1 directory that holds no ai project, and 1 project with nothing to convert in \
         .ai/local.\n",
    );
}

#[test]
fn ai_convert_given_one_directory_says_what_it_found_there() {
    let s = Sandbox::new();
    let empty = s.root.join("empty");
    s.init(&empty);
    let plain = s.root.join("plain");
    fs::create_dir_all(&plain).unwrap();

    ok(
        s.top(None, &["convert", &plain.display().to_string()]),
        &format!(
            "{}: not a project (no ai.toml with a project id), nothing to convert.\n",
            plain.display()
        ),
    );
    ok(
        s.top(None, &["convert", &empty.display().to_string()]),
        "empty: .ai/local holds no threads and no private settings, nothing to convert.\n",
    );
    ok(
        s.top(None, &["convert"]),
        "repo: .ai/local holds no threads and no private settings, nothing to convert.\n",
    );
}

/// Sets `[store] gc-threshold` in the user's `ai.toml`; `None` leaves it unset.
fn gc_threshold(s: &Sandbox, size: Option<&str>) {
    let key = size.map_or(String::new(), |v| {
        format!("\n[store]\ngc-threshold = \"{v}\"\n")
    });
    fs::write(
        s.root.join("home/.ai/ai.toml"),
        format!("[thread]\nsummarise-in-background = false\nharness = \"claude\"\n{key}"),
    )
    .unwrap();
}

/// `ai args` in the repository with no `git` on `PATH`.
fn without_git(s: &Sandbox, args: &[&str]) -> Output {
    s.bin(&s.repo())
        .env("PATH", s.root.join("bin"))
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn a_commit_past_the_gc_threshold_starts_git_gc_on_the_repository() {
    let s = Sandbox::new();
    gc_threshold(&s, Some("0 B"));
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let git_dir = s.homes().repo.join(".git");
    let packed = || {
        fs::read_dir(git_dir.join("objects/pack")).is_ok_and(|d| {
            d.flatten()
                .any(|e| e.path().extension().is_some_and(|x| x == "pack"))
        }) && !git_dir.join("gc.pid").exists()
    };
    let mut waited = 0;
    while !packed() {
        assert!(waited < 600, "git gc packed nothing in a minute");
        std::thread::sleep(std::time::Duration::from_millis(100));
        waited += 1;
    }
    assert_eq!(repo::loose_bytes(&s.homes().repo).unwrap(), 0);
    git(&s.homes().repo, &["fsck", "--strict"]);
}

#[test]
fn without_git_a_commit_fails_saying_so_and_waits_for_one_with_git() {
    let s = Sandbox::new();
    gc_threshold(&s, None);
    let o = without_git(&s, &["thread", "new", "dev"]);
    assert_eq!(code(&o), 1, "{}", stdout(&o));
    assert_eq!(
        stderr(&o),
        "Cannot commit ~/ai/projects/repo: No git program on PATH. Install git: ai commits with \
         it.\n"
    );
    ok(
        s.top(None, &["commit"]),
        "Committed 1 event's changes to ~/ai.\n",
    );
    let status = git(&s.homes().repo, &["status", "--porcelain"]);
    assert_eq!(status, "");

    gc_threshold(&s, Some("0 B"));
    let o = without_git(&s, &["commit"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), "Nothing waits to be committed to ~/ai.\n");
    assert_eq!(
        stderr(&o),
        "Cannot pack ~/ai: no git program on PATH. Install git: ai runs git gc on it once more \
         than [store] gc-threshold of loose objects have been written since its last one.\n"
    );
}

#[test]
fn rename_moves_a_thread_and_keeps_its_sessions_attached() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    ok(
        s.ai_in("s-1", &["rename", "dev", "reviewer"]),
        "Renamed thread dev to reviewer.\n",
    );
    ok(
        s.ai_in("s-1", &["list"]),
        "reviewer  2 turns  2026-10-14 10:00\n\
         \x20 claude  s-1  attached  2026-10-14 10:00  this session\n",
    );
    s.transcript("s-1", &talk(3, |k| format!("ask {k}")));
    synced(s.ai_in("s-1", &["sync"]));
    assert_eq!(turn_ends(&s, "reviewer").len(), 3);

    let ai = s.homes().repo;
    assert_eq!(
        git(&ai, &["log", "-1", "--format=%s"]),
        "ai thread rename dev reviewer\n"
    );
    let tree = git(&ai, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(
        tree.lines()
            .any(|l| l == "projects/repo/threads/reviewer/items.jsonl"),
        "{tree}"
    );
    assert!(!tree.contains("/threads/dev/"), "{tree}");
    fails(
        s.ai(&["view", "dev"]),
        "No thread dev in this project. Create it: ai thread new dev\n",
    );
}

#[test]
fn rename_refuses_a_missing_thread_a_taken_name_and_a_bad_one() {
    let s = Sandbox::new();
    for name in ["dev", "two"] {
        ok(
            s.ai(&["new", name]),
            &format!("Created thread {name}. Start it: ai thread resume {name}\n"),
        );
    }
    let ai = s.homes().repo;
    let before = git(&ai, &["log", "--format=%H"]);
    fails(
        s.ai(&["rename", "nope", "x"]),
        "No thread nope in this project. Create it: ai thread new nope\n",
    );
    fails(
        s.ai(&["rename", "dev", "two"]),
        "Thread two already exists in this project.\n",
    );
    fails(
        s.ai(&["rename", "dev", "dev"]),
        "Thread dev is already called dev.\n",
    );
    fails(
        s.ai(&["rename", "dev", "a/b"]),
        "'a/b' is not a thread name: letters, digits, '-' and '_'; <thread>.<child> for a child thread.\n",
    );
    let o = s.outside(&["rename", "dev", "x"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).starts_with("Not in a project"), "{}", stderr(&o));
    assert_eq!(git(&ai, &["log", "--format=%H"]), before);
    let list = stdout(&s.ai(&["list"]));
    assert!(
        list.contains("dev  0 turns") && list.contains("two  0 turns"),
        "{list}"
    );
}

/// A thread's Claude Code sessions are named by its address, `repo.<thread>` here, which Claude
/// Code cuts at 200 characters: a new name whose address is longer is refused before anything is
/// written, a parent's or a child's alike.
#[test]
fn new_and_rename_refuse_a_name_whose_address_claude_code_would_cut() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let ai = s.homes().repo;
    let before = git(&ai, &["log", "--format=%H"]);
    let threads = s.store().dir().join("threads");
    let refused = |name: &str| {
        format!(
            "Claude Code cuts a session's name at 200 characters, and this thread's sessions \
             would be named repo.{name}, 201 characters: its address, <project>.<thread>, the \
             name of the project's folder in ~/ai, a dot, then the thread's. Give the thread, or \
             the project's folder, a shorter name.\n"
        )
    };
    let over = "o".repeat(196);
    let child = format!("dev.{}", "c".repeat(192));
    for name in [&over, &child] {
        fails(s.ai(&["new", name]), &refused(name));
        fails(s.ai(&["rename", "dev", name]), &refused(name));
        assert!(!threads.join(name).exists(), "{name}");
    }
    assert_eq!(
        git(&ai, &["log", "--format=%H"]),
        before,
        "nothing committed"
    );
    assert!(threads.join("dev").is_dir());

    let fits = "f".repeat(195);
    ok(
        s.ai(&["rename", "dev", &fits]),
        &format!("Renamed thread dev to {fits}.\n"),
    );
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let child = format!("dev.{}", "c".repeat(191));
    ok(
        s.ai(&["new", &child]),
        &format!("Created thread {child}. Start it: ai thread resume {child}\n"),
    );
}

#[test]
fn rename_names_each_setting_that_still_names_the_thread_and_changes_none() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let user = s.root.join("home/.ai/ai.toml");
    let project = s.repo().join("ai.toml");
    let private = s.homes().repo.join("projects/repo/ai.toml");
    let append = |p: &Path, text: &str| {
        let mut f = fs::OpenOptions::new().append(true).open(p).unwrap();
        f.write_all(text.as_bytes()).unwrap();
    };
    append(&user, "\n[threads.dev]\ninstructions = \"dev.md\"\n");
    append(
        &project,
        "\n[threads.dev]\nworktree = \"../dev\"\n\n[threads.lead]\nworktree = \"../lead\"\n",
    );
    fs::write(&private, "[threads.qa]\n\n[threads.dev]\n").unwrap();
    let texts: Vec<String> = [&user, &project, &private]
        .iter()
        .map(|p| fs::read_to_string(p).unwrap())
        .collect();
    let line_of =
        |text: &str, needle: &str| text.lines().position(|l| l.contains(needle)).unwrap() + 1;

    let o = s.ai(&["rename", "dev", "reviewer"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), "Renamed thread dev to reviewer.\n");
    let project_at = project.display();
    assert_eq!(
        stderr(&o),
        format!(
            "~/.ai/ai.toml:{}: [threads.dev] no longer applies here: reviewer reads [threads.reviewer].\n\
             {project_at}:{}: [threads.dev] no longer applies here: reviewer reads [threads.reviewer].\n\
             ~/ai/projects/repo/ai.toml:3: [threads.dev] no longer applies here: reviewer reads [threads.reviewer].\n",
            line_of(&texts[0], "[threads.dev]"),
            line_of(&texts[1], "[threads.dev]"),
        )
    );
    for (p, text) in [&user, &project, &private].iter().zip(&texts) {
        assert_eq!(&fs::read_to_string(p).unwrap(), text, "{}", p.display());
    }
}

#[test]
fn rename_goes_ahead_when_a_settings_file_cannot_be_read() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    fs::write(s.root.join("home/.ai/ai.toml"), "[memroy]\n").unwrap();
    let o = s.ai(&["rename", "dev", "reviewer"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), "Renamed thread dev to reviewer.\n");
    let err = stderr(&o);
    assert!(
        err.starts_with(
            "Cannot check the settings for dev: ~/.ai/ai.toml:1: unknown field `memroy`"
        ),
        "{err}"
    );
    assert!(s.store().thread("reviewer").unwrap().exists().unwrap());
}

/// Runs the restore command `ai thread remove` printed in `o`.
fn restore(s: &Sandbox, o: &Output) -> Output {
    let out = stdout(o);
    let cmd = out
        .trim_end()
        .split_once("Restore it: ai thread ")
        .unwrap()
        .1;
    s.ai(&cmd.split(' ').collect::<Vec<_>>())
}

#[test]
fn remove_takes_a_thread_out_and_its_restore_command_brings_it_back() {
    let s = Sandbox::new();
    for name in ["dev", "two"] {
        ok(
            s.ai(&["new", name]),
            &format!("Created thread {name}. Start it: ai thread resume {name}\n"),
        );
    }
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let transcript = s.transcript("s-1", &talk(3, |k| format!("ask {k}")));
    synced(s.ai_in("s-1", &["sync"]));
    assert_eq!(turn_ends(&s, "dev").len(), 3);
    let bytes = fs::read(&transcript).unwrap();

    let o = s.ai(&["remove", "dev"]);
    assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
    let ai = s.homes().repo;
    let kept = git(&ai, &["rev-parse", "HEAD~1"]);
    assert_eq!(
        stdout(&o),
        format!(
            "Removed thread dev. Restore it: ai thread restore dev --commit {}\n",
            kept.trim_end()
        )
    );
    assert_eq!(
        git(&ai, &["log", "-2", "--format=%s"]),
        "ai thread remove dev\nai thread remove dev: its last state\n"
    );
    let tree = git(&ai, &["ls-tree", "-r", "--name-only", "HEAD"]);
    assert!(!tree.contains("/threads/dev/"), "{tree}");
    ok(s.ai(&["list"]), "two  0 turns  -\n");
    no_thread(s.hook(event("Stop", "s-1")));
    assert_eq!(
        fs::read(&transcript).unwrap(),
        bytes,
        "the transcript stays"
    );

    ok(restore(&s, &o), "Restored thread dev.\n");
    assert_eq!(
        git(&ai, &["log", "-1", "--format=%s"]),
        "ai thread restore dev\n"
    );
    synced(s.ai_in("s-1", &["sync"]));
    assert_eq!(turn_ends(&s, "dev").len(), 3);
    let list = stdout(&s.ai_in("s-1", &["list"]));
    assert!(
        list.starts_with("dev  3 turns  2026-10-14 10:00\n")
            && list.contains("claude  s-1  attached  2026-10-14 10:00  this session"),
        "{list}"
    );
}

#[test]
fn remove_refuses_while_an_attached_session_runs() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    s.transcript("s-2", &talk(1, |k| format!("ask {k}")));
    ok(s.ai_in("s-2", &["attach", "dev"]), "Attached to dev.\n");
    let ai = s.homes().repo;
    let before = git(&ai, &["log", "--format=%H"]);
    let agents = s.root.join("out/agents.json");

    fs::write(
        &agents,
        r#"[{"cwd":"/r","kind":"interactive","startedAt":1,"pid":1,"status":"idle","sessionId":"s-1","name":"repo.dev"},
            {"cwd":"/r","kind":"interactive","startedAt":2,"pid":2,"status":"busy","sessionId":"s-9"}]"#,
    )
    .unwrap();
    fails(
        s.ai(&["remove", "dev"]),
        "Thread dev's session claude s-1 (repo.dev) is running. End it, then try again.\n",
    );
    fs::write(
        &agents,
        r#"[{"kind":"background","state":"working","sessionId":"s-1"},
            {"kind":"interactive","pid":3,"sessionId":"s-2"}]"#,
    )
    .unwrap();
    fails(
        s.ai(&["remove", "dev"]),
        "Thread dev's sessions claude s-1, claude s-2 are running. End them, then try again.\n",
    );
    fs::write(s.root.join("out/agents.fail"), "").unwrap();
    fails(
        s.ai(&["remove", "dev"]),
        "Cannot tell whether thread dev's sessions are running: claude agents --json failed: \
         boom.\n",
    );
    assert_eq!(git(&ai, &["log", "--format=%H"]), before);
    assert!(stdout(&s.ai(&["list"])).starts_with("dev  "));

    fs::remove_file(s.root.join("out/agents.fail")).unwrap();
    ok(s.ai_in("s-2", &["detach"]), "Detached from dev.\n");
    fs::write(&agents, r#"[{"sessionId":"s-2"}]"#).unwrap();
    let o = s.ai(&["remove", "dev"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert!(stdout(&o).starts_with("Removed thread dev. Restore it: "));
}

#[test]
fn remove_of_a_thread_that_holds_nothing_says_how_to_make_it_again() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(
        s.ai(&["remove", "dev"]),
        "Removed thread dev, which held nothing. Make it again: ai thread new dev\n",
    );
    fails(
        s.ai(&["remove", "dev"]),
        "No thread dev in this project. Create it: ai thread new dev\n",
    );
    let o = s.outside(&["remove", "dev"]);
    assert_eq!(code(&o), 1);
    assert!(stderr(&o).starts_with("Not in a project"), "{}", stderr(&o));
}

#[test]
fn remove_names_each_setting_that_still_names_the_thread_and_changes_none() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let project = s.repo().join("ai.toml");
    let mut f = fs::OpenOptions::new().append(true).open(&project).unwrap();
    f.write_all(
        b"\n[threads.dev]\nworktree = \"../dev\"\n\n[threads.lead]\nworktree = \"../lead\"\n",
    )
    .unwrap();
    let text = fs::read_to_string(&project).unwrap();
    let line_of = |needle: &str| text.lines().position(|l| l.contains(needle)).unwrap() + 1;

    let o = s.ai(&["remove", "dev"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        "Removed thread dev, which held nothing. Make it again: ai thread new dev\n"
    );
    let at = project.display();
    assert_eq!(
        stderr(&o),
        format!(
            "{at}:{}: [threads.dev] applies to no thread now.\n",
            line_of("[threads.dev]"),
        )
    );
    assert_eq!(fs::read_to_string(&project).unwrap(), text);
}

impl Sandbox {
    /// A second project, in `other` beside the repository: its directory.
    fn other(&self) -> PathBuf {
        let dir = self.root.join("other");
        self.init(&dir);
        dir
    }
}

/// What a move run outside both projects says of each project's own `ai.toml`, which it could
/// not read: of thread `old` of `repo`, now `to`.
fn unread(old: &str, to: &str) -> String {
    let (project, new) = to.rsplit_once('.').unwrap();
    format!(
        "Project repo's own ai.toml, in its checkouts, was not read, as this ran outside them: a \
         [threads.{old}] table there no longer applies to {to}, and a [thread] default there may \
         name {old}.\nProject {project}'s own ai.toml, in its checkouts, was not read, as this ran \
         outside them: a [threads.{new}] table there applies to {to} now.\n"
    )
}

#[test]
fn move_takes_a_thread_to_another_project_where_its_session_resumes() {
    let s = Sandbox::new();
    let other = s.other();
    ok(
        s.cmd(&other).args(["new", "main"]).output().unwrap(),
        "Created thread main. Start it: ai thread resume main\n",
    );
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let transcript = s.transcript("s-1", &ran_in(&talk(2, |k| format!("ask {k}")), &s.repo()));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let bytes = fs::read(&transcript).unwrap();
    let ai = s.homes().repo;
    let before = git(&ai, &["rev-parse", "HEAD"]);

    let o = s.outside(&["move", "repo.dev", "other"]);
    assert_eq!(
        (code(&o), stdout(&o).as_str(), stderr(&o)),
        (
            0,
            "Moved thread repo.dev to other.dev.\n",
            unread("dev", "other.dev")
        )
    );
    assert_eq!(git(&ai, &["rev-parse", "HEAD~1"]), before, "one commit");
    let commit = git(
        &ai,
        &["show", "--no-renames", "--name-status", "--format=%s"],
    );
    assert!(
        commit.starts_with("ai thread move repo.dev other.dev\n")
            && commit.contains("D\tprojects/repo/threads/dev/items.jsonl\n")
            && commit.contains("A\tprojects/other/threads/dev/items.jsonl\n"),
        "{commit}"
    );
    assert_eq!(git(&ai, &["status", "--porcelain"]), "");
    ok(
        s.ai(&["list"]),
        "No threads in this project. Create one: ai thread new <name>\n",
    );
    let o = s.cmd(&other).args(["list"]).output().unwrap();
    let list = stdout(&o);
    assert!(
        list.starts_with("dev   2 turns  2026-10-14 10:00\n  claude  s-1  attached  ")
            && list.contains("main  0 turns  -\n"),
        "{list}"
    );
    no_thread(s.hook(event("Stop", "s-1")));
    assert_eq!(
        fs::read(&transcript).unwrap(),
        bytes,
        "the transcript stays"
    );

    let o = s.cmd(&other).args(["resume", "dev"]).output().unwrap();
    assert_eq!(
        (code(&o), stdout(&o).as_str(), stderr(&o)),
        (
            0,
            "",
            format!(
                "Session s-1 ran in {}; resuming it in {}.\n",
                s.repo().display(),
                other.display()
            )
        )
    );
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=other.dev"]);
    assert_eq!(s.claude_dir(), other);
    // Resumed elsewhere, Claude Code goes on appending to the transcript where it is.
    let turn: String = ran_in(&talk(3, |k| format!("ask {k}")), &other)
        .lines()
        .skip(4)
        .map(|l| format!("{l}\n"))
        .collect();
    fs::OpenOptions::new()
        .append(true)
        .open(&transcript)
        .unwrap()
        .write_all(turn.as_bytes())
        .unwrap();
    synced(s.ai_at(&other, "s-1", &["sync"]));
    let list = stdout(&s.cmd(&other).args(["list"]).output().unwrap());
    assert!(list.starts_with("dev   3 turns  "), "{list}");
}

#[test]
fn move_refuses_with_its_reason_and_changes_nothing() {
    let s = Sandbox::new();
    let other = s.other();
    ok(
        s.cmd(&other).args(["new", "main"]).output().unwrap(),
        "Created thread main. Start it: ai thread resume main\n",
    );
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let ai = s.homes().repo;
    let before = git(&ai, &["log", "--format=%H"]);

    let no_project =
        |p: &str| format!("No project {p} in ~/ai/projects. Run `ai init` in its checkout.\n");
    for (args, err) in [
        (["repo.dev", "other.main"], "Thread other.main already exists.\n".into()),
        (
            ["repo.dev", "repo.x"],
            "repo.dev and repo.x are threads of one project. To rename it: ai thread rename dev x\n"
                .into(),
        ),
        (["repo.nope", "other"], "No thread repo.nope.\n".into()),
        (["nope.dev", "other"], no_project("nope")),
        (["repo.dev", "nope"], no_project("nope")),
        (["repo.dev", "nope.x"], no_project("nope")),
        (
            ["dev", "other"],
            "'dev' is not a thread's address: <project>.<thread>.\n".into(),
        ),
        (
            ["repo.dev", "other.a b"],
            "'a b' is not a thread name: letters, digits, '-' and '_'; <thread>.<child> for a child thread.\n".into(),
        ),
    ] {
        fails(s.ai(&[&["move"][..], &args].concat()), &err);
    }

    let agents = s.root.join("out/agents.json");
    fs::write(&agents, r#"[{"sessionId":"s-1","name":"repo.dev"}]"#).unwrap();
    fails(
        s.outside(&["move", "repo.dev", "other"]),
        "Thread dev's session claude s-1 (repo.dev) is running. End it, then try again.\n",
    );
    fs::remove_file(&agents).unwrap();
    assert_eq!(git(&ai, &["log", "--format=%H"]), before);

    ok(
        s.ai_at(&other, "s-1", &["attach", "main"]),
        "Attached to main.\n",
    );
    let before = git(&ai, &["log", "--format=%H"]);
    fails(
        s.outside(&["move", "repo.dev", "other"]),
        "Cannot move repo.dev: its session claude s-1 is attached to other.main too, and would \
         be attached to two threads there. Detach it from one of them first: ai thread detach \
         --harness claude --session s-1, run in that thread's project.\n",
    );
    assert_eq!(git(&ai, &["log", "--format=%H"]), before);
    assert_eq!(
        git(
            &ai,
            &["status", "--porcelain", "projects/repo", "projects/other"]
        ),
        ""
    );
    assert!(stdout(&s.ai(&["list"])).starts_with("dev  2 turns"));
    assert!(!ai.join("projects/other/threads/dev").exists());
}

/// A thread moved to another project goes by an address there, `other.<thread>` here, which Claude
/// Code cuts at 200 characters: a move to a name whose address is longer is refused before
/// anything is written.
#[test]
fn move_refuses_a_name_whose_address_claude_code_would_cut() {
    let s = Sandbox::new();
    let other = s.other();
    ok(
        s.cmd(&other).args(["new", "main"]).output().unwrap(),
        "Created thread main. Start it: ai thread resume main\n",
    );
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let ai = s.homes().repo;
    let before = git(&ai, &["log", "--format=%H"]);

    let over = "q".repeat(195);
    fails(
        s.outside(&["move", "repo.dev", &format!("other.{over}")]),
        &format!(
            "Claude Code cuts a session's name at 200 characters, and this thread's sessions \
             would be named other.{over}, 201 characters: its address, <project>.<thread>, the \
             name of the project's folder in ~/ai, a dot, then the thread's. Give the thread, or \
             the project's folder, a shorter name.\n"
        ),
    );
    assert_eq!(
        git(&ai, &["log", "--format=%H"]),
        before,
        "nothing committed"
    );
    assert_eq!(
        git(
            &ai,
            &["status", "--porcelain", "projects/repo", "projects/other"]
        ),
        ""
    );
    assert!(!ai.join("projects/other/threads").join(&over).exists());
    assert!(ai.join("projects/repo/threads/dev").is_dir());

    let fits = "f".repeat(194);
    let to = format!("other.{fits}");
    let o = s.outside(&["move", "repo.dev", &to]);
    assert_eq!(
        (code(&o), stdout(&o), stderr(&o)),
        (
            0,
            format!("Moved thread repo.dev to {to}.\n"),
            unread("dev", &to)
        )
    );
}

#[test]
fn move_names_the_settings_that_no_longer_apply_to_the_thread_and_those_that_now_do() {
    let s = Sandbox::new();
    let other = s.other();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let user = s.root.join("home/.ai/ai.toml");
    let project = s.repo().join("ai.toml");
    let private = s.homes().repo.join("projects/repo/ai.toml");
    let theirs = s.homes().repo.join("projects/other/ai.toml");
    let append = |p: &Path, text: &str| {
        let mut f = fs::OpenOptions::new().append(true).open(p).unwrap();
        f.write_all(text.as_bytes()).unwrap();
    };
    append(&user, "\n[threads.dev]\n\n[threads.lead]\n");
    append(&project, "\n[thread]\ndefault = \"dev\"\n\n[threads.dev]\n");
    fs::write(&private, "[threads.dev]\n").unwrap();
    fs::write(&theirs, "[threads.qa]\n\n[threads.lead]\n").unwrap();
    let files = [&user, &project, &private, &theirs];
    let texts: Vec<String> = files
        .iter()
        .map(|p| fs::read_to_string(p).unwrap())
        .collect();
    let line_of =
        |text: &str, needle: &str| text.lines().position(|l| l.contains(needle)).unwrap() + 1;

    let o = s.ai(&["move", "repo.dev", "other.lead"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), "Moved thread repo.dev to other.lead.\n");
    assert_eq!(
        stderr(&o),
        format!(
            "~/.ai/ai.toml:{}: [threads.dev] no longer applies to other.lead.\n\
             {}:{}: [threads.dev] no longer applies to other.lead.\n\
             ~/ai/projects/repo/ai.toml:1: [threads.dev] no longer applies to other.lead.\n\
             ~/.ai/ai.toml:{}: [threads.lead] applies to other.lead now.\n\
             ~/ai/projects/other/ai.toml:3: [threads.lead] applies to other.lead now.\n\
             Project other's own ai.toml, in its checkouts, was not read, as this ran outside \
             them: a [threads.lead] table there applies to other.lead now.\n\
             dev was project repo's default thread: ai thread resume there, given no thread, \
             finds none now.\n",
            line_of(&texts[0], "[threads.dev]"),
            project.display(),
            line_of(&texts[1], "[threads.dev]"),
            line_of(&texts[0], "[threads.lead]"),
        )
    );
    for (p, text) in files.iter().zip(&texts) {
        assert_eq!(&fs::read_to_string(p).unwrap(), text, "{}", p.display());
    }

    let o = s
        .cmd(&other)
        .args(["move", "other.lead", "repo"])
        .output()
        .unwrap();
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(stdout(&o), "Moved thread other.lead to repo.lead.\n");
    assert_eq!(
        stderr(&o),
        "~/ai/projects/other/ai.toml:3: [threads.lead] no longer applies to repo.lead.\n\
         Project repo's own ai.toml, in its checkouts, was not read, as this ran outside them: a \
         [threads.lead] table there applies to repo.lead now.\n",
        "the user's own table applies to a thread of that name in every project"
    );
}

/// A child thread, `<thread>.<child>`, is made only beside its parent, as a folder of its own
/// beside the parent's; it is read, listed, resumed, viewed and named by that whole name, and its
/// address splits at the first dot.
#[test]
fn a_child_thread_is_made_beside_its_parent_and_goes_by_its_whole_name() {
    let s = Sandbox::new();
    let ai = s.homes().repo;
    fails(
        s.ai(&["new", "coding.pair"]),
        "Thread coding.pair would be a child of thread coding, which this project does not have. \
         Create coding first: ai thread new coding\n",
    );
    assert!(!ai.join("projects/repo/threads/coding.pair").exists());
    for name in ["coding", "coding.pair"] {
        ok(
            s.ai(&["new", name]),
            &format!("Created thread {name}. Start it: ai thread resume {name}\n"),
        );
    }
    let child = "'coding.pair.x' is not a thread name: letters, digits, '-' and '_'; \
                 <thread>.<child> for a child thread.\n";
    fails(s.ai(&["new", "coding.pair.x"]), child);
    assert!(ai.join("projects/repo/threads/coding").is_dir());
    assert!(ai.join("projects/repo/threads/coding.pair").is_dir());
    ok(s.ai(&["session-name", "coding.pair"]), "repo.coding.pair\n");

    s.transcript("s-1", &ran_in(&talk(2, |k| format!("ask {k}")), &s.repo()));
    ok(
        s.ai_in("s-1", &["attach", "coding.pair"]),
        "Attached to coding.pair.\n",
    );
    assert_eq!(turn_ends(&s, "coding.pair").len(), 2);
    let zoom = stdout(&s.ai(&["zoom", "-t", "coding.pair", "1.0"]));
    assert!(zoom.contains("ask 1"), "{zoom}");
    ok(s.ai_in("s-1", &["zoom", "1.0"]), &zoom);

    let toml = s.repo().join("ai.toml");
    let project = fs::read_to_string(&toml).unwrap();
    fs::write(
        &toml,
        format!(
            "{project}\n[thread]\ndefault = \"coding.pair\"\n\n[threads.\"coding.pair\"]\ndescription = \"Checks coding.\"\n"
        ),
    )
    .unwrap();
    let list = stdout(&s.ai(&["list"]));
    assert!(
        list.starts_with("coding.pair  2 turns  2026-10-14 10:00  Checks coding.\n")
            && list.contains("coding       0 turns  -\n"),
        "{list}"
    );
    ok(s.ai(&["resume"]), "");
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.coding.pair"]);

    fs::write(
        &toml,
        format!("{project}\n[threads.coding.pair]\ndescription = \"Checks coding.\"\n"),
    )
    .unwrap();
    let line = project.lines().count() + 2;
    fails(
        s.ai(&["resume", "coding.pair"]),
        &format!(
            "{}:{line}: threads.coding.pair: a table inside thread coding's. For child thread \
             coding.pair, quote its name: [threads.\"coding.pair\"]\n",
            toml.display()
        ),
    );
}

/// A thread with child threads is not renamed, moved or removed while they are there, and a name
/// whose parent is not there is never given: by a rename, a move or a restore. Each refusal
/// changes nothing.
#[test]
fn a_child_thread_belongs_to_its_parent() {
    let s = Sandbox::new();
    let other = s.other();
    for name in ["coding", "coding.pair", "solo", "review"] {
        ok(
            s.ai(&["new", name]),
            &format!("Created thread {name}. Start it: ai thread resume {name}\n"),
        );
    }
    let ai = s.homes().repo;
    let before = git(&ai, &["log", "--format=%H"]);
    let one = |doing: &str| {
        format!(
            "Cannot {doing}: its child thread coding.pair would be left without it. Remove it, \
             or rename it to a name of its own, first.\n"
        )
    };
    fails(
        s.ai(&["rename", "coding", "dev"]),
        &one("rename thread coding"),
    );
    fails(
        s.ai(&["rename", "coding", "coding.x"]),
        &one("rename thread coding"),
    );
    fails(s.ai(&["remove", "coding"]), &one("remove thread coding"));
    fails(
        s.outside(&["move", "repo.coding", "other"]),
        &one("move repo.coding"),
    );
    fails(
        s.ai(&["rename", "solo", "solo.x"]),
        "Thread solo cannot become a child of itself: solo.x.\n",
    );
    fails(
        s.ai(&["rename", "review", "nope.review"]),
        "Thread nope.review would be a child of thread nope, which this project does not have. \
         Create nope first: ai thread new nope\n",
    );
    fails(
        s.outside(&["move", "repo.coding.pair", "other"]),
        "Thread other.coding.pair would be a child of thread other.coding, which does not exist. \
         Create it first: ai thread new coding, run in that project.\n",
    );
    fails(
        s.outside(&["move", "repo.review", "other.nope.review"]),
        "Thread other.nope.review would be a child of thread other.nope, which does not exist. \
         Create it first: ai thread new nope, run in that project.\n",
    );
    assert_eq!(git(&ai, &["log", "--format=%H"]), before);
    for name in ["coding", "coding.pair", "solo", "review"] {
        assert!(s.store().thread(name).unwrap().exists().unwrap(), "{name}");
    }

    ok(
        s.ai(&["rename", "review", "coding.check"]),
        "Renamed thread review to coding.check.\n",
    );
    fails(
        s.ai(&["remove", "coding"]),
        "Cannot remove thread coding: its child threads coding.check, coding.pair would be left \
         without it. Remove them, or rename each to a name of its own, first.\n",
    );
    ok(
        s.ai(&["rename", "coding.check", "check"]),
        "Renamed thread coding.check to check.\n",
    );

    ok(
        s.cmd(&other).args(["new", "coding"]).output().unwrap(),
        "Created thread coding. Start it: ai thread resume coding\n",
    );
    let o = s.outside(&["move", "repo.check", "other.coding.check"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    assert_eq!(
        stdout(&o),
        "Moved thread repo.check to other.coding.check.\n"
    );
    assert!(ai.join("projects/other/threads/coding.check").is_dir());

    ok(
        s.ai(&["remove", "coding.pair"]),
        "Removed thread coding.pair, which held nothing. Make it again: ai thread new \
         coding.pair\n",
    );
    ok(
        s.ai(&["remove", "coding"]),
        "Removed thread coding, which held nothing. Make it again: ai thread new coding\n",
    );
    fails(
        s.ai(&["new", "coding.pair"]),
        "Thread coding.pair would be a child of thread coding, which this project does not have. \
         Create coding first: ai thread new coding\n",
    );
}

/// A removed child thread is restored only beside its parent.
#[test]
fn a_child_thread_is_restored_only_beside_its_parent() {
    let s = Sandbox::new();
    for name in ["coding", "coding.pair"] {
        ok(
            s.ai(&["new", name]),
            &format!("Created thread {name}. Start it: ai thread resume {name}\n"),
        );
    }
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(
        s.ai_in("s-1", &["attach", "coding.pair"]),
        "Attached to coding.pair.\n",
    );
    ok(s.ai_in("s-1", &["detach"]), "Detached from coding.pair.\n");
    let child = s.ai(&["remove", "coding.pair"]);
    assert_eq!(code(&child), 0, "{}", stderr(&child));
    s.transcript("s-2", &talk(1, |k| format!("ask {k}")));
    ok(
        s.ai_in("s-2", &["attach", "coding"]),
        "Attached to coding.\n",
    );
    ok(s.ai_in("s-2", &["detach"]), "Detached from coding.\n");
    let parent = s.ai(&["remove", "coding"]);
    assert_eq!(code(&parent), 0, "{}", stderr(&parent));

    fails(
        restore(&s, &child),
        "Thread coding.pair would be a child of thread coding, which this project does not have. \
         Create coding first: ai thread new coding\n",
    );
    assert!(!s.store().thread("coding.pair").unwrap().exists().unwrap());
    ok(restore(&s, &parent), "Restored thread coding.\n");
    ok(restore(&s, &child), "Restored thread coding.pair.\n");
    assert_eq!(turn_ends(&s, "coding.pair").len(), 2);
}

/// A thread's view before its turns, and its turns.
fn head_and_turns(view: &str) -> (&str, &str) {
    view.split_once("\n## Turns\n").unwrap_or((view, ""))
}

/// A pair's view tells it its part, from its first session, however the session came to the
/// thread; its parent's view tells it of its pair while the pair is there. No other thread's
/// view, a child's included, says anything of a pair, nor does theirs to a reader elsewhere.
#[test]
fn a_pair_and_its_parent_are_each_told_their_part_in_their_views() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    let (pair, paired) = (
        "This thread is the pair of thread",
        "This thread has a pair",
    );
    ok(
        s.ai(&["new", "coding"]),
        "Created thread coding. Start it: ai thread resume coding\n",
    );
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(
        s.ai_in("s-1", &["attach", "coding"]),
        "Attached to coding.\n",
    );
    ok(
        s.ai(&["new", "coding.x"]),
        "Created thread coding.x. Start it: ai thread resume coding.x\n",
    );
    let alone = stdout(&s.ai_in("s-1", &["view"]));
    assert!(!alone.contains(paired), "no pair yet: {alone}");
    ok(
        s.ai(&["view", "coding.x"]),
        "Thread coding.x holds nothing yet.\n",
    );

    ok(
        s.ai(&["new", "coding.pair"]),
        "Created thread coding.pair. Start it: ai thread resume coding.pair\n",
    );
    let parent = stdout(&s.ai_in("s-1", &["view"]));
    let (head, turns) = head_and_turns(&parent);
    assert_eq!(
        turns,
        head_and_turns(&alone).1,
        "the turns are as they were"
    );
    insta::assert_snapshot!("parent_view_head", head);
    let whole = stdout(&s.top(Some("s-1"), &["view", "--whole"]));
    assert!(whole.contains(&format!("{head}\n## Turns\n")), "{whole}");
    ok(
        s.ai(&["view", "coding.x"]),
        "Thread coding.x holds nothing yet.\n",
    );

    ok(s.ai(&["resume", "coding.pair"]), "");
    let id = s.argv()[1].clone();
    let start = s.hook(started(&id, "startup"));
    let empty = view_of(&start, "SessionStart", "coding.pair");
    assert!(
        empty.ends_with("\nThe thread holds nothing yet.\n"),
        "{empty}"
    );
    insta::assert_snapshot!("pair_view_empty", empty);
    ok(s.ai_in(&id, &["view"]), &empty);
    for o in [
        s.ai(&["view", "coding.pair"]),
        s.ai_in("s-1", &["view", "coding.pair"]),
    ] {
        ok(o, "Thread coding.pair holds nothing yet.\n");
    }
    let whole = stdout(&s.top(Some(&id), &["view", "--whole"]));
    assert!(whole.contains(&format!("\n{empty}")), "{whole}");

    s.transcript("s-2", &talk(1, |k| format!("check {k}")));
    ok(
        s.ai_in("s-2", &["attach", "coding.pair"]),
        "Attached to coding.pair.\n",
    );
    let checked = stdout(&s.ai_in("s-2", &["view"]));
    let (head, turns) = head_and_turns(&checked);
    assert_eq!(
        head,
        empty.replace("\nThe thread holds nothing yet.\n", ""),
        "{checked}"
    );
    assert!(turns.contains("|user: check 0"), "{checked}");
    assert!(!head.contains(paired) && !parent.contains(pair));

    for (o, theirs) in [
        (s.ai_in("s-2", &["view", "coding"]), &parent),
        (s.ai(&["view", "coding"]), &parent),
        (s.ai_in("s-1", &["view", "coding.pair"]), &checked),
        (s.ai(&["view", "coding.pair"]), &checked),
    ] {
        let view = stdout(&o);
        let (head, turns) = head_and_turns(&view);
        assert!(!head.contains(pair) && !head.contains(paired), "{view}");
        assert_eq!(turns, head_and_turns(theirs).1);
    }
}

/// A thread's view tells a session attached to it that the conversation is its own, at its start
/// and at a fold too; any other reader, that it is another agent's, with commands that read that
/// thread from where the reader is.
#[test]
fn a_view_tells_a_reader_elsewhere_whose_the_thread_is() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    for (session, name) in [("s-1", "dev"), ("s-2", "other")] {
        s.transcript(session, &talk(2, |k| format!("{name} {k}")));
        assert_eq!(code(&s.ai(&["new", name])), 0);
        assert_eq!(code(&s.ai_in(session, &["attach", name])), 0);
    }

    let own = view_of(&s.hook(event("Fold", "s-1")), "Fold", "dev");
    let its =
        "# Thread `dev`\n\nThis is the thread `dev`: your conversation with the user so far,\n";
    assert!(own.starts_with(its), "{own}");
    assert!(
        own.contains("`ai thread grep -i <pattern>`") && own.contains("`ai thread zoom 8+4`"),
        "{own}"
    );
    ok(s.ai_in("s-1", &["view"]), &own);
    ok(s.ai_in("s-1", &["view", "dev"]), &own);
    let path = s.transcript("s-1", &talk(2, |k| format!("dev {k}")));
    let folded = s.top(
        None,
        &[
            "view",
            "--whole",
            "--harness",
            "claude",
            "--session",
            "s-1",
            "--transcript",
            path.to_str().unwrap(),
        ],
    );
    assert!(
        stdout(&folded).contains(&format!("\n{own}")),
        "as /fold asks for it: {folded:?}"
    );
    ok(s.ai(&["resume", "dev", "--new"]), "");
    let id = s.argv()[1].clone();
    let start = s.hook(started(&id, "startup"));
    assert_eq!(view_of(&start, "SessionStart", "dev"), own);

    let other = stdout(&s.ai_in("s-2", &["view", "dev"]));
    let (head, turns) = head_and_turns(&other);
    insta::assert_snapshot!("view_head_elsewhere", head);
    assert_eq!(turns, head_and_turns(&own).1);
    ok(s.ai_in("s-3", &["view", "dev"]), &other);
    ok(s.ai(&["view", "dev"]), &other);
    for session in [Some("s-2"), Some("s-3"), None] {
        let whole = stdout(&s.top(session, &["view", "dev", "--whole"]));
        assert!(
            whole.contains(&format!("\n{other}")),
            "{session:?}: {whole}"
        );
    }

    let zoom = stdout(&s.ai_in("s-1", &["zoom", "0"]));
    ok(s.ai_in("s-2", &["zoom", "-t", "dev", "0"]), &zoom);
    let grep = stdout(&s.ai_in("s-2", &["grep", "-t", "dev", "-i", "DEV"]));
    assert!(grep.contains("1.0|user: dev 1"), "{grep}");
}

/// `ai view` of a thread that holds nothing, read from elsewhere, still lists the project's
/// threads, then says so, whether the thread has a pair, is one or neither.
/// The thread's own session gets the memory alone.
#[test]
fn ai_view_says_of_a_thread_read_from_elsewhere_that_it_holds_nothing() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    let whole = |session: Option<&str>, args: &[&str]| {
        let o = s.top(session, &[&["view", "--whole"][..], args].concat());
        assert_eq!((code(&o), stderr(&o).as_str()), (0, ""), "{args:?}");
        stdout(&o)
    };
    let memory = whole(None, &[]);
    let memory = memory.strip_suffix("You are awake.\n").expect(&memory);

    assert_eq!(code(&s.ai(&["new", "lone"])), 0);
    assert_eq!(
        whole(None, &["lone"]),
        format!("{memory}\nThread lone holds nothing yet.\n\nYou are awake.\n"),
        "no list with one thread"
    );

    for name in ["dev", "dev.pair", "paired", "paired.pair"] {
        assert_eq!(code(&s.ai(&["new", name])), 0, "{name}");
    }
    s.transcript("s-1", &talk(2, |k| format!("dev {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    for session in [Some("s-1"), Some("s-2"), None] {
        for name in ["lone", "dev.pair", "paired", "paired.pair"] {
            let view = whole(session, &[name]);
            let rest = view.strip_prefix(memory).expect(&view);
            assert!(rest.starts_with("\n# Threads\n\n"), "{session:?}: {rest}");
            for listed in ["lone", "dev", "dev.pair", "paired", "paired.pair"] {
                assert!(rest.contains(&format!(" {listed} ")), "{listed}: {rest}");
            }
            assert!(
                rest.ends_with(&format!(
                    "\n\nThread {name} holds nothing yet.\n\nYou are awake.\n"
                )),
                "{session:?}: {rest}"
            );
        }
    }

    ok(s.ai(&["resume", "lone"]), "");
    let own = s.argv()[1].clone();
    ok(s.ai_in(&own, &["view"]), "Thread lone holds nothing yet.\n");
    for args in [&[][..], &["lone"]] {
        assert_eq!(
            whole(Some(&own), args),
            format!("{memory}You are awake.\n"),
            "the thread's own session gets the memory alone, as /fold reads it: {args:?}"
        );
    }
}

/// A pair with no description of its own is listed as its parent's pair.
#[test]
fn a_pair_without_a_description_is_listed_as_its_parent_s() {
    let s = Sandbox::new();
    assert_eq!(code(&s.top(None, &["init"])), 0);
    for name in ["coding", "coding.pair", "coding.x"] {
        assert_eq!(code(&s.ai(&["new", name])), 0, "{name}");
    }
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(
        s.ai_in("s-1", &["attach", "coding"]),
        "Attached to coding.\n",
    );
    let list = stdout(&s.ai(&["list"]));
    insta::assert_snapshot!("pair_listed", list);
    let view = stdout(&s.top(Some("s-1"), &["view", "--whole"]));
    let (_, rest) = view.split_once("\n# Threads\n").expect(&view);
    let (threads, _) = rest.split_once("\n# Thread `coding`\n").expect(rest);
    insta::assert_snapshot!("pair_in_threads", format!("# Threads\n{threads}"));

    let toml = s.repo().join("ai.toml");
    let project = fs::read_to_string(&toml).unwrap();
    fs::write(
        &toml,
        format!("{project}\n[threads.\"coding.pair\"]\ndescription = \"Checks coding.\"\n"),
    )
    .unwrap();
    let own = stdout(&s.ai(&["list"]));
    assert_eq!(own, list.replace("pair of coding", "Checks coding."));
}

/// `pair-name` prints the name of the other side's sessions: a thread's pair's, a pair's
/// thread's; with `--running`, JSON that also says whether one of them runs. A thread with no
/// pair, or a child that is no pair, exits 4, saying why, which the plugin goes by; an unattached
/// session, unnamed, exits 3.
#[test]
fn pair_name_names_the_other_side_s_sessions() {
    let s = Sandbox::new();
    for name in ["coding", "coding.x"] {
        assert_eq!(code(&s.ai(&["new", name])), 0, "{name}");
    }
    unpaired(
        s.ai(&["pair-name", "coding"]),
        "Thread coding has no pair. Create it: ai thread new coding.pair\n",
    );
    unpaired(
        s.ai(&["pair-name", "coding.x"]),
        "Thread coding.x has no pair: it is a child thread, and not a pair itself.\n",
    );
    fails(
        s.ai(&["pair-name", "nope"]),
        "No thread nope in this project. Create it: ai thread new nope\n",
    );
    ok(
        s.ai(&["new", "coding.pair"]),
        "Created thread coding.pair. Start it: ai thread resume coding.pair\n",
    );
    ok(s.ai(&["pair-name", "coding"]), "repo.coding.pair\n");
    ok(s.ai(&["pair-name", "coding.pair"]), "repo.coding\n");

    unattached(s.ai(&["pair-name"]));
    unattached(s.ai_in("s-1", &["pair-name"]));
    unattached(s.ai_in("s-1", &["pair-name", "--running"]));
    s.transcript("s-1", &talk(1, |k| format!("ask {k}")));
    ok(
        s.ai_in("s-1", &["attach", "coding"]),
        "Attached to coding.\n",
    );
    s.transcript("s-2", &talk(1, |k| format!("check {k}")));
    ok(
        s.ai_in("s-2", &["attach", "coding.pair"]),
        "Attached to coding.pair.\n",
    );
    ok(s.ai_in("s-1", &["pair-name"]), "repo.coding.pair\n");
    ok(s.ai_in("s-2", &["pair-name"]), "repo.coding\n");
    ok(
        s.ai(&["pair-name", "--harness", "claude", "--session", "s-2"]),
        "repo.coding\n",
    );
    ok(
        s.ai_in("s-2", &["pair-name", "coding"]),
        "repo.coding.pair\n",
    );

    let agents = s.root.join("out/agents.json");
    let pair = r#"{"thread":"coding.pair","name":"repo.coding.pair","running":false}"#;
    ok(
        s.ai_in("s-1", &["pair-name", "--running"]),
        &format!("{pair}\n"),
    );
    fs::write(
        &agents,
        r#"[{"sessionId":"s-2","name":"repo.coding.pair"}]"#,
    )
    .unwrap();
    ok(
        s.ai_in("s-1", &["pair-name", "--running"]),
        &format!("{}\n", pair.replace("false", "true")),
    );
    ok(
        s.ai_in("s-1", &["pair-name", "--running", "coding.pair"]),
        "{\"thread\":\"coding\",\"name\":\"repo.coding\",\"running\":false}\n",
    );
    fs::write(s.root.join("out/agents.fail"), "").unwrap();
    fails(
        s.ai_in("s-1", &["pair-name", "--running"]),
        "Cannot tell whether thread coding.pair's sessions are running: claude agents --json \
         failed: boom.\n",
    );
    fs::remove_file(s.root.join("out/agents.fail")).unwrap();
    ok(
        s.ai(&["detach", "--harness", "claude", "--session", "s-2"]),
        "Detached from coding.pair.\n",
    );
    // A session detached from the pair is not the pair's, though it runs.
    ok(
        s.ai_in("s-1", &["pair-name", "--running"]),
        &format!("{pair}\n"),
    );

    // As the plugin asks: of the session's own thread, unnamed.
    s.transcript("s-3", &talk(1, |k| format!("look {k}")));
    ok(
        s.ai_in("s-3", &["attach", "coding.x"]),
        "Attached to coding.x.\n",
    );
    for args in [&["pair-name"][..], &["pair-name", "--running"]] {
        unpaired(
            s.ai_in("s-3", args),
            "Thread coding.x has no pair: it is a child thread, and not a pair itself.\n",
        );
    }
}

#[test]
fn rename_waits_for_a_running_summariser() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let dev = s.store().thread("dev").unwrap();
    let summarising = dev.try_lock().unwrap().expect("free");
    let mut child = s
        .cmd(&s.repo())
        .args(["rename", "dev", "reviewer"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    io::BufRead::read_line(
        &mut io::BufReader::new(child.stderr.take().unwrap()),
        &mut line,
    )
    .unwrap();
    assert_eq!(line, "Waiting for thread dev's summariser to finish.\n");
    assert!(dev.exists().unwrap());
    drop(summarising);
    let o = child.wait_with_output().unwrap();
    assert_eq!(code(&o), 0);
    assert_eq!(stdout(&o), "Renamed thread dev to reviewer.\n");
    assert!(!dev.exists().unwrap());
}

#[test]
fn list_tells_the_files_a_session_read_that_no_longer_hold_it() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(
        s.ai_in("s-1", &["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let line = |session: &str| {
        let o = s.ai_in(session, &["list"]);
        assert_eq!((code(&o), stderr(&o).as_str()), (0, ""));
        stdout(&o)
            .lines()
            .find(|l| l.contains(&format!("  {session}  ")))
            .unwrap()
            .to_owned()
    };
    assert!(line("s-1").ends_with("this session"), "{}", line("s-1"));

    let gone = s.transcript("s-2", &talk(1, |_| "brief".into()));
    ok(s.ai_in("s-2", &["attach", "dev"]), "Attached to dev.\n");
    fs::remove_file(&gone).unwrap();
    let o = s.ai_in("s-2", &["sync"]);
    assert_eq!(code(&o), 0);
    assert!(
        stderr(&o).starts_with(&format!(
            "Thread dev: {} is gone; this thread read ",
            gone.display()
        )) && stderr(&o)
            .ends_with(" of it. `ai thread backup` tells whether the backup holds them.\n"),
        "{}",
        stderr(&o)
    );
    // A turn's end tells it in the hook's answer, not on stderr.
    assert_eq!(
        answer(&s.hook(event("Stop", "s-2")))["hookSpecificOutput"]["told"],
        json!([stderr(&o).trim_end()])
    );
    assert!(
        line("s-2").ends_with("this session  1 file changed or gone"),
        "{}",
        line("s-2")
    );
    assert!(line("s-1").ends_with("this session"), "{}", line("s-1"));
    assert!(
        stdout(&s.ai(&["list"])).ends_with(
            "Files changed or gone: `ai thread backup` tells whether the backup holds what was \
             read of them.\n"
        ),
        "{}",
        stdout(&s.ai(&["list"]))
    );
}

#[test]
fn list_goes_on_past_a_thread_whose_source_records_cannot_be_read() {
    let s = Sandbox::new();
    s.transcript("s-1", &talk(1, |_| "ask".into()));
    for name in ["dev", "other"] {
        s.ai(&["new", name]);
    }
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let sources = s.store().dir().join("threads/other/sources.jsonl");
    fs::write(&sources, "{\"harness\":\"claude\",\"hash\":\"abc\"}\n").unwrap();

    let o = s.ai(&["list"]);
    assert_eq!(code(&o), 1, "the listing fails");
    assert!(
        stderr(&o).starts_with("Thread other: source record 1 is corrupt"),
        "{}",
        stderr(&o)
    );
    let out = stdout(&o);
    assert!(
        out.contains("dev    1 turn") && out.contains("other  0 turns"),
        "{out}"
    );
    assert!(out.contains("  claude  s-1  attached"), "{out}");
}

#[test]
fn resume_refuses_a_damaged_transcript_and_restores_it_only_when_asked() {
    let s = Sandbox::new();
    let config = s.root.join("home/.ai/ai.toml");
    let mut settings = fs::read_to_string(&config).unwrap();
    settings.push_str(&format!(
        "[backup]\nextra-folders = [\"{}\"]\n",
        s.root.join("claude/projects").display()
    ));
    fs::write(&config, settings).unwrap();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let text = ran_in(&talk(2, |k| format!("ask {k}")), &s.repo());
    let transcript = s.transcript("s-1", &text);
    let artifact = transcript.with_extension("").join("tool-results/out.txt");
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    fs::write(&artifact, "kept\n").unwrap();
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let o = s.top(None, &["backup", "run"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    // The file grew after the thread read it; what comes back is the file as last backed up.
    let grown = format!("{text}{{\"type\":\"future-event\"}}\n");
    fs::write(&transcript, &grown).unwrap();
    let o = s.top(None, &["backup", "run"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    fs::remove_file(&transcript).unwrap();

    // Gone: refused, saying the backup holds it; put back only when asked.
    let o = s.ai(&["resume", "dev"]);
    assert_eq!(
        (code(&o), stderr(&o)),
        (
            1,
            format!(
                "Cannot resume dev: {}, a file of session s-1, is gone; the thread read {} of \
                 it.\nThe backup holds what the thread read. Put it back, then resume: ai thread \
                 resume dev --restore\nStart a new session instead: ai thread resume dev --new\n",
                transcript.display(),
                human(text.len() as u64)
            )
        )
    );
    assert!(!transcript.exists(), "nothing is put back unasked");
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
    let o = s.ai(&["resume", "dev", "--restore"]);
    assert_eq!(
        (code(&o), stderr(&o).as_str()),
        (0, "Brought 1 file of session s-1 back from the backup.\n")
    );
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);
    assert_eq!(fs::read_to_string(&transcript).unwrap(), grown);
    assert_eq!(fs::read_to_string(&artifact).unwrap(), "kept\n");

    // Emptied, as a crash leaves it: refused; --restore sets the empty file aside first.
    fs::write(&transcript, "").unwrap();
    let o = s.ai(&["resume", "dev"]);
    let e = stderr(&o);
    assert_eq!(code(&o), 1, "{e}");
    assert!(
        e.starts_with(&format!(
            "Cannot resume dev: {}, a file of session s-1, is empty; the thread read ",
            transcript.display()
        )) && e.contains("ai thread resume dev --restore\n"),
        "{e}"
    );
    let aside = PathBuf::from(format!("{}.damaged", transcript.display()));
    let o = s.ai(&["resume", "dev", "--restore"]);
    assert_eq!(
        (code(&o), stderr(&o)),
        (
            0,
            format!(
                "Set {} aside as {}.\nBrought 1 file of session s-1 back from the backup.\n",
                transcript.display(),
                aside.display()
            )
        )
    );
    assert_eq!(fs::read_to_string(&transcript).unwrap(), grown);
    assert_eq!(
        fs::read_to_string(&aside).unwrap(),
        "",
        "the damaged file is kept"
    );
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);

    // Bytes no snapshot holds can't come back: refused, saying why, and nothing starts.
    s.ai(&["new", "other"]);
    let never = s.transcript("s-2", &ran_in(&talk(1, |_| "later".into()), &s.repo()));
    ok(s.ai_in("s-2", &["attach", "other"]), "Attached to other.\n");
    fs::remove_file(&never).unwrap();
    let o = s.ai(&["resume", "other"]);
    let e = stderr(&o);
    assert_eq!(code(&o), 1, "{e}");
    assert!(
        e.contains("\nIt can't be put back: the backup does not hold the ")
            && e.ends_with(&format!(
                " this thread read of {}.\nStart a new session instead: ai thread resume other \
                 --new\n",
                never.display()
            )),
        "{e}"
    );
    let o = s.ai(&["resume", "other", "--restore"]);
    assert_eq!(code(&o), 1, "{}", stderr(&o));
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
}

/// A sandbox whose backup takes in Claude Code's transcripts, with thread dev attached to session
/// s-1, whose transcript and a file of its companion folder were backed up after the thread read
/// them: the transcript, the companion file, and what the thread read of the transcript.
fn backed_up_session() -> (Sandbox, PathBuf, PathBuf, String) {
    let s = Sandbox::new();
    let config = s.root.join("home/.ai/ai.toml");
    let mut settings = fs::read_to_string(&config).unwrap();
    settings.push_str(&format!(
        "[backup]\nextra-folders = [\"{}\"]\n",
        s.root.join("claude/projects").display()
    ));
    fs::write(&config, settings).unwrap();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let text = ran_in(&talk(2, |k| format!("ask {k}")), &s.repo());
    let transcript = s.transcript("s-1", &text);
    let artifact = transcript.with_extension("").join("tool-results/out.txt");
    fs::create_dir_all(artifact.parent().unwrap()).unwrap();
    fs::write(&artifact, "kept\n").unwrap();
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let o = s.top(None, &["backup", "run"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    (s, transcript, artifact, text)
}

/// `p` with `.damaged` added to its name, where a restore sets a damaged file aside.
fn damaged(p: &Path) -> PathBuf {
    PathBuf::from(format!("{}.damaged", p.display()))
}

#[test]
fn restore_sets_aside_and_brings_back_every_damaged_file_of_the_session() {
    let (s, transcript, artifact, text) = backed_up_session();
    fs::write(&transcript, "damaged transcript\n").unwrap();
    fs::write(&artifact, "changed\n").unwrap();

    // The companion file sorts before the transcript: it is named first, the other counted.
    fails(
        s.ai(&["resume", "dev"]),
        &format!(
            "Cannot resume dev: {}, a file of session s-1, no longer begins with the {} the \
             thread read, and 1 more of it no longer hold what it read.\nThe backup holds what \
             the thread read. Put it back, then resume: ai thread resume dev --restore\nStart a \
             new session instead: ai thread resume dev --new\n",
            artifact.display(),
            human(5)
        ),
    );
    assert_eq!(
        fs::read_to_string(&transcript).unwrap(),
        "damaged transcript\n"
    );
    assert!(!damaged(&transcript).exists() && !damaged(&artifact).exists());

    let o = s.ai(&["resume", "dev", "--restore"]);
    assert_eq!(
        (code(&o), stderr(&o)),
        (
            0,
            format!(
                "Set {} aside as {}.\nSet {} aside as {}.\nBrought 2 files of session s-1 back \
                 from the backup.\n",
                artifact.display(),
                damaged(&artifact).display(),
                transcript.display(),
                damaged(&transcript).display()
            )
        )
    );
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);
    assert_eq!(fs::read_to_string(&transcript).unwrap(), text);
    assert_eq!(fs::read_to_string(&artifact).unwrap(), "kept\n");
    assert_eq!(
        fs::read_to_string(damaged(&transcript)).unwrap(),
        "damaged transcript\n",
        "each damaged file is kept"
    );
    assert_eq!(fs::read_to_string(damaged(&artifact)).unwrap(), "changed\n");
}

#[test]
fn restore_goes_to_the_remote_when_the_local_repository_is_damaged() {
    let (s, transcript, _, text) = backed_up_session();
    let ai = s.root.join("home/.ai");
    let remote = s.root.join("remote");
    let mut settings = fs::read_to_string(ai.join("ai.toml")).unwrap();
    settings.push_str(&format!(
        "[backup.remote]\nrepository = \"{}\"\npassword-command = \"echo remote-password\"\n",
        remote.display()
    ));
    fs::write(ai.join("ai.toml"), settings).unwrap();
    let o = s.top(None, &["backup", "run"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
    fs::remove_dir_all(ai.join("backup/data")).unwrap();
    fs::remove_file(&transcript).unwrap();

    // Nothing is lost, and the damage is told.
    let told = "Read from the remote repository, since the local one failed: restic ";
    let o = s.ai(&["backup"]);
    assert_eq!(code(&o), 1, "{}", stdout(&o));
    assert!(!stdout(&o).contains("lost"), "{}", stdout(&o));
    assert!(stderr(&o).starts_with(told), "{}", stderr(&o));
    let o = s.ai(&["resume", "dev", "--restore"]);
    let e = stderr(&o);
    assert_eq!(code(&o), 0, "{e}");
    assert!(e.starts_with(told), "{e}");
    assert!(
        e.ends_with("Brought 1 file of session s-1 back from the backup.\n"),
        "{e}"
    );
    assert_eq!(fs::read_to_string(&transcript).unwrap(), text);

    // With both damaged, each is named, and the bytes are not said to be in neither.
    fs::remove_dir_all(remote.join("data")).unwrap();
    fs::remove_dir_all(s.root.join("home/.cache")).unwrap();
    fs::remove_file(&transcript).unwrap();
    let e = stderr(&s.ai(&["resume", "dev"]));
    assert!(e.contains("It can't be put back: restic "), "{e}");
    for repo in [ai.join("backup"), remote] {
        assert!(e.contains(&format!("on {}", repo.display())), "{e}");
    }
}

#[test]
fn restore_never_sets_a_file_aside_over_an_earlier_copy_and_loses_nothing_when_it_stops() {
    let (s, transcript, artifact, text) = backed_up_session();
    // An earlier restore's copy of the transcript is still there.
    fs::write(damaged(&transcript), "earlier copy\n").unwrap();
    fs::write(&transcript, "damaged transcript\n").unwrap();
    fs::write(&artifact, "changed\n").unwrap();

    let o = s.ai(&["resume", "dev", "--restore"]);
    let e = stderr(&o);
    assert_eq!(code(&o), 1, "{e}");
    assert!(e.contains(&transcript.display().to_string()), "{e}");
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
    assert_eq!(
        fs::read_to_string(damaged(&transcript)).unwrap(),
        "earlier copy\n",
        "the earlier copy is not overwritten"
    );
    assert_eq!(
        fs::read_to_string(&transcript).unwrap(),
        "damaged transcript\n",
        "the transcript stays where it is"
    );
    // The companion file, first in order, was set aside before the transcript stopped it, and
    // is not brought back.
    assert!(!artifact.exists());
    assert_eq!(fs::read_to_string(damaged(&artifact)).unwrap(), "changed\n");

    // With the earlier copy moved away, a second restore finishes: the companion file, now
    // gone, is brought back with nothing set aside, and its copy stays.
    let older = s.root.join("older");
    fs::rename(damaged(&transcript), &older).unwrap();
    let o = s.ai(&["resume", "dev", "--restore"]);
    assert_eq!(
        (code(&o), stderr(&o)),
        (
            0,
            format!(
                "Set {} aside as {}.\nBrought 2 files of session s-1 back from the backup.\n",
                transcript.display(),
                damaged(&transcript).display()
            )
        )
    );
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);
    assert_eq!(fs::read_to_string(&transcript).unwrap(), text);
    assert_eq!(fs::read_to_string(&artifact).unwrap(), "kept\n");
    assert_eq!(
        fs::read_to_string(damaged(&transcript)).unwrap(),
        "damaged transcript\n"
    );
    assert_eq!(fs::read_to_string(damaged(&artifact)).unwrap(), "changed\n");
    assert_eq!(fs::read_to_string(&older).unwrap(), "earlier copy\n");
}

#[test]
fn restore_that_cannot_write_a_file_back_keeps_what_it_set_aside() {
    use std::os::unix::fs::PermissionsExt;
    let (s, transcript, artifact, text) = backed_up_session();
    fs::write(&transcript, "damaged transcript\n").unwrap();
    fs::remove_file(&artifact).unwrap();
    let folder = artifact.parent().unwrap();
    fs::set_permissions(folder, fs::Permissions::from_mode(0o555)).unwrap();

    // The companion file, first in order, can't be written back: the transcript was set aside
    // already and stays aside.
    let o = s.ai(&["resume", "dev", "--restore"]);
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
    let e = stderr(&o);
    assert_eq!(code(&o), 1, "{e}");
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
    assert!(!artifact.exists() && !transcript.exists());
    assert_eq!(
        fs::read_to_string(damaged(&transcript)).unwrap(),
        "damaged transcript\n"
    );
    assert_eq!(
        fs::read_dir(folder).unwrap().count(),
        0,
        "no temporary file is left behind"
    );

    let o = s.ai(&["resume", "dev", "--restore"]);
    assert_eq!(
        (code(&o), stderr(&o).as_str()),
        (0, "Brought 2 files of session s-1 back from the backup.\n")
    );
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);
    assert_eq!(fs::read_to_string(&transcript).unwrap(), text);
    assert_eq!(fs::read_to_string(&artifact).unwrap(), "kept\n");
    assert_eq!(
        fs::read_to_string(damaged(&transcript)).unwrap(),
        "damaged transcript\n",
        "the copy set aside before the failure is kept"
    );
}

#[test]
fn restore_without_a_backup_moves_nothing_and_with_nothing_damaged_just_resumes() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let text = ran_in(&talk(2, |k| format!("ask {k}")), &s.repo());
    let transcript = s.transcript("s-1", &text);
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");

    ok(s.ai(&["resume", "dev", "--restore"]), "");
    assert_eq!(s.argv(), ["--resume", "s-1", "--name=repo.dev"]);

    fs::write(&transcript, "damaged transcript\n").unwrap();
    let o = s.ai(&["resume", "dev", "--restore"]);
    let e = stderr(&o);
    assert_eq!(code(&o), 1, "{e}");
    assert!(
        e.contains("there is no backup to bring it back from: `ai backup run` makes one"),
        "{e}"
    );
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
    assert_eq!(
        fs::read_to_string(&transcript).unwrap(),
        "damaged transcript\n"
    );
    assert!(!damaged(&transcript).exists(), "nothing is set aside");
}

#[test]
#[ignore = "bug: a --restore that stops partway does not say which files it set aside as \
            .damaged, and a set-aside blocked by an earlier .damaged copy names the file, not \
            the copy in its way"]
fn a_restore_that_stops_partway_says_what_it_set_aside_and_what_is_in_its_way() {
    use std::os::unix::fs::PermissionsExt;
    let (s, transcript, artifact, _) = backed_up_session();
    fs::write(&transcript, "damaged transcript\n").unwrap();
    fs::remove_file(&artifact).unwrap();
    let folder = artifact.parent().unwrap();
    fs::set_permissions(folder, fs::Permissions::from_mode(0o555)).unwrap();
    let o = s.ai(&["resume", "dev", "--restore"]);
    fs::set_permissions(folder, fs::Permissions::from_mode(0o755)).unwrap();
    let e = stderr(&o);
    assert_eq!(code(&o), 1, "{e}");
    assert!(
        e.contains(&format!(
            "Set {} aside as {}.",
            transcript.display(),
            damaged(&transcript).display()
        )),
        "the transcript was moved: say where: {e}"
    );

    let (s, transcript, artifact, _) = backed_up_session();
    fs::write(damaged(&transcript), "earlier copy\n").unwrap();
    fs::write(&transcript, "damaged transcript\n").unwrap();
    fs::write(&artifact, "changed\n").unwrap();
    let o = s.ai(&["resume", "dev", "--restore"]);
    let e = stderr(&o);
    assert_eq!(code(&o), 1, "{e}");
    assert!(
        e.contains(&format!(
            "Set {} aside as {}.",
            artifact.display(),
            damaged(&artifact).display()
        )),
        "the companion file was moved: say where: {e}"
    );
    assert!(
        e.contains(&damaged(&transcript).display().to_string()),
        "name the earlier copy that is in the way: {e}"
    );
}

#[test]
fn resume_refuses_a_session_whose_record_names_no_transcript() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    s.transcript("s-1", &ran_in(&talk(2, |k| format!("ask {k}")), &s.repo()));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    // The session's newest record, as a harness that names no transcript leaves it.
    let sessions = s.store().dir().join("threads/dev/sessions.jsonl");
    let last = fs::read_to_string(&sessions)
        .unwrap()
        .lines()
        .last()
        .unwrap()
        .to_owned();
    let mut track: Value = serde_json::from_str(&last).unwrap();
    assert!(track["tip"].is_u64(), "{track}");
    track["transcript"] = Value::Null;
    let mut f = File::options().append(true).open(&sessions).unwrap();
    writeln!(f, "{track}").unwrap();

    fails(
        s.ai(&["resume", "dev"]),
        "Cannot resume dev: session s-1 has no transcript.\nStart a new session instead: ai \
         thread resume dev --new\n",
    );
    assert!(
        !s.root.join("out/argv").exists(),
        "Claude Code did not start"
    );
}

#[test]
fn restore_refuses_while_a_thread_has_the_name_and_keeps_that_thread_whole() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let removed = s.ai(&["remove", "dev"]);
    assert_eq!(code(&removed), 0, "{}", stderr(&removed));
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    s.transcript("s-2", &talk(5, |k| format!("later {k}")));
    ok(s.ai_in("s-2", &["attach", "dev"]), "Attached to dev.\n");
    let ai = s.homes().repo;
    let before = git(&ai, &["log", "--format=%H"]);

    fails(
        restore(&s, &removed),
        "Thread dev exists in this project, and restoring would replace it. Rename it first: ai \
         thread rename dev <new name>\n",
    );
    assert_eq!(turn_ends(&s, "dev").len(), 5);
    assert_eq!(git(&ai, &["log", "--format=%H"]), before);
    s.transcript("s-2", &talk(6, |k| format!("later {k}")));
    synced(s.ai_in("s-2", &["sync"]));
    assert_eq!(turn_ends(&s, "dev").len(), 6);

    ok(
        s.ai(&["rename", "dev", "newer"]),
        "Renamed thread dev to newer.\n",
    );
    ok(restore(&s, &removed), "Restored thread dev.\n");
    assert_eq!(turn_ends(&s, "dev").len(), 2);
    assert_eq!(turn_ends(&s, "newer").len(), 6);
    synced(s.ai_in("s-1", &["sync"]));
    synced(s.ai_in("s-2", &["sync"]));
}

#[test]
fn restore_leaves_a_session_attached_elsewhere_where_it_is() {
    let s = Sandbox::new();
    for name in ["dev", "two"] {
        ok(
            s.ai(&["new", name]),
            &format!("Created thread {name}. Start it: ai thread resume {name}\n"),
        );
    }
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let removed = s.ai(&["remove", "dev"]);
    assert_eq!(code(&removed), 0, "{}", stderr(&removed));
    ok(s.ai_in("s-1", &["attach", "two"]), "Attached to two.\n");

    let o = restore(&s, &removed);
    assert_eq!(
        (code(&o), stdout(&o).as_str(), stderr(&o).as_str()),
        (
            0,
            "Restored thread dev.\n",
            "Session claude s-1 is attached to two now, so dev holds it detached.\n"
        )
    );
    synced(s.ai_in("s-1", &["sync"]));
    ok(s.ai_in("s-1", &["detach"]), "Detached from two.\n");
}

#[test]
fn restore_brings_back_every_file_in_the_folders_a_thread_holds() {
    use std::os::unix::fs::PermissionsExt;

    /// Every file under `dir`, by its path relative to `dir`, with its bytes and permissions.
    fn files(dir: &Path) -> BTreeMap<String, (Vec<u8>, u32)> {
        let mut out = BTreeMap::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in fs::read_dir(&d).unwrap() {
                let p = e.unwrap().path();
                let meta = fs::symlink_metadata(&p).unwrap();
                if meta.is_dir() {
                    todo.push(p);
                } else {
                    let rel = p.strip_prefix(dir).unwrap().to_str().unwrap().to_owned();
                    out.insert(
                        rel,
                        (fs::read(&p).unwrap(), meta.permissions().mode() & 0o777),
                    );
                }
            }
        }
        out
    }

    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let dir = s.homes().repo.join("projects/repo/threads/dev");
    for (rel, text) in [
        ("calls/c-1.json", "{\"call\":1}\n"),
        ("subagents/a-1/items.jsonl", "{\"item\":1}\n"),
        ("subagents/a-1/calls/deep/c-2.json", "{\"call\":2}\n"),
    ] {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
    }
    let run = dir.join("subagents/a-1/run");
    fs::write(&run, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
    let before = files(&dir);
    assert!(before.contains_key("subagents/a-1/calls/deep/c-2.json"));

    let removed = s.ai(&["remove", "dev"]);
    assert_eq!(code(&removed), 0, "{}", stderr(&removed));
    assert!(!dir.exists());
    ok(restore(&s, &removed), "Restored thread dev.\n");
    assert_eq!(files(&dir), before);
    synced(s.ai_in("s-1", &["sync"]));
}

#[test]
fn detach_clears_a_session_that_two_threads_hold_attached() {
    let s = Sandbox::new();
    for name in ["dev", "two"] {
        ok(
            s.ai(&["new", name]),
            &format!("Created thread {name}. Start it: ai thread resume {name}\n"),
        );
    }
    s.transcript("s-1", &talk(2, |k| format!("ask {k}")));
    ok(s.ai_in("s-1", &["attach", "dev"]), "Attached to dev.\n");
    let threads = s.homes().repo.join("projects/repo/threads");
    fs::copy(
        threads.join("dev/attachments.jsonl"),
        threads.join("two/attachments.jsonl"),
    )
    .unwrap();

    let two = "Session claude s-1 is attached to dev and two. Detach it, which detaches it from \
               each (ai thread detach --harness claude --session s-1), then attach it to one.";
    fails(s.ai_in("s-1", &["sync"]), &format!("{two}\n"));
    hook_failed(
        s.hook(event("Stop", "s-1")),
        &format!("ai could not copy this session's new entries into its thread: {two}"),
    );
    ok(s.ai_in("s-1", &["detach"]), "Detached from dev and two.\n");
    no_thread(s.hook(event("Stop", "s-1")));
    ok(s.ai_in("s-1", &["attach", "two"]), "Attached to two.\n");
}

#[test]
fn remove_sees_a_session_that_runs_under_another_configuration_directory() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    let work = s.root.join("work/projects/-repo");
    fs::create_dir_all(&work).unwrap();
    let transcript = work.join("s-1.jsonl");
    fs::write(&transcript, talk(2, |k| format!("ask {k}"))).unwrap();
    let attached = s
        .cmd(&s.repo())
        .env("CLAUDE_CONFIG_DIR", s.root.join("work"))
        .env("CLAUDE_CODE_SESSION_ID", "s-1")
        .args(["attach", "dev", "--transcript"])
        .arg(&transcript)
        .output()
        .unwrap();
    ok(attached, "Attached to dev.\n");
    fs::write(
        s.root.join("out/agents-work.json"),
        r#"[{"kind":"interactive","pid":1,"sessionId":"s-1","name":"repo.dev"}]"#,
    )
    .unwrap();

    fails(
        s.ai(&["remove", "dev"]),
        "Thread dev's session claude s-1 (repo.dev) is running. End it, then try again.\n",
    );
    fs::remove_file(s.root.join("out/agents-work.json")).unwrap();
    let o = s.ai(&["remove", "dev"]);
    assert_eq!(code(&o), 0, "{}", stderr(&o));
}

#[test]
fn rename_names_each_running_session_that_keeps_its_old_name() {
    let s = Sandbox::new();
    ok(
        s.ai(&["new", "dev"]),
        "Created thread dev. Start it: ai thread resume dev\n",
    );
    for session in ["s-1", "s-2", "s-3", "s-4"] {
        s.transcript(session, &talk(1, |k| format!("ask {k}")));
        ok(s.ai_in(session, &["attach", "dev"]), "Attached to dev.\n");
    }
    fs::write(
        s.root.join("out/agents.json"),
        r#"[{"sessionId":"s-1","name":"repo.dev"},
            {"sessionId":"s-2"},
            {"sessionId":"s-3","name":"repo.reviewer"},
            {"sessionId":"s-9","name":"repo.dev"}]"#,
    )
    .unwrap();
    let o = s.ai(&["rename", "dev", "reviewer"]);
    assert_eq!(
        (code(&o), stdout(&o).as_str(), stderr(&o).as_str()),
        (
            0,
            "Renamed thread dev to reviewer.\n",
            "Session claude s-1 still runs as repo.dev. Name it again there: /rename \
             repo.reviewer\n\
             Session claude s-2 runs without a name. Name it again there: /rename repo.reviewer\n"
        )
    );

    fs::write(s.root.join("out/agents.fail"), "").unwrap();
    let o = s.ai(&["rename", "reviewer", "dev"]);
    assert_eq!(
        (code(&o), stdout(&o).as_str(), stderr(&o).as_str()),
        (
            0,
            "Renamed thread reviewer to dev.\n",
            "Cannot tell whether thread dev's sessions are running: claude agents --json failed: \
             boom. One that runs keeps its old name. Name it again there: /rename repo.dev\n"
        )
    );
}

/// The project id a store trace pins in the project's `ai.toml`.
const TRACE_ID: &str = "project_01m5h1sxw1eh2rcnjyd5hb8fy4";

/// The memory origin a store trace pins in `~/.ai/memory/origin`.
const TRACE_ORIGIN: &str = "TRACE0";

impl Sandbox {
    /// A [bare](Sandbox::bare) sandbox for a store trace: its summarisers make one call at a
    /// time, its memory's origin is [`TRACE_ORIGIN`], and its `claude` answers as the compactor
    /// at once.
    fn traced() -> Sandbox {
        let s = Sandbox::bare();
        fs::write(
            s.root.join("home/.ai/ai.toml"),
            "[thread]\nsummarise-in-background = false\n\n[memory]\nsummarise-in-background = false\n\n[summariser]\njobs = 1\n",
        )
        .unwrap();
        let machine = s.homes().machine.join("memory");
        fs::create_dir_all(&machine).unwrap();
        fs::write(machine.join("origin"), format!("{TRACE_ORIGIN}\n")).unwrap();
        s.fake_compactor("0");
        s
    }

    /// `ai args` run in `dir`, inside `session` if given, which must succeed within a minute,
    /// once every commit it asked for is made: its stdout.
    fn traced_run(&self, dir: &Path, session: Option<&str>, args: &[&str]) -> String {
        let o = self.traced_output(dir, session, args);
        common::committed(&self.homes().repo);
        stdout(&o)
    }

    /// [`Sandbox::traced_run`] for a command whose commits a committer makes in the background.
    /// While it runs, the test holds the lock a running committer holds, so it starts none; then
    /// `ai commit` makes one commit of all it asked for, in the order asked. So how its asks are
    /// committed does not depend on when a committer would have started.
    fn traced_later(&self, dir: &Path, session: Option<&str>, args: &[&str]) -> String {
        let committer = self.homes().repo.join(".git/ai-committer.lock");
        let held = ai_tools::file::lock(&committer).unwrap();
        let o = self.traced_output(dir, session, args);
        drop(held);
        self.traced_run(dir, None, &["commit"]);
        stdout(&o)
    }

    /// [`Sandbox::traced_later`] for `ai thread hook claude` with `event` on stdin.
    fn traced_hook(&self, dir: &Path, event: Value) -> String {
        let committer = self.homes().repo.join(".git/ai-committer.lock");
        let held = ai_tools::file::lock(&committer).unwrap();
        let input = self.root.join("event.json");
        fs::write(&input, format!("{event}\n")).unwrap();
        let mut c = self.bin(dir);
        c.args(["thread", "hook", "claude"])
            .stdin(File::open(&input).unwrap());
        let o = ends(c, &format!("ai thread hook claude with {event}"));
        assert!(o.status.success(), "{event}: {}", common::text(&o));
        drop(held);
        self.traced_run(dir, None, &["commit"]);
        stdout(&o)
    }

    /// The output of `ai args` run in `dir`, inside `session` if given, which must succeed
    /// within a minute.
    fn traced_output(&self, dir: &Path, session: Option<&str>, args: &[&str]) -> Output {
        let mut c = self.bin(dir);
        if let Some(id) = session {
            c.env("CLAUDE_CODE_SESSION_ID", id);
        }
        c.args(args);
        let o = ends(c, &format!("ai {}", args.join(" ")));
        assert!(o.status.success(), "{args:?}: {}", common::text(&o));
        o
    }
}

/// What a run of `ai` leaves in a sandbox's homes, `~/ai` and `~/.ai`, with what no run can
/// make the same each time redacted.
struct Trace<'s> {
    sandbox: &'s Sandbox,
    /// The second the run began, as `YYYYMMDDhhmmss`: no time the clock gave during the run is
    /// earlier.
    began: String,
}

impl Trace<'_> {
    fn begin(sandbox: &Sandbox) -> Trace<'_> {
        let began = Timestamp::now().strftime("%Y%m%d%H%M%S").to_string();
        Trace { sandbox, began }
    }

    /// Every directory and file in the homes, each file with its contents, in the order of
    /// their redacted paths; but of a git directory only its config and the paths of the entries
    /// that are not git's own. Then each repository's commits, newest first, with the files each
    /// changed.
    fn now(&self) -> String {
        let home = self.sandbox.root.join("home");
        let mut entries = Vec::new();
        for top in ["ai", ".ai"] {
            walk(&home, &home.join(top), &mut entries);
        }
        let mut logs = Vec::new();
        for repo in ["ai", ".ai/notes"] {
            let dir = home.join(repo);
            if dir.join(".git").is_dir() {
                let args = ["log", "--format=%s", "--name-status", "--no-renames"];
                logs.push((repo, git(&dir, &args)));
            }
        }
        let mut made = BTreeSet::new();
        let texts = entries
            .iter()
            .flat_map(|(p, c)| [Some(p), c.as_ref()])
            .flatten()
            .chain(logs.iter().map(|(_, l)| l));
        for t in texts {
            for c in stamp().captures_iter(t) {
                if c[2].is_empty() && self.made(&c[1].replace('T', "")) {
                    made.insert(c[1].to_string());
                }
            }
        }
        let stamps: Vec<String> = made.into_iter().collect();
        let mut shown: Vec<(String, Option<String>)> = entries
            .iter()
            .map(|(p, c)| {
                (
                    self.redact(p, &stamps),
                    c.as_ref().map(|c| self.redact(c, &stamps)),
                )
            })
            .collect();
        shown.sort();
        let mut out = String::new();
        for (path, contents) in shown {
            out += &format!("=== {path}\n");
            if let Some(c) = contents {
                out += &c;
                if !c.is_empty() && !c.ends_with('\n') {
                    out += "\n[no newline at the end]\n";
                }
            }
        }
        for (repo, log) in logs {
            out += &format!("=== git log of {repo}\n{}", self.redact(&log, &stamps));
        }
        out
    }

    /// Whether `time`, as `YYYYMMDDhhmmss`, was read from the clock during the run.
    fn made(&self, time: &str) -> bool {
        time >= self.began.as_str()
    }

    /// `text` with the sandbox's root, the machine's name, ids made at random, times and
    /// stamps the clock gave during the run, process ids, durations and the bytes a build
    /// printed replaced. A stamp of `stamps` becomes its place among them, so that what names
    /// one stamp still names it.
    fn redact(&self, text: &str, stamps: &[String]) -> String {
        let root = self.sandbox.root.display().to_string();
        let text = text
            .replace(&root, "[ROOT]")
            .replace(&claude_project_dir(&self.sandbox.root), "[ROOT]")
            .replace(
                &format!("\"host\":\"{}\"", backup::host().unwrap()),
                "\"host\":\"[HOST]\"",
            );
        let text = Regex::new(r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b")
            .unwrap()
            .replace_all(&text, "[UUID]");
        let text = Regex::new(r"\b(\d{4})-(\d\d)-(\d\d)T(\d\d):(\d\d):(\d\d)(\.\d+)?Z")
            .unwrap()
            .replace_all(&text, |c: &regex::Captures| {
                match self.made(&(1..=6).map(|i| &c[i]).collect::<String>()) {
                    true => "[TIME]".to_string(),
                    false => c[0].to_string(),
                }
            });
        let text = stamp().replace_all(&text, |c: &regex::Captures| {
            match (self.made(&c[1].replace('T', "")), &c[2]) {
                (false, _) => c[0].to_string(),
                (true, "Z") => "[TIME]".to_string(),
                (true, _) => {
                    let n = stamps.iter().position(|s| *s == c[1]).unwrap();
                    format!("[STAMP {}]", n + 1)
                }
            }
        });
        let text = Regex::new(r"\bpid=\d+")
            .unwrap()
            .replace_all(&text, "pid=[PID]");
        let text = Regex::new(r"\bsecs=\d+(\.\d+)?")
            .unwrap()
            .replace_all(&text, "secs=[SECS]");
        // A build prints how long it took, so the usage log's count of its bytes varies. The
        // other commands' counts are exact.
        Regex::new(r#"("cmd":"build",.*"bytes":)\d+"#)
            .unwrap()
            .replace_all(&text, "${1}[BYTES]")
            .into_owned()
    }
}

/// A stamp, `YYYYMMDDThhmmss`, then a `Z` if it has one.
fn stamp() -> Regex {
    Regex::new(r"\b(\d{8}T\d{6})(Z?)\b").unwrap()
}

/// Adds to `entries` each entry under `dir`, by its path under `home`: a directory as its path
/// and a slash, then what it holds; a file with its contents. Of a git directory it adds the
/// config with its contents, and only the paths of the other entries that are not git's own.
fn walk(home: &Path, dir: &Path, entries: &mut Vec<(String, Option<String>)>) {
    let top_of_git = dir.file_name() == Some(".git".as_ref());
    let in_git = dir.strip_prefix(home).unwrap().iter().any(|p| p == ".git");
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_str().unwrap();
        let rel = p.strip_prefix(home).unwrap().display().to_string();
        if top_of_git && GIT_OWN.contains(&name) {
            continue;
        }
        if p.is_dir() {
            entries.push((format!("{rel}/"), None));
            walk(home, &p, entries);
        } else if in_git && !(top_of_git && name == "config") {
            entries.push((rel, None));
        } else {
            let bytes = fs::read(&p).unwrap();
            entries.push((rel, Some(String::from_utf8(bytes).unwrap())));
        }
    }
}

/// The entries of a git directory that are git's: what it keeps, and what its init makes. The
/// config is not among them: `ai` writes its own settings there.
const GIT_OWN: [&str; 11] = [
    "COMMIT_EDITMSG",
    "FETCH_HEAD",
    "HEAD",
    "ORIG_HEAD",
    "description",
    "hooks",
    "index",
    "info",
    "logs",
    "objects",
    "refs",
];

#[test]
fn store_trace_of_a_project_and_its_threads() {
    let s = Sandbox::traced();
    let trace = Trace::begin(&s);
    let repo = s.repo();
    fs::create_dir_all(&repo).unwrap();
    fs::write(
        repo.join("ai.toml"),
        format!("[project]\nid = \"{TRACE_ID}\"\n"),
    )
    .unwrap();
    let run = |session: Option<&str>, args: &[&str]| s.traced_run(&repo, session, args);
    let thread = |session: Option<&str>, args: &[&str]| run(session, &[&["thread"], args].concat());
    let hook = |e: Value| s.traced_hook(&repo, e);
    let ask = |k: usize| match k % 2 {
        0 => long("ok", k),
        _ => format!("question {k}"),
    };

    run(None, &["init"]);
    s.transcript("s-1", &talk(2, ask));
    thread(None, &["new", "dev"]);
    thread(Some("s-1"), &["attach", "dev"]);
    s.transcript("s-1", &talk(4, ask));
    thread(Some("s-1"), &["sync"]);
    insta::assert_snapshot!("store_trace_threads_synced", trace.now());

    thread(None, &["build", "-t", "dev"]);
    s.transcript("s-1", &talk(6, ask));
    hook(event("Fold", "s-1"));
    thread(None, &["build", "-t", "dev", "0", "--rebuild"]);
    thread(None, &["build", "-t", "dev", "--rebuild"]);
    let turn = talk(1, |_| "go on".into())
        .replace("\"u0\"", "\"n0\"")
        .replace("\"a0\"", "\"m0\"");
    s.transcript("s-2", &turn);
    hook(going_on("s-2", "s-1"));
    thread(Some("s-2"), &["detach"]);
    s.transcript("s-1", &talk(7, ask));
    hook(event("SessionEnd", "s-1"));
    thread(None, &["rename", "dev", "main"]);

    s.transcript("s-3", &talk(2, |k| format!("side question {k}")));
    thread(None, &["new", "side"]);
    thread(Some("s-3"), &["attach", "side"]);
    let removed = thread(None, &["remove", "side"]);
    insta::assert_snapshot!("store_trace_threads_removed", trace.now());

    thread(None, &["new", "side"]);
    thread(None, &["remove", "side"]);
    thread(Some("s-3"), &["attach", "main"]);
    let restore: Vec<&str> = removed
        .trim_end()
        .split_once("Restore it: ai ")
        .unwrap()
        .1
        .split(' ')
        .collect();
    run(None, &restore);
    thread(None, &["remove", "main"]);
    assert_eq!(
        run(None, &["commit"]),
        "Nothing waits to be committed to ~/ai.\n"
    );
    insta::assert_snapshot!("store_trace_threads_end", trace.now());
}

#[test]
fn store_trace_of_a_thread_moved_to_another_project() {
    let s = Sandbox::traced();
    let trace = Trace::begin(&s);
    let (repo, other) = (s.repo(), s.root.join("other"));
    for (dir, id) in [
        (&repo, TRACE_ID),
        (&other, "project_01m5h1sxw1eh2rcnjyd5hb8fy5"),
    ] {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join("ai.toml"), format!("[project]\nid = \"{id}\"\n")).unwrap();
        s.traced_run(dir, None, &["init"]);
    }
    let thread = |dir: &Path, session: Option<&str>, args: &[&str]| {
        s.traced_run(dir, session, &[&["thread"], args].concat())
    };
    s.transcript("s-1", &talk(2, |k| format!("question {k}")));
    thread(&repo, None, &["new", "dev"]);
    thread(&repo, Some("s-1"), &["attach", "dev"]);
    thread(&repo, None, &["build", "-t", "dev"]);
    thread(&other, None, &["new", "main"]);
    thread(&repo, None, &["move", "repo.dev", "other"]);
    insta::assert_snapshot!("store_trace_threads_moved", trace.now());
}

#[test]
fn store_trace_of_the_memory_and_the_notes() {
    let s = Sandbox::traced();
    let trace = Trace::begin(&s);
    let memory = |args: &[&str]| s.traced_later(&s.root, None, &[&["memory"], args].concat());
    let notes = |args: &[&str]| s.traced_run(&s.root, None, &[&["notes"], args].concat());

    s.traced_run(&s.root, None, &["init"]);
    let import = s.root.join("out/import.txt");
    let dated = |day: &str, text: &str| format!("2026-01-{day} {text} {}\n", "y".repeat(250));
    fs::write(
        &import,
        dated("02", "imported one") + &dated("03", "imported two"),
    )
    .unwrap();
    memory(&["import", import.to_str().unwrap()]);
    for i in 0..2 {
        memory(&["note", &format!("note {i} {}", "z".repeat(250))]);
    }
    memory(&["build"]);
    memory(&["tree", "rebuild"]);
    insta::assert_snapshot!("store_trace_memory_rebuilding", trace.now());

    memory(&["build"]);
    memory(&["tree", "use", "2"]);
    memory(&["tree", "drop", "1"]);

    let add = |topic: &str, title: &str, text: &str| {
        let flags = ["--title", title, "--confidence", "verified"];
        let said = notes(&[&["add", topic], &flags[..], &[text]].concat());
        let id = said.strip_prefix("Saved as ").unwrap().split(' ').next();
        id.unwrap().to_string()
    };
    let decoherence = add(
        "physics.qm",
        "Decoherence explains collapse",
        "Decoherence explains apparent collapse.",
    );
    let light = add(
        "physics.qm",
        "Light bends near mass",
        "Light bends near a mass.",
    );
    add(
        "physics.gr",
        "Mass curves spacetime",
        "Mass curves spacetime around it.",
    );
    notes(&["mv", &light, "physics.gr"]);
    notes(&["link", &light, &decoherence]);
    notes(&["build"]);
    insta::assert_snapshot!("store_trace_memory_and_notes_end", trace.now());
}

/// Parallel first writes of a project's threads on a machine without `~/ai`: each makes its
/// thread, none refuses the repository or the store another one made meanwhile.
#[test]
fn parallel_first_writes_without_a_repository_lose_nothing() {
    let s = Sandbox::new();
    fs::remove_dir_all(s.homes().repo).unwrap();
    let runs: Vec<_> = (0..8)
        .map(|i| {
            s.cmd(&s.repo())
                .args(["new", &format!("t{i}")])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for r in runs {
        let o = r.wait_with_output().unwrap();
        assert!(o.status.success(), "{}", common::text(&o));
    }
    common::committed(&s.homes().repo);
    let threads = s.store().threads().unwrap();
    let names: Vec<_> = threads.iter().map(|t| t.name()).collect();
    let made: Vec<_> = (0..8).map(|i| format!("t{i}")).collect();
    assert_eq!(names, made);
}
