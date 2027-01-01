//! How the integration tests start `ai`, and the tools they run beside it, isolated from the
//! tester's own homes, settings and session; the scripts that stand in for programs; waiting for
//! the commits a run asked for; readings of what a run printed; and the thread store's writes as the
//! tests build them.

// Each test crate uses a part of this module.
#![allow(dead_code)]

use std::{
    ffi::OsStr,
    fs,
    io::Write,
    os::unix::process::{CommandExt, ExitStatusExt},
    path::Path,
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};

use ai_server::{api::Operation, client::Client, server::Server, summaries::Setup};
use ai_tools::{repo, settings_file::Homes, snapshots, thread::write};

/// `ai`, as [`isolated`] runs a program.
pub fn ai(root: &Path) -> Command {
    isolated(env!("CARGO_BIN_EXE_ai"), root)
}

/// `program` run in `root`, a test's temporary directory, by a user whose home is `root/home`.
/// Of the tester's environment it sees `PATH` alone. `HOME`, `AI_HOME` and the XDG homes are in
/// `root/home`; git reads no config but that home's and finds no repository above `root`; and
/// `ai notes` starts no summariser in the background. Its `PATH` is [`path`]. A test that needs
/// more sets it on the command; one whose memory notes could start the memory's summariser sets
/// `[memory] summarise-in-background` in its `ai.toml`.
pub fn isolated(program: impl AsRef<OsStr>, root: &Path) -> Command {
    let home = root.join("home");
    let mut c = Command::new(program);
    c.env_clear()
        .current_dir(root)
        .env("PATH", path())
        .env("HOME", &home)
        .env("AI_HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CEILING_DIRECTORIES",
            root.parent().expect("root has a parent"),
        )
        .env("AI_NOTES_SUMMARISE", "0");
    // Under `cargo llvm-cov`, `ai` writes its coverage where this says; without it, `ai` would
    // write `default_*.profraw` into `root` and the coverage would be lost.
    if let Some(p) = std::env::var_os("LLVM_PROFILE_FILE") {
        c.env("LLVM_PROFILE_FILE", p);
    }
    c
}

/// The tester's `PATH` behind `tests/fixtures/stub-bin`, whose `claude` fails and says a test
/// ran it, so that no test runs the tester's own `claude`. A test with a fake `claude` puts its
/// folder before this.
pub fn path() -> String {
    format!(
        "{}/tests/fixtures/stub-bin:{}",
        env!("CARGO_MANIFEST_DIR"),
        std::env::var("PATH").expect("PATH is set")
    )
}

/// Makes the program `path` of `script`. A process of its own writes it: the system refuses to run a
/// file that is open for writing, and had this process had it open, one that another test is just
/// starting might still hold it so.
pub fn program(path: &Path, script: &str) {
    let mut sh = Command::new("sh")
        .args(["-c", r#"cat >"$1" && chmod 755 "$1""#, "sh"])
        .arg(path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = sh.stdin.take().unwrap();
    input.write_all(script.as_bytes()).unwrap();
    drop(input);
    assert!(sh.wait().unwrap().success());
}

/// Starts a server for `homes` in the test's own process. It writes no summary, so none reaches a model.
pub fn server(homes: &Homes) -> Server {
    ai_tools::server::start_with(homes, Setup::none()).unwrap()
}

/// Does `operations` in the store of `homes`, for which no server may run. [`server`] refuses them, as it
/// takes those homes for the user's own. This does them by one that knows nothing of homes.
pub fn operate(homes: &Homes, operations: Vec<Operation>) {
    let snapshots = snapshots::load(homes).unwrap();
    let server =
        ai_server::server::start(&homes.machine, "0.0.1", snapshots, Setup::none()).unwrap();
    let client = Client::new(&homes.machine).unwrap();
    let limit = Duration::from_secs(60);
    client.operate(operations, limit).unwrap();
    server.stop().unwrap();
}

/// Waits until no commit of `repo`, a user's repository, is queued or being made, up to a
/// minute.
pub fn committed(repo: &Path) {
    let queue = repo.join(".git/ai-queue");
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let waiting = fs::read_dir(&queue).map_or(0, |d| d.count());
        if waiting == 0 && !repo::committing(repo).unwrap() {
            return;
        }
        let log = fs::read_to_string(repo.join(".git/ai-committer.log")).unwrap_or_default();
        assert!(Instant::now() < deadline, "the commits never ended: {log}");
        thread::sleep(Duration::from_millis(50));
    }
}

/// Waits until every process run with the home of `root`, as [`isolated`] sets it, has ended,
/// up to a minute: the summarisers and commits that `ai` started in the background, and what
/// they run. A process still running at the minute is killed, so that none outlives the test,
/// and the test fails.
pub fn ended(root: &Path) {
    let home = format!("AI_HOME={}", root.join("home").display());
    let running = || -> Vec<libc::pid_t> {
        fs::read_dir("/proc")
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
            .filter(|pid| {
                // A zombie's environment reads empty: it has ended.
                fs::read(format!("/proc/{pid}/environ"))
                    .is_ok_and(|env| env.split(|&b| b == 0).any(|v| v == home.as_bytes()))
            })
            .collect()
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let left = running();
        if left.is_empty() {
            return;
        }
        if Instant::now() >= deadline {
            for &pid in &left {
                // SAFETY: kill takes a pid and a signal; each pid runs with this test's home.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            if !thread::panicking() {
                panic!("processes outlived the test: {left:?}");
            }
            return;
        }
        thread::sleep(Duration::from_millis(50));
    }
}

/// Runs `c`, an `ai`, under a limit of 0 bytes on the files it writes, which kills it at the first
/// byte it writes to one: a file it makes empty and then writes is left empty.
pub fn killed_writing(c: &mut Command) {
    killed_writing_past(c, 0);
}

/// Runs `c`, an `ai`, killed at the first write that would take a file past its first `bytes`
/// bytes. A write that starts before them is cut short there, and the next one kills. A file
/// already longer can be read, replaced and shortened, not added to.
pub fn killed_writing_past(c: &mut Command, bytes: u64) -> Output {
    let killed = limit_files(c, bytes, libc::SIG_DFL).output().unwrap();
    assert_eq!(
        killed.status.signal(),
        Some(libc::SIGXFSZ),
        "{}",
        text(&killed)
    );
    killed
}

/// Runs `c` as [`killed_writing_past`] does, but the write fails with an error ("File too large")
/// instead, as on a full disk, and `c` runs on. What `c` starts, such as a commit in the
/// background, runs under the same limit.
pub fn refused_writing_past(c: &mut Command, bytes: u64) -> Output {
    limit_files(c, bytes, libc::SIG_IGN).output().unwrap()
}

/// Has `c` run under a limit of `bytes` bytes on each file it writes, and take the signal that a
/// write past it sends as `action` says: by default it kills; ignored, the write returns an error.
fn limit_files(c: &mut Command, bytes: u64, action: libc::sighandler_t) -> &mut Command {
    // SAFETY: setrlimit and signal are async-signal-safe, and the closure touches no other state.
    unsafe {
        c.pre_exec(move || {
            let limit = libc::rlimit {
                rlim_cur: bytes,
                rlim_max: bytes,
            };
            if libc::setrlimit(libc::RLIMIT_FSIZE, &limit) == -1
                || libc::signal(libc::SIGXFSZ, action) == libc::SIG_ERR
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        })
    }
}

pub fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).expect("stdout is UTF-8")
}

pub fn stderr(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).expect("stderr is UTF-8")
}

/// The exit code; a run killed by a signal has none, and fails the test.
pub fn code(o: &Output) -> i32 {
    o.status.code().expect("exited, not killed")
}

/// Everything `o` printed, stdout then stderr, for a failed assertion's message.
pub fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// The name of the folder of Claude Code's `projects` that holds the sessions started in `dir`:
/// each character of its path but an ASCII letter or digit replaced by `-`.
pub fn claude_project_dir(dir: &Path) -> String {
    dir.to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// The stdout of `o`, which must have succeeded.
pub fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}: {}", o.status, text(o));
    stdout(o)
}

/// A creation of thread `name`.
pub fn create(name: &str) -> write::Create {
    write::Create {
        thread: name.into(),
    }
}

/// An attach of session `session` of `harness` to thread `name`, from `transcript`.
pub fn attach(
    name: &str,
    harness: &str,
    session: &str,
    transcript: Option<&Path>,
) -> write::Attach {
    write::Attach {
        thread: name.into(),
        harness: harness.into(),
        session: session.into(),
        transcript: transcript.map(Path::to_path_buf),
    }
}

/// A sync of session `session` of `harness`, from `transcript`.
pub fn sync(harness: &str, session: &str, transcript: Option<&Path>) -> write::Sync {
    write::Sync {
        harness: harness.into(),
        session: session.into(),
        transcript: transcript.map(Path::to_path_buf),
    }
}

/// A detach of session `session` of `harness`.
pub fn detach(harness: &str, session: &str) -> write::Detach {
    write::Detach {
        harness: harness.into(),
        session: session.into(),
    }
}

/// The snapshot settings that make what `ai` prints the same from run to run: each test's
/// temporary directory, times, durations, ids and sizes are replaced by a name for each.
pub fn redactions() -> insta::Settings {
    let mut s = insta::Settings::clone_current();
    let tmp = std::env::temp_dir();
    for dir in [tmp.canonicalize().unwrap(), tmp] {
        let dir = regex::escape(dir.to_str().unwrap());
        s.add_filter(&format!(r"{dir}/\.tmp[0-9A-Za-z]+"), "[TMP]");
    }
    for (re, name) in [
        (
            r"\b\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?(Z|[+-]\d\d:\d\d)?",
            "[TIME]",
        ),
        (r"\b\d{4}-\d\d-\d\d \d\d:\d\d\b", "[TIME]"),
        (r"\b\d{8}T\d{6}Z?\b", "[STAMP]"),
        (r"\b\d{4}-\d\d-\d\d\b", "[DATE]"),
        (
            r"\b\d+h \d\dm\b|\b\d+m \d\ds\b|\b\d+(\.\d+)?(ns|µs|ms|s)\b",
            "[DURATION]",
        ),
        (r"\b([a-z]+)_[0-7][0-9a-hjkmnp-tv-z]{25}\b", "${1}_[ID]"),
        (
            r"\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b",
            "[UUID]",
        ),
        (r"\b[0-9a-f]{64}\b", "[SHA256]"),
        (r"\b[0-9a-f]{40}\b", "[HASH]"),
        (r"\b\d+(\.\d)?[KMGT]\b|\b\d+B\b", "[SIZE]"),
        (r"\bpid=\d+", "pid=[PID]"),
    ] {
        s.add_filter(re, name);
    }
    s
}

/// `insta::assert_snapshot!` with the [`redactions`].
#[allow(unused_macros)]
macro_rules! snapshot {
    ($($arg:tt)*) => {
        $crate::common::redactions().bind(|| insta::assert_snapshot!($($arg)*))
    };
}
#[allow(unused_imports)]
pub(crate) use snapshot;

/// `insta_cmd::assert_cmd_snapshot!` with the [`redactions`], inline only: a file snapshot's
/// header would record the command's environment, which holds the tester's `PATH` and
/// temporary directories, and filters do not reach that header.
#[allow(unused_macros)]
macro_rules! cmd_snapshot {
    ($cmd:expr, @$snapshot:literal $(,)?) => {
        $crate::common::redactions().bind(|| insta_cmd::assert_cmd_snapshot!($cmd, @$snapshot))
    };
}
#[allow(unused_imports)]
pub(crate) use cmd_snapshot;
