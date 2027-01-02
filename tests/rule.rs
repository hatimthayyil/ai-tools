//! `ai rule` as its user runs it, each test in a home of its own.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Output, Stdio},
};

use serde_json::{Value, json};
use tempfile::TempDir;

mod common;

struct Sandbox {
    tmp: TempDir,
}

/// Before its directory goes, waits for every process its runs of `ai` started to end.
impl Drop for Sandbox {
    fn drop(&mut self) {
        common::ended(self.path());
    }
}

impl Sandbox {
    fn new() -> Sandbox {
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join("home")).unwrap();
        Sandbox { tmp }
    }

    /// A sandbox whose book is `text`.
    fn with_book(text: &str) -> Sandbox {
        let s = Sandbox::new();
        s.ok(&["act", "push", "git push"]);
        common::committed(&s.repo());
        fs::write(s.book(), text).unwrap();
        s
    }

    fn path(&self) -> &Path {
        self.tmp.path()
    }

    fn repo(&self) -> PathBuf {
        self.path().join("home/ai")
    }

    fn book(&self) -> PathBuf {
        self.repo().join("rule/book.toml")
    }

    /// Runs `ai rule args`.
    fn run(&self, args: &[&str]) -> Output {
        common::ai(self.path())
            .arg("rule")
            .args(args)
            .output()
            .unwrap()
    }

    /// The stdout of `ai rule args`, which must succeed and say nothing on stderr.
    fn ok(&self, args: &[&str]) -> String {
        let o = self.run(args);
        let out = common::ok(&o);
        assert_eq!(common::stderr(&o), "", "{args:?}");
        out
    }

    /// The stderr of `ai rule args`, which must fail with code 1, print nothing on stdout and
    /// leave the book as it is.
    fn refused(&self, args: &[&str]) -> String {
        let before = fs::read(self.book()).unwrap();
        let o = self.run(args);
        assert_eq!(common::code(&o), 1, "{args:?}: {}", common::text(&o));
        assert_eq!(common::stdout(&o), "", "{args:?}");
        assert_eq!(fs::read(self.book()).unwrap(), before, "{args:?}");
        common::stderr(&o)
    }

    /// The stdout of `ai rule hook harness` given `input`, which must succeed and say nothing on
    /// stderr.
    fn hook(&self, harness: &str, input: &str) -> String {
        let mut run = common::ai(self.path())
            .args(["rule", "hook", harness])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = run.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        drop(stdin);
        let o = run.wait_with_output().unwrap();
        let out = common::ok(&o);
        assert_eq!(common::stderr(&o), "", "{input}");
        out
    }

    fn git(&self, args: &[&str]) -> String {
        let o = common::isolated("git", self.path())
            .current_dir(self.repo())
            .args(args)
            .output()
            .unwrap();
        common::ok(&o)
    }
}

#[test]
fn the_commands_say_what_they_did() {
    let s = Sandbox::new();
    assert_eq!(
        s.ok(&[]),
        "No rules yet. Add the first with: ai rule add <name> --act <act> --hukm <hukm> --says \"<text>\"\n"
    );
    assert_eq!(
        s.ok(&[
            "add",
            "name-the-files",
            "--act",
            "commit",
            "--hukm",
            "wajib",
            "--says",
            "Name the files.",
            "--hikma",
            "The workspace is shared.",
        ]),
        "Added name-the-files.\n"
    );
    assert_eq!(
        s.ok(&[
            "add",
            "say-why",
            "--act",
            "commit",
            "--hukm",
            "mandub",
            "--says",
            "Say why in the message.",
        ]),
        "\
Added say-why.
Already on commit:
  name-the-files (wajib): Name the files.
    hikma: The workspace is shared.
"
    );
    assert_eq!(
        s.ok(&["act", "commit", "but commit", "git  commit"]),
        "commit is identified by: \"but commit\", \"git commit\".\n"
    );
    assert_eq!(
        s.ok(&[
            "add",
            "keep-unsaved",
            "--act",
            "delete a file",
            "--hukm",
            "haram",
            "--says",
            "Do not delete unsaved work.",
            "--mani",
            "It is yours.",
        ]),
        "Added keep-unsaved.\n"
    );
    assert_eq!(
        s.ok(&[
            "change",
            "say-why",
            "--hukm",
            "makruh",
            "--shart",
            "Others read it.",
        ]),
        "Changed say-why.\n"
    );
    assert_eq!(
        s.ok(&["view"]),
        "\
commit: \"but commit\", \"git commit\"
  name-the-files (wajib): Name the files.
    hikma: The workspace is shared.
  say-why (makruh): Say why in the message.
    shart: Others read it.

delete a file: no pattern, so its rules are not shown
  keep-unsaved (haram): Do not delete unsaved work.
    mani': It is yours.
"
    );
    assert_eq!(s.ok(&["remove", "say-why"]), "Removed say-why.\n");
    assert_eq!(
        s.ok(&["act", "commit", "--none"]),
        "commit has no pattern now.\n"
    );
    s.ok(&["act", "push", "git push"]);
    assert_eq!(
        s.ok(&["view"]),
        "\
commit: no pattern, so its rules are not shown
  name-the-files (wajib): Name the files.
    hikma: The workspace is shared.

delete a file: no pattern, so its rules are not shown
  keep-unsaved (haram): Do not delete unsaved work.
    mani': It is yours.

push: \"git push\"
  No rule.
"
    );

    common::committed(&s.repo());
    assert_ne!(s.git(&["log", "--format=%s", "--", "rule/book.toml"]), "");
    assert_eq!(s.git(&["status", "--porcelain"]), "");
}

/// Two rules and an act, with comments and an order of their own.
const BOOK: &str = r#"# Ours.
[rules.x]
act = "commit"
hukm = "wajib"
says = "Name the files." # each time
shart = "Others work here."
hikma = "The workspace is shared."

[rules.a]
act = "push"
hukm = "haram"
says = "Do not push unasked."

[acts]
commit = ["git commit"]
"#;

#[test]
fn a_refusal_says_what_is_wrong_and_changes_nothing() {
    let s = Sandbox::with_book(BOOK);
    let add = |name, act, says| {
        s.refused(&["add", name, "--act", act, "--hukm", "wajib", "--says", says])
    };
    let taken = "A rule named 'x' is in the book already. Change it with: ai rule change x\n";
    let absent = "No rule is named 'y'. The names are in: ai rule view\n";
    let no_act = "The rule's act is empty.\n";
    let says_nothing = "The rule says nothing: --says is empty.\n";
    assert_eq!(add("x", "commit", "A."), taken);
    assert_eq!(add(" x ", "commit", "A."), taken);
    assert_eq!(add("", "commit", "A."), "The rule's name is empty.\n");
    assert_eq!(add("y", " ", "A."), no_act);
    assert_eq!(add("y", "commit", ""), says_nothing);
    assert_eq!(s.refused(&["change", "y", "--hukm", "haram"]), absent);
    assert_eq!(s.refused(&["change", "y", "--says", ""]), absent);
    assert_eq!(s.refused(&["change", "x", "--act", " "]), no_act);
    assert_eq!(s.refused(&["change", "x", "--says", ""]), says_nothing);
    assert_eq!(s.refused(&["remove", "y"]), absent);
    assert_eq!(s.refused(&["act", "", "p"]), "The act's name is empty.\n");
    assert_eq!(s.refused(&["act", "commit", " "]), "A pattern is empty.\n");

    for args in [["act", "commit"], ["change", "x"]] {
        let o = s.run(&args);
        assert_eq!(common::code(&o), 2, "{args:?}: {}", common::text(&o));
    }
    assert_eq!(fs::read_to_string(s.book()).unwrap(), BOOK);
}

#[test]
fn change_gives_only_the_fields_named() {
    let s = Sandbox::with_book(BOOK);
    assert_eq!(s.ok(&["change", "x", "--hikma", ""]), "Changed x.\n");
    let hikma = "hikma = \"The workspace is shared.\"\n";
    assert_eq!(
        fs::read_to_string(s.book()).unwrap(),
        BOOK.replace(hikma, "")
    );
}

#[test]
fn a_book_with_a_mistake_is_named_and_left_alone() {
    let s = Sandbox::with_book("[rules.x]\nact = \"commit\"\nhukm = \"must\"\nsays = \"A.\"\n");
    let add = [
        "add", "y", "--act", "commit", "--hukm", "wajib", "--says", "B.",
    ];
    for args in [
        &["view"][..],
        &add,
        &["change", "x", "--hukm", "wajib"],
        &["remove", "x"],
        &["act", "commit", "git commit"],
    ] {
        let told = s.refused(args);
        assert!(told.starts_with("~/ai/rule/book.toml:3: "), "{told}");
    }
}

#[test]
fn changes_at_once_are_all_kept() {
    let s = Sandbox::new();
    let runs: Vec<_> = (0..8)
        .map(|n| {
            common::ai(s.path())
                .args(["rule", "add", &format!("rule-{n}"), "--act", "commit"])
                .args(["--hukm", "wajib", "--says", "A."])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        })
        .collect();
    for run in runs {
        common::ok(&run.wait_with_output().unwrap());
    }
    let rules: String = (0..8)
        .map(|n| format!("  rule-{n} (wajib): A.\n"))
        .collect();
    assert_eq!(
        s.ok(&["view"]),
        format!("commit: no pattern, so its rules are not shown\n{rules}")
    );
}

#[test]
fn a_failed_commit_is_told() {
    let s = Sandbox::new();
    let add = |name| {
        s.run(&[
            "add", name, "--act", "commit", "--hukm", "wajib", "--says", "A.",
        ])
    };
    common::ok(&add("first"));
    common::committed(&s.repo());
    let git = s.repo().join(".git");
    let _committer = ai_tools::file::lock(&git.join("ai-committer.lock")).unwrap();
    fs::write(git.join("ai-commit-failed"), "git commit failed.").unwrap();
    let o = add("x");
    assert_eq!(
        common::ok(&o),
        "Added x.\nAlready on commit:\n  first (wajib): A.\n"
    );
    let told = common::stderr(&o);
    assert!(told.starts_with("The last commit of ~/ai failed"), "{told}");
}

/// A Bash call as Claude Code's hook tells it.
const COMMITS: &str = r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"cd x && but commit -m y"}}"#;

/// A rule on commit.
const ON_COMMIT: &str = r#"[acts]
commit = ["but commit"]

[rules.name-the-files]
act = "commit"
hukm = "wajib"
says = "Name the files to commit."
"#;

/// The answer to [`COMMITS`] with the book [`ON_COMMIT`].
fn on_commit() -> Value {
    let text = "\
The user's rule book (ai rule) has rules on what this call does: commit.
- Reminder (wajib), name-the-files: Name the files to commit.
The call has run. Showing them did not change or stop it.";
    json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext": text}})
}

/// The one line of JSON that `answer` is.
fn json_line(answer: &str) -> Value {
    assert_eq!(answer.find('\n'), Some(answer.len() - 1), "{answer}");
    serde_json::from_str(answer).unwrap()
}

#[test]
fn the_hook_answers_a_bash_call() {
    let s = Sandbox::with_book(ON_COMMIT);
    assert_eq!(json_line(&s.hook("claude", COMMITS)), on_commit());
}

#[test]
fn the_hook_says_nothing_when_no_rule_is_shown() {
    let s = Sandbox::new();
    assert_eq!(s.hook("claude", COMMITS), "");
    assert!(!s.repo().exists());

    let s = Sandbox::with_book(ON_COMMIT);
    let ls = COMMITS.replace("but commit", "ls");
    assert_eq!(s.hook("claude", &ls), "");
    let edit =
        r#"{"hook_event_name":"PreToolUse","tool_name":"Edit","tool_input":{"file_path":"/x"}}"#;
    assert_eq!(s.hook("claude", edit), "");

    fs::write(s.book(), ON_COMMIT.replace("wajib", "mubah")).unwrap();
    assert_eq!(s.hook("claude", COMMITS), "");
}

#[test]
fn a_book_that_cannot_be_read_is_told() {
    let s = Sandbox::with_book("[rules.x]\nact = \"commit\"\nhukm = \"must\"\nsays = \"A.\"\n");
    let answer = json_line(&s.hook("claude", COMMITS));
    let told = answer["systemMessage"].as_str().unwrap();
    let start = "ai cannot show the rules on this call: ~/ai/rule/book.toml:3: ";
    assert!(told.starts_with(start), "{told}");
    assert_eq!(answer, json!({"systemMessage": told}));

    assert_eq!(
        json_line(&s.hook("claude", "but commit")),
        json!({"systemMessage": "ai cannot show the rules on this call: the hook's input is not Claude Code's hook JSON."})
    );
    assert_eq!(
        json_line(&s.hook("codex", COMMITS)),
        json!({"systemMessage": "ai rule hook answers Claude Code's hook only, and none of codex."})
    );
}

#[test]
fn the_hook_needs_no_settings() {
    let s = Sandbox::with_book(ON_COMMIT);
    let machine = s.path().join("home/.ai");
    fs::create_dir_all(&machine).unwrap();
    fs::write(machine.join("ai.toml"), "not toml").unwrap();
    assert_eq!(json_line(&s.hook("claude", COMMITS)), on_commit());
}
