//! `ai completions` and `ai man`, which a package build runs in a sandbox: they must work with
//! an empty environment, so with no HOME, no settings and no store.

use std::process::{Command, Output};

/// `ai` run with an empty environment, in a directory of its own.
fn ai(args: &[&str]) -> Output {
    let cwd = tempfile::TempDir::new().unwrap();
    Command::new(env!("CARGO_BIN_EXE_ai"))
        .env_clear()
        .current_dir(cwd.path())
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn completions_print_a_script_for_each_shell_with_no_environment() {
    for shell in ["bash", "zsh", "fish"] {
        let out = ai(&["completions", shell]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{shell}: {stderr}");
        let script = String::from_utf8(out.stdout).unwrap();
        assert!(script.contains("thread"), "{shell}: {script}");
        assert!(script.contains("completions"), "{shell}: {script}");
        let transcript = if shell == "fish" {
            "-l transcript"
        } else {
            "--transcript"
        };
        for hidden in [
            "prompt-hook",
            "sync-session",
            "the harness running the session",
            transcript,
        ] {
            assert!(!script.contains(hidden), "{shell}: {hidden}: {script}");
        }
    }
}

#[test]
fn completions_refuse_an_unknown_shell() {
    let out = ai(&["completions", "csh"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("invalid value 'csh'"), "{stderr}");
}
