//! `ai completions` and `ai man`, which a package build runs in a sandbox: they must work with
//! an empty environment, so with no HOME, no settings and no store. Then the completion that the
//! script asks `ai` for on each Tab, with `COMPLETE` set.

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    time::SystemTime,
};

use common::{code, ok, stderr, stdout};
use tempfile::TempDir;

mod common;

/// `ai` run with an empty environment, unlike [`common::ai`], in a directory of its own.
fn ai(args: &[&str]) -> Output {
    let cwd = tempfile::TempDir::new().unwrap();
    Command::new(env!("CARGO_BIN_EXE_ai"))
        .env_clear()
        // Keeps `cargo llvm-cov`'s coverage of `ai`, as in `common::isolated`.
        .envs(std::env::var_os("LLVM_PROFILE_FILE").map(|p| ("LLVM_PROFILE_FILE", p)))
        .current_dir(cwd.path())
        .args(args)
        .output()
        .unwrap()
}

#[test]
fn completions_print_a_script_that_asks_the_ai_on_path_with_no_environment() {
    for (shell, call) in [
        ("bash", "COMPLETE=\"bash\" \\\n        \"ai\" -- "),
        ("zsh", "COMPLETE=\"zsh\" \\\n        ai -- "),
        ("fish", "(COMPLETE=fish ai -- "),
        ("elvish", "COMPLETE=\"elvish\" ai -- "),
        ("powershell", "& ai -- "),
    ] {
        let script = ok(&ai(&["completions", shell]));
        assert!(script.contains(call), "{shell}: {script}");
        assert!(
            !script.contains(env!("CARGO_BIN_EXE_ai")),
            "{shell}: {script}"
        );
        for command in ["thread", "memory", "notes", "pair-name"] {
            assert!(!script.contains(command), "{shell}: {command}: {script}");
        }
    }
}

/// A project with threads `dev`, which `[threads.dev]` describes, and `ops`, made by `ai` in
/// `root/proj`, run by [`common::ai`] with its home in `root/home`.
struct Project {
    _tmp: TempDir,
    root: PathBuf,
}

/// Before its directory goes, waits for every process its runs of `ai` started to end.
impl Drop for Project {
    fn drop(&mut self) {
        common::ended(&self.root);
    }
}

impl Project {
    fn new() -> Project {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        fs::create_dir_all(root.join("home/.ai")).unwrap();
        fs::write(
            root.join("home/.ai/ai.toml"),
            "[thread]\nsummarise-in-background = false\n\n[memory]\nsummarise-in-background = false\n",
        )
        .unwrap();
        let p = Project { _tmp: tmp, root };
        fs::create_dir_all(p.dir()).unwrap();
        // An ai.toml makes `ai init` make the directory a project, though it is no git checkout.
        fs::write(p.dir().join("ai.toml"), "").unwrap();
        for args in [
            &["init"][..],
            &["thread", "new", "dev"],
            &["thread", "new", "ops"],
        ] {
            ok(&common::ai(&p.root)
                .current_dir(p.dir())
                .args(args)
                .output()
                .unwrap());
        }
        p.describe("[threads.dev]\ndescription = \"Owns the source.\"\n");
        common::committed(&p.root.join("home/ai"));
        common::ended(&p.root);
        p
    }

    fn dir(&self) -> PathBuf {
        self.root.join("proj")
    }

    /// Adds `tables` to the project's `ai.toml`.
    fn describe(&self, tables: &str) {
        let file = self.dir().join("ai.toml");
        let text = fs::read_to_string(&file).unwrap();
        fs::write(&file, format!("{text}\n{tables}")).unwrap();
    }

    /// What Tab offers in `dir` for the last word of `words`, a command line after `ai`, as fish
    /// asks for it: one candidate a line, its help after a tab.
    fn complete(&self, dir: &Path, words: &[&str]) -> Output {
        common::ai(&self.root)
            .current_dir(dir)
            .env("COMPLETE", "fish")
            .args(["--", "ai"])
            .args(words)
            .output()
            .unwrap()
    }

    /// The candidates [`Project::complete`] offers in the project, which must print nothing on
    /// stderr.
    fn offered(&self, words: &[&str]) -> Vec<String> {
        let out = self.complete(&self.dir(), words);
        assert_eq!(stderr(&out), "", "{words:?}");
        ok(&out).lines().map(str::to_owned).collect()
    }
}

#[test]
fn completion_offers_the_projects_threads_with_their_descriptions() {
    let p = Project::new();
    let offered = p.offered(&["thread", "view", ""]);
    assert!(
        offered.contains(&"dev\tOwns the source.".into()),
        "{offered:?}"
    );
    assert!(offered.contains(&"ops".into()), "{offered:?}");
    assert_eq!(p.offered(&["view", "o"]), ["ops"]);
    assert_eq!(
        p.offered(&["thread", "zoom", "-t", ""]),
        ["dev\tOwns the source.", "ops"]
    );
    assert_eq!(
        p.offered(&["thread", "grep", "-t", "dev", "-t", "o"]),
        ["ops"]
    );
}

#[test]
fn completion_offers_the_names_without_their_descriptions_when_the_tables_are_malformed() {
    let p = Project::new();
    p.describe("[threads.ops]\ndescription = 5\n");
    assert_eq!(p.offered(&["thread", "zoom", "-t", ""]), ["dev", "ops"]);
}

#[test]
fn completion_offers_visible_commands_and_not_hidden_ones() {
    let p = Project::new();
    let offered = p.offered(&["thread", ""]);
    for visible in ["view\t", "sync\t"] {
        assert!(
            offered.iter().any(|c| c.starts_with(visible)),
            "{visible}: {offered:?}"
        );
    }
    assert!(
        !offered.iter().any(|c| c.starts_with("hook")),
        "{offered:?}"
    );
}

#[test]
fn completion_of_move_offers_projects_then_their_threads() {
    let p = Project::new();
    assert!(p.offered(&["thread", "move", ""]).contains(&"proj.".into()));
    assert_eq!(p.offered(&["thread", "move", "pr"]), ["proj."]);
    assert_eq!(
        p.offered(&["thread", "move", "proj."]),
        ["proj.dev", "proj.ops"]
    );
    assert_eq!(p.offered(&["thread", "move", "proj.d"]), ["proj.dev"]);
    assert_eq!(p.offered(&["thread", "move", "proj.dev", "pr"]), ["proj"]);
}

#[test]
fn completion_offers_claude_to_start_and_every_harness_to_read() {
    let p = Project::new();
    for words in [
        &["thread", "resume", "dev", "--harness", ""][..],
        &["resume", "--harness", ""],
        &["init", "--harness", ""],
        &["thread", "hook", "c"],
    ] {
        assert_eq!(p.offered(words), ["claude"], "{words:?}");
    }
    for words in [
        &["thread", "attach", "--harness", ""][..],
        &["thread", "sync", "--harness", ""],
        &["thread", "ingest", "--harness", ""],
        &["view", "--harness", ""],
    ] {
        assert_eq!(p.offered(words), ["claude", "codex", "pi"], "{words:?}");
    }
    assert_eq!(p.offered(&["thread", "list", "--harness", "co"]), ["codex"]);
}

#[test]
fn completion_offers_a_child_thread_beside_its_parent() {
    let p = Project::new();
    ok(&common::ai(&p.root)
        .current_dir(p.dir())
        .args(["thread", "new", "dev.pair"])
        .output()
        .unwrap());
    p.describe("[threads.\"dev.pair\"]\ndescription = \"Checks dev.\"\n");
    assert_eq!(
        p.offered(&["thread", "view", "d"]),
        ["dev\tOwns the source.", "dev.pair\tChecks dev."]
    );
    assert_eq!(
        p.offered(&["thread", "zoom", "-t", "dev."]),
        ["dev.pair\tChecks dev."]
    );
    assert_eq!(
        p.offered(&["thread", "move", "proj.dev"]),
        ["proj.dev", "proj.dev.pair"]
    );
}

#[test]
fn completion_outside_a_project_prints_nothing() {
    let p = Project::new();
    let elsewhere = p.root.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    for words in [&["thread", "zoom", "-t", ""][..], &["thread", "view", "d"]] {
        let out = p.complete(&elsewhere, words);
        assert_eq!(code(&out), 0, "{words:?}");
        assert_eq!(stdout(&out), "", "{words:?}");
        assert_eq!(stderr(&out), "", "{words:?}");
    }
}

#[test]
fn completion_writes_nothing_to_the_store() {
    let p = Project::new();
    let before = files(&p.root.join("home"));
    for words in [
        &["thread", "view", ""][..],
        &["thread", "zoom", "-t", ""],
        &["thread", "move", "proj."],
        &["resume", ""],
    ] {
        p.offered(words);
    }
    common::ended(&p.root);
    assert_eq!(files(&p.root.join("home")), before);
}

/// Every file and directory under `dir`, `~/ai` and `~/.ai` among them, with its size and the
/// time it was last changed.
fn files(dir: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let path = e.unwrap().path();
        let m = fs::symlink_metadata(&path).unwrap();
        out.push((path.clone(), m.len(), m.modified().unwrap()));
        if m.is_dir() {
            out.extend(files(&path));
        }
    }
    out.sort();
    out
}

#[test]
fn completions_refuse_an_unknown_shell() {
    let out = ai(&["completions", "csh"]);
    assert_eq!(code(&out), 2);
    assert!(out.stdout.is_empty());
    let stderr = stderr(&out);
    assert!(stderr.contains("invalid value 'csh'"), "{stderr}");
}

#[test]
fn man_writes_a_page_for_each_visible_command_with_no_environment() {
    let dir = tempfile::TempDir::new().unwrap();
    ok(&ai(&["man", dir.path().to_str().unwrap()]));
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
    for hidden in ["ai-man.1", "ai-thread-hook.1", "ai-memory-prompt-hook.1"] {
        assert!(!names.iter().any(|n| n == hidden), "{hidden}: {names:?}");
    }
}
