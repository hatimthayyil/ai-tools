//! `ai acp prompt`, against shell programs that stand in for the harnesses' adapters. None of them
//! starts a harness.

use std::{fs, os::unix::fs::PermissionsExt, path::Path};

use tempfile::TempDir;

mod common;

/// An adapter that replies in pieces, calls a tool, and asks for permission with `options`.
fn adapter(options: &str) -> String {
    let script = r#"#!/bin/sh
take() {
    IFS= read -r line || exit 0
    id=$(printf '%s' "$line" | sed 's/.*"id":"\([^"]*\)".*/\1/')
}
answer() { printf '{"jsonrpc":"2.0","id":"%s","result":%s}\n' "$id" "$1"; }
tell() {
    printf '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1","update":%s}}\n' "$1"
}
say() { tell '{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"'"$1"'"}}'; }
take
answer '{"protocolVersion":1}'
take
answer '{"sessionId":"s1"}'
take
prompt=$id
say "I run $CLAUDE_CODE_EXECUTABLE$CODEX_PATH and will "
say 'write it.'
tell '{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Write hello.txt"}'
echo '{"jsonrpc":"2.0","id":"q1","method":"session/request_permission","params":{"sessionId":"s1","toolCall":{"toolCallId":"t1","title":"Write hello.txt"},"options":[OPTIONS]}}'
IFS= read -r got
case $got in *'"optionId":"no"'*) say 'You refused.' ;; *cancelled*) say 'No answer.' ;; esac
id=$prompt
answer '{"stopReason":"end_turn"}'
take
"#;
    script.replace("OPTIONS", options)
}

fn install(program: &Path, script: &str) {
    fs::write(program, script).unwrap();
    fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Runs `ai acp prompt` in `root`, with `adapter` on the `PATH` as `program`, and both harnesses.
fn prompt(root: &Path, args: &[&str], program: &str, adapter: &str) -> std::process::Output {
    let bin = root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    for (name, script) in [("claude", ""), ("codex", ""), (program, adapter)] {
        install(&bin.join(name), script);
    }
    common::ai(root)
        .env("PATH", format!("{}:{}", bin.display(), common::path()))
        .args(["acp", "prompt"])
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn a_reply_is_printed_and_permission_is_refused() {
    for (harness, program) in [("claude", "claude-agent-acp"), ("codex", "codex-acp")] {
        let tmp = TempDir::new().unwrap();
        let no = r#"{"optionId":"no","name":"No","kind":"reject_once"}"#;
        let args = [harness, "Write hello.txt", "--record", "record"];
        let o = prompt(tmp.path(), &args, program, &adapter(no));
        let installed = tmp.path().join("bin").join(harness);
        let said = common::ok(&o).replace(installed.to_str().unwrap(), "<installed>");
        insta::allow_duplicates! {
            insta::assert_snapshot!(said, @r#"
            [session s1]
            I run <installed> and will write it.
            [tool_call] {"title":"Write hello.txt","toolCallId":"t1"}
            [permission for Write hello.txt: refused, "No"]
            You refused.
            [ended: end_turn]
            "#);
        }
        let record = fs::read_to_string(tmp.path().join("record")).unwrap();
        assert!(record.starts_with("> {"), "{record}");
        assert!(record.contains(r#""stopReason":"end_turn""#), "{record}");

        let again = prompt(tmp.path(), &args, program, &adapter(no));
        assert!(!again.status.success());
        let said = common::stderr(&again);
        assert!(said.contains("Cannot create record"), "{said}");
    }
}

#[test]
fn permission_that_cannot_be_refused_once_is_cancelled() {
    let tmp = TempDir::new().unwrap();
    let yes = r#"{"optionId":"yes","name":"Yes","kind":"allow_once"},{"optionId":"never","name":"Never","kind":"reject_always"}"#;
    let o = prompt(tmp.path(), &["codex", "x"], "codex-acp", &adapter(yes));
    let said = common::ok(&o);
    assert!(said.contains("cancelled, as there is no option"), "{said}");
    assert!(said.contains("No answer."), "{said}");
}

#[test]
fn a_turn_that_did_not_end_by_itself_fails() {
    let tmp = TempDir::new().unwrap();
    let refuses = adapter("").replace("end_turn", "refusal");
    let o = prompt(tmp.path(), &["claude", "x"], "claude-agent-acp", &refuses);
    assert_eq!(common::code(&o), 1);
    let said = common::stdout(&o);
    assert!(said.ends_with("[ended: refusal]\n"), "{said}");
}

/// The adapter writes down the names of the variables that it got.
#[test]
fn a_harness_is_paid_by_the_users_login_and_knows_of_no_session_around_it() {
    let tmp = TempDir::new().unwrap();
    let bin = tmp.path().join("bin");
    fs::create_dir(&bin).unwrap();
    for (harness, program) in [("claude", "claude-agent-acp"), ("codex", "codex-acp")] {
        install(&bin.join(harness), "");
        install(&bin.join(program), "#!/bin/sh\nenv > names\nexit 1\n");
        common::ai(tmp.path())
            .env("PATH", format!("{}:{}", bin.display(), common::path()))
            .envs([
                ("ANTHROPIC_API_KEY", "k"),
                ("ANTHROPIC_MODEL", "m"),
                ("OPENAI_API_KEY", "k"),
                ("CODEX_HOME", "x"),
                ("AI_AGENT", "a"),
                ("AI_SESSION", "s"),
            ])
            .args(["acp", "prompt", harness, "hi"])
            .output()
            .unwrap();
        let got = fs::read_to_string(tmp.path().join("names")).unwrap();
        let is_there = |name: &str| {
            got.lines()
                .any(|line| line.starts_with(&format!("{name}=")))
        };
        for name in ["HOME", "ANTHROPIC_MODEL", "CODEX_HOME"] {
            assert!(is_there(name), "{harness} has no {name}");
        }
        // The other harness's key is the business of what the user runs in this one.
        assert_eq!(is_there("ANTHROPIC_API_KEY"), harness == "codex");
        assert_eq!(is_there("OPENAI_API_KEY"), harness == "claude");
        for name in ["AI_AGENT", "AI_SESSION"] {
            assert!(!is_there(name), "{harness} has {name}");
        }
    }
}

#[test]
fn inside_a_session_of_a_harness_none_is_driven() {
    let tmp = TempDir::new().unwrap();
    for program in ["claude", "claude-agent-acp"] {
        install(&tmp.path().join(program), "#!/bin/sh\necho > started\n");
    }
    for (mark, harness) in [
        ("CLAUDECODE", "claude"),
        ("CODEX_THREAD_ID", "codex"),
        ("PI_SESSION_ID", "pi"),
    ] {
        for command in [
            &["acp", "prompt", "claude", "hi"][..],
            &["conversation", "list"],
        ] {
            let o = common::ai(tmp.path())
                .env("PATH", tmp.path())
                .env(mark, "1")
                .args(command)
                .output()
                .unwrap();
            assert!(!o.status.success());
            let said = common::stderr(&o);
            let why = format!("inside a session of {harness}.");
            assert!(said.contains(&why), "{said}");
        }
    }
    assert!(!tmp.path().join("started").exists());
}

#[test]
fn what_is_missing_is_told() {
    let tmp = TempDir::new().unwrap();
    let fails = |harness: &str, said: &str| {
        let o = common::ai(tmp.path())
            .env("PATH", tmp.path())
            .args(["acp", "prompt", harness, "hi"])
            .output()
            .unwrap();
        assert!(!o.status.success());
        assert_eq!(common::stderr(&o), format!("{said}\n"));
    };
    fails(
        "pi",
        "ai does not drive pi through the Agent Client Protocol yet.",
    );
    for (harness, adapter) in [("claude", "claude-agent-acp"), ("codex", "codex-acp")] {
        fails(
            harness,
            &format!("{harness} is not on the PATH, and ai runs the one that is installed there."),
        );
        install(&tmp.path().join(harness), "");
        fails(
            harness,
            &format!(
                "{adapter} is not on the PATH. It is the program through which ai drives {harness}."
            ),
        );
    }

    // What lies in the directory that the harness works in is not run, whatever the PATH says.
    install(&tmp.path().join("claude-agent-acp"), "");
    for path in ["", ":/nowhere", "."] {
        let o = common::ai(tmp.path())
            .env("PATH", path)
            .args(["acp", "prompt", "claude", "hi"])
            .output()
            .unwrap();
        let said = common::stderr(&o);
        assert!(said.starts_with("claude is not on the PATH"), "{said}");
    }
}

#[test]
fn an_adapter_that_fails_is_told_with_its_last_words() {
    let tmp = TempDir::new().unwrap();
    let broken = "#!/bin/sh\necho 'no login' >&2\nexit 4\n";
    let o = prompt(tmp.path(), &["claude", "x"], "claude-agent-acp", broken);
    assert!(!o.status.success());
    let said = common::stderr(&o);
    assert!(said.contains("exit status: 4"), "{said}");
    assert!(said.contains("no login"), "{said}");
}
