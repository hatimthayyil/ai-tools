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
