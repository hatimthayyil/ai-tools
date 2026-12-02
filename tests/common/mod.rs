//! How the integration tests start `ai`, and the tools they run beside it, isolated from the
//! tester's own homes, settings and session; and readings of what a run printed.

// Each test crate uses a part of this module.
#![allow(dead_code)]

use std::{
    ffi::OsStr,
    path::Path,
    process::{Command, Output},
};

/// `ai`, as [`isolated`] runs a program.
pub fn ai(root: &Path) -> Command {
    isolated(env!("CARGO_BIN_EXE_ai"), root)
}

/// `program` run in `root`, a test's temporary directory, by a user whose home is `root/home`.
/// Of the tester's environment it sees `PATH` alone. `HOME`, `AI_HOME` and the XDG homes are in
/// `root/home`; git reads no config but that home's and finds no repository above `root`; and
/// `ai` starts no summariser in the background. A test that needs more sets it on the command.
pub fn isolated(program: impl AsRef<OsStr>, root: &Path) -> Command {
    let home = root.join("home");
    let mut c = Command::new(program);
    c.env_clear()
        .current_dir(root)
        .env("PATH", std::env::var_os("PATH").expect("PATH is set"))
        .env("HOME", &home)
        .env("AI_HOME", &home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env("XDG_CACHE_HOME", home.join(".cache"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CEILING_DIRECTORIES",
            root.parent().expect("root has a parent"),
        )
        .env("AI_MEMORY_SUMMARISE", "0")
        .env("AI_NOTES_SUMMARISE", "0");
    c
}

pub fn stdout(o: &Output) -> String {
    String::from_utf8(o.stdout.clone()).expect("stdout is UTF-8")
}

pub fn stderr(o: &Output) -> String {
    String::from_utf8(o.stderr.clone()).expect("stderr is UTF-8")
}

/// The stderr of `o` without the frame miette draws around an error on a stderr that is not a
/// terminal: `  × ` before its first line and `  │ ` before each line after.
pub fn unframed(o: &Output) -> String {
    stderr(o)
        .split_inclusive('\n')
        .map(|l| {
            l.strip_prefix("  × ")
                .or_else(|| l.strip_prefix("  │ "))
                .unwrap_or(l)
        })
        .collect()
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

/// The stdout of `o`, which must have succeeded.
pub fn ok(o: &Output) -> String {
    assert!(o.status.success(), "{}: {}", o.status, text(o));
    stdout(o)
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
