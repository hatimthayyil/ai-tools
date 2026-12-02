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

#[test]
fn man_writes_a_page_for_each_visible_command_with_no_environment() {
    let dir = tempfile::TempDir::new().unwrap();
    let out = ai(&["man", dir.path().to_str().unwrap()]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    for page in [
        "ai.1",
        "ai-thread.1",
        "ai-thread-new.1",
        "ai-memory-tree-use.1",
    ] {
        let text = std::fs::read_to_string(dir.path().join(page)).unwrap();
        assert!(text.contains(".TH"), "{page}: {text}");
    }
    let version = env!("CARGO_PKG_VERSION");
    let page = std::fs::read_to_string(dir.path().join("ai-thread-new.1")).unwrap();
    assert!(
        page.contains(&format!("\"ai-thread-new {version}\"")),
        "{page}"
    );
    let names: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    for name in &names {
        assert!(
            dir.path().join(name).metadata().unwrap().len() > 0,
            "{name}"
        );
    }
    for hidden in [
        "ai-man.1",
        "ai-thread-sync-session.1",
        "ai-memory-prompt-hook.1",
    ] {
        assert!(!names.iter().any(|n| n == hidden), "{hidden}: {names:?}");
    }
}

#[test]
fn man_is_hidden_from_help() {
    let out = ai(&["--help"]);
    assert!(out.status.success());
    let help = String::from_utf8(out.stdout).unwrap();
    assert!(help.contains("completions"), "{help}");
    assert!(!help.contains("  man "), "{help}");
}
