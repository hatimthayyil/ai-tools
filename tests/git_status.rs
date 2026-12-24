//! `ai git status`: the text it makes of what `but status --json` printed, recorded in scratch
//! GitButler workspaces (`tests/fixtures/but`), with what git adds as each workspace's git had it;
//! what it reads from git, in a repository made here with a stand-in `but`; and how it fails.
//! No test runs the real `but`.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use ai_tools::vcs::status::{Facts, Linked, Status, render};
use serde_json::{Value, json};
use tempfile::TempDir;

mod common;

/// The recorded JSON `tests/fixtures/but/<name>.json`.
fn fixture(name: &str) -> Value {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/fixtures/but/{name}.json"));
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn status(json: Value) -> Status {
    serde_json::from_value(json).unwrap()
}

/// Facts with the target `origin/main` and nothing more.
fn target() -> Facts {
    Facts {
        target: "origin/main".to_string(),
        main: PathBuf::from("/home/u/repo"),
        ..Facts::default()
    }
}

/// [`target`]'s facts with the folder `but` gives each of `worktrees`.
fn with_worktrees(worktrees: &[&str]) -> Facts {
    let folders = Path::new("/home/u/.gitbutler-worktrees/repo");
    Facts {
        worktrees: worktrees
            .iter()
            .map(|w| {
                let linked = Linked {
                    folder: folders.join(w),
                    ..Linked::default()
                };
                (w.to_string(), linked)
            })
            .collect(),
        ..target()
    }
}

/// A stack a1 <- a2 and parallel stacks b and c, one modified file.
#[test]
fn stacks_and_parallel_branches() {
    insta::assert_snapshot!(render(&status(fixture("stacks")), &target()));
}

/// integration/x holds a merge of feat/a1 and a commit of its own; feat/d is stacked on it. The
/// merge prints as any commit does.
#[test]
fn a_merge_prints_like_any_other_commit() {
    insta::assert_snapshot!(render(&status(fixture("integration")), &target()));
}

/// An update left conflict markers in a file that had uncommitted changes.
#[test]
fn a_conflicted_file_is_an_uncommitted_change() {
    insta::assert_snapshot!(render(&status(fixture("conflicted")), &target()));
}

/// A linked worktree with a commit and an added file; a renamed file; an empty branch.
#[test]
fn worktrees_renames_and_empty_branches() {
    let facts = with_worktrees(&["feat-wt"]);
    insta::assert_snapshot!(render(&status(fixture("worktree")), &facts));
}

/// feat/on-a starts from a commit of feat/a, and feat/on-wt from one of feat/on-a, which another
/// worktree has checked out; neither has a distance to the target. `unrelated` was made with
/// `git worktree add --orphan`, so `but` gives it no base.
#[test]
fn a_worktree_says_what_it_sits_on() {
    let facts = with_worktrees(&["feat-on-a", "feat-on-wt", "unrelated"]);
    insta::assert_snapshot!(render(&status(fixture("worktree-bases")), &facts));
}

/// feat/a's ref was deleted with git, so `but` leaves its stack out of the JSON, but not the
/// worktree on it.
#[test]
fn a_worktree_on_a_branch_but_leaves_out_names_the_commit() {
    let facts = with_worktrees(&["feat-on-a"]);
    let text = render(&status(fixture("worktree-on-a-lost-branch")), &facts);
    assert!(
        text.contains(
            "\nWorktree feat-on-a at /home/u/.gitbutler-worktrees/repo/feat-on-a, on commit \
             866dcfd:\n"
        ),
        "{text}"
    );
}

/// The remote-tracking branch of the target was deleted, so `but` cannot count.
#[test]
fn a_worktree_but_does_not_compare_with_the_target_says_so() {
    let mut facts = with_worktrees(&["feat-w"]);
    facts.uncounted = Some("its remote-tracking branch does not exist");
    let text = render(&status(fixture("no-remote-tracking-branch")), &facts);
    assert!(
        text.contains("/feat-w, not compared with origin/main:\n"),
        "{text}"
    );
    assert!(
        text.ends_with(
            "\nTarget origin/main, not compared: its remote-tracking branch does not exist.\n"
        ),
        "{text}"
    );
}

/// A worktree whose branch is being rebased with git has a detached HEAD.
#[test]
fn a_worktree_with_a_detached_head_has_no_branch() {
    let facts = with_worktrees(&["feat-w"]);
    insta::assert_snapshot!(render(&status(fixture("worktree-rebasing")), &facts));
}

/// The main worktree's HEAD is detached at a commit made over feat/a.
#[test]
fn commits_on_a_detached_head_are_on_no_branch() {
    let mut facts = target();
    facts.detached = true;
    insta::assert_snapshot!(render(&status(fixture("detached")), &facts));
}

/// Commits can be on no branch while HEAD is on one: feat/a's ref moved down with git.
#[test]
fn commits_no_branch_holds_are_on_no_branch() {
    let text = render(&status(fixture("detached")), &target());
    assert!(text.contains("\nNo branch, stacked on feat/a:\n"), "{text}");
}

#[test]
fn a_branch_without_commits_is_not_compared_with_the_target() {
    assert_eq!(
        render(&status(fixture("unborn")), &target()),
        "Uncommitted changes in the main checkout at /home/u/repo:\n  added u.txt\n\nTarget origin/main, not compared: the branch \
         checked out has no commits.\n"
    );
}

/// Two commits were pushed to feat/a and two to feat/w, which a linked worktree has checked out,
/// from another clone, and fetched. `but` gives those of feat/a alone.
#[test]
fn commits_only_on_a_remote_are_told() {
    let facts = with_worktrees(&["feat-w"]);
    insta::assert_snapshot!(render(&status(fixture("commits-on-remotes")), &facts));
}

/// Someone amended the second commit of feat/a and pushed it with force. `but` takes the amended
/// commit for a version of the one here and lists nothing, though it holds work missing here.
#[test]
fn a_commit_amended_on_the_remote_is_told() {
    let text = render(&status(fixture("commit-amended-on-the-remote")), &target());
    assert!(
        text.contains(
            "\nBranch feat/a, with commits only on its remote, new or from before a rewrite \
             (but's JSON does not tell which):\n"
        ),
        "{text}"
    );
}

/// A branch without commits here says both.
#[test]
fn commits_only_on_the_remote_of_an_empty_branch_are_told() {
    let mut json = fixture("commits-on-remotes");
    let branch = &mut json["stacks"][1]["branches"][0];
    assert_eq!(branch["name"], "feat/a");
    branch["commits"] = json!([]);
    branch["upstreamCommits"].as_array_mut().unwrap().pop();
    let text = render(&status(json), &target());
    assert!(
        text.contains("\nBranch feat/a, no commits, 1 commit only on its remote\n"),
        "{text}"
    );
}

#[test]
fn a_commit_without_a_message_says_so() {
    let text = render(&status(fixture("no-commit-message")), &target());
    assert!(
        text.lines().any(|l| l.ends_with(" (no commit message)")),
        "{text}"
    );
    assert!(text.lines().all(|l| l == l.trim_end()), "{text}");
}

/// A newline in a file's name, and an escape sequence and a carriage return in a subject.
#[test]
fn control_characters_print_escaped() {
    insta::assert_snapshot!(render(&status(fixture("control-characters")), &target()));
}

/// base.txt is changed in the main checkout and in feat-w. `but commit base.txt` commits the one of
/// the checkout it runs in, whichever branch it is told to put it on.
#[test]
fn a_file_changed_in_two_checkouts_is_listed_under_each() {
    let facts = with_worktrees(&["feat-w"]);
    let text = render(&status(fixture("same-file-in-two-checkouts")), &facts);
    assert!(
        text.starts_with(
            "Uncommitted changes in the main checkout at /home/u/repo:\n  modified base.txt\n\
             Uncommitted changes in worktree feat-w:\n  modified base.txt\n\n"
        ),
        "{text}"
    );
}

/// `but` 0.23.5's CLI cannot assign a change to a stack, so this moves the recorded change into
/// a stack's `assignedChanges`, where the GitButler app puts it.
#[test]
fn a_change_assigned_to_a_stack_names_it() {
    let mut json = fixture("stacks");
    let change = json["uncommittedChanges"].as_array_mut().unwrap().remove(0);
    json["stacks"][2]["assignedChanges"] = json!([change]);
    let text = render(&status(json), &target());
    assert!(text.starts_with(
        "Uncommitted changes in the main checkout at /home/u/repo:\n  modified base2.txt, assigned to the stack of feat/a2\n"
    ));
}

#[test]
fn nothing_uncommitted_and_a_target_up_to_date() {
    let mut json = fixture("stacks");
    json["uncommittedChanges"] = json!([]);
    let text = render(&status(json), &target());
    assert!(text.starts_with("No uncommitted changes.\n"), "{text}");
    assert!(
        text.ends_with("Target origin/main, up to date.\n"),
        "{text}"
    );
}

#[test]
fn a_target_ahead_of_the_workspace_says_how_many_commits() {
    for (behind, said) in [(1, "1 commit behind"), (2, "2 commits behind")] {
        let mut json = fixture("stacks");
        json["upstreamState"]["behind"] = json!(behind);
        let text = render(&status(json), &target());
        assert!(
            text.ends_with(&format!("Target origin/main, {said}.\n")),
            "{text}"
        );
    }
}

/// A field `ai` doesn't use is ignored, however `but` came to print it.
#[test]
fn a_field_ai_does_not_use_is_ignored() {
    let mut json = fixture("stacks");
    let want = render(&status(json.clone()), &target());
    json["stacks"][0]["branches"][0]["mergeStatus"] = json!("clean");
    json["newTopLevel"] = json!({"a": [1, 2]});
    json["uncommittedChanges"][0]["hunks"] = json!(3);
    assert_eq!(render(&status(json), &target()), want);
}

/// A kind of change `ai` doesn't know prints as `but` names it.
#[test]
fn a_kind_of_change_ai_does_not_know_prints_as_but_names_it() {
    let mut json = fixture("stacks");
    json["uncommittedChanges"][0]["changeType"] = json!("typeChanged");
    let text = render(&status(json), &target());
    assert!(
        text.starts_with(
            "Uncommitted changes in the main checkout at /home/u/repo:\n  typeChanged base2.txt\n"
        ),
        "{text}"
    );
}

/// A git repository for `ai git status` to read, its commits made at fixed times so their ids
/// are the same on every run, and a stand-in `but` that prints what it is given.
struct Repo {
    tmp: TempDir,
}

impl Repo {
    fn new() -> Repo {
        let r = Repo {
            tmp: TempDir::new().unwrap(),
        };
        fs::create_dir_all(r.dir()).unwrap();
        fs::create_dir_all(r.bin()).unwrap();
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn dir(&self) -> PathBuf {
        self.tmp.path().join("work")
    }

    fn bin(&self) -> PathBuf {
        self.tmp.path().join("bin")
    }

    /// `git args` in the repository, which must succeed; what it printed, trimmed.
    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(self.dir())
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "T")
            .env("GIT_AUTHOR_EMAIL", "t@localhost")
            .env("GIT_COMMITTER_NAME", "T")
            .env("GIT_COMMITTER_EMAIL", "t@localhost")
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", common::text(&out));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// A commit of the file `name` on the current branch; its id.
    fn commit(&self, name: &str, msg: &str) -> String {
        fs::write(self.dir().join(name), msg).unwrap();
        self.git(&["add", name]);
        self.git(&["commit", "-q", "-m", msg]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Marks the repository as GitButler does when it has a workspace targeting `origin/main`, which
    /// was fetched at the current commit.
    fn enrol(&self) {
        self.git(&["config", "remote.origin.url", "../origin.git"]);
        let fetch = "+refs/heads/*:refs/remotes/origin/*";
        self.git(&["config", "remote.origin.fetch", fetch]);
        self.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        self.git(&["config", "gitbutler.project.targetref", "refs/heads/main"]);
        self.git(&["config", "branch.main.remote", "origin"]);
        self.git(&["config", "branch.main.merge", "refs/heads/main"]);
    }

    /// Puts a `but` on PATH that runs `script`.
    fn but(&self, script: &str) {
        let path = self.bin().join("but");
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Puts a `but` on PATH that prints `json`.
    fn but_prints(&self, json: &Value) {
        let file = self.tmp.path().join("status.json");
        fs::write(&file, json.to_string()).unwrap();
        self.but(&format!("cat '{}'", file.display()));
    }

    /// `ai git status` run in the repository, with the stand-in `but` first on PATH.
    fn status(&self) -> Output {
        self.status_in(&self.dir())
    }

    /// [`Repo::status`] run in `dir`.
    fn status_in(&self, dir: &Path) -> Output {
        common::ai(self.tmp.path())
            .args(["git", "status"])
            .current_dir(dir)
            .env(
                "PATH",
                format!("{}:{}", self.bin().display(), common::path()),
            )
            .output()
            .unwrap()
    }
}

/// The target is named from git's config; no commit is read, so ids `but` gives that git lacks
/// do no harm.
#[test]
fn the_target_is_named_from_git_config() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    r.but_prints(&fixture("stacks"));
    let o = r.status();
    assert!(
        common::ok(&o).ends_with("\nTarget origin/main, up to date.\n"),
        "{}",
        common::text(&o)
    );
}

/// What `but` lists as the worktree `name`, taken from a recording, with nothing on it.
fn worktree(name: &str) -> Value {
    let mut w = fixture("worktree")["worktrees"][0].take();
    w["name"] = json!(name);
    w
}

/// The folder comes from git by the worktree's name, so a detached one has its own too. A
/// worktree whose files in `.git` are damaged, which `but` leaves out, does no harm.
#[test]
fn worktrees_are_found_in_git_by_name() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    for name in ["one", "damaged"] {
        r.git(&["worktree", "add", "-q", "--detach", &format!("../{name}")]);
    }
    fs::write(r.dir().join(".git/worktrees/damaged/gitdir"), "").unwrap();
    let mut json = fixture("stacks");
    let mut one = worktree("one");
    one["reference"] = json!(null);
    json["worktrees"] = json!([one]);
    r.but_prints(&json);
    let text = common::ok(&r.status());
    let at = r.tmp.path().canonicalize().unwrap().join("one");
    assert!(
        text.contains(&format!("\nWorktree one at {}:\n", at.display())),
        "{text}"
    );
}

/// A merge in a linked worktree stopped at a conflict in base.txt. `but` lists the worktree's added
/// file and leaves the conflicted one out.
#[test]
fn a_conflicted_file_of_a_worktree_is_read_from_git() {
    let r = Repo::new();
    r.commit("base.txt", "base");
    r.enrol();
    r.git(&["worktree", "add", "-q", "-b", "feat/w", "../feat-w"]);
    r.commit("base.txt", "theirs");
    let w = r.tmp.path().join("feat-w");
    fs::write(w.join("base.txt"), "ours").unwrap();
    r.git(&["-C", "../feat-w", "commit", "-q", "-a", "-m", "ours"]);
    let merge = Command::new("git")
        .args(["merge", "-q", "main"])
        .current_dir(&w)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_COMMITTER_NAME", "T")
        .env("GIT_COMMITTER_EMAIL", "t@localhost")
        .output()
        .unwrap();
    assert!(!merge.status.success(), "{}", common::text(&merge));
    r.but_prints(&fixture("worktree-conflicted"));
    let text = common::ok(&r.status());
    assert_eq!(text.matches("base.txt").count(), 1, "{text}");
    assert!(
        text.starts_with(
            "Uncommitted changes in worktree feat-w:\n  added d.txt\n  conflicted base.txt\n\n"
        ),
        "{text}"
    );
}

/// The main checkout is named by its own folder, also from inside a linked worktree.
#[test]
fn the_main_checkout_is_named_from_a_linked_worktree_too() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    r.git(&["worktree", "add", "-q", "-b", "feat/w", "../feat-w"]);
    r.but_prints(&fixture("same-file-in-two-checkouts"));
    let main = r.dir().canonicalize().unwrap();
    let head = format!(
        "Uncommitted changes in the main checkout at {}:\n",
        main.display()
    );
    for dir in [r.dir(), r.tmp.path().join("feat-w")] {
        let text = common::ok(&r.status_in(&dir));
        assert!(text.starts_with(&head), "{text}");
    }
}

#[test]
fn a_worktree_git_does_not_know_fails() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    let mut json = fixture("stacks");
    json["worktrees"] = json!([worktree("gone")]);
    r.but_prints(&json);
    let o = r.status();
    assert_eq!(common::code(&o), 1, "{}", common::text(&o));
    assert_eq!(
        common::stderr(&o),
        "but lists worktree gone, but git has no worktree of that name.\n"
    );
}

/// The JSON gives a detached HEAD's commits no branch name; git tells why. From a linked worktree
/// too, it is the main worktree's HEAD that counts.
#[test]
fn a_detached_head_is_read_from_the_main_worktree() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    r.git(&["worktree", "add", "-q", "-b", "wt", "../wt"]);
    r.but_prints(&fixture("detached"));
    let said = "\nNo branch (detached HEAD), stacked on feat/a:\n";
    let text = common::ok(&r.status());
    assert!(!text.contains(said), "{text}");
    r.git(&["checkout", "-q", "--detach"]);
    for dir in [r.dir(), r.tmp.path().join("wt")] {
        let text = common::ok(&r.status_in(&dir));
        assert!(text.contains(said), "{text}");
    }
}

/// `but` gives no upstream state while the branch checked out has no commits, and for that alone.
#[test]
fn no_upstream_state_on_a_branch_with_commits_fails() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    r.but_prints(&fixture("unborn"));
    let o = r.status();
    assert_eq!(common::code(&o), 1, "{}", common::text(&o));
    assert_eq!(
        common::stderr(&o),
        "but status --json does not say how far behind the target the workspace is.\n"
    );
    r.git(&["checkout", "-q", "--orphan", "new"]);
    let text = common::ok(&r.status());
    assert!(
        text.contains("the branch checked out has no commits"),
        "{text}"
    );
}

/// During `but resolve <commit>` with one of the commit's two files resolved, then both.
#[test]
fn a_conflict_being_resolved_shows_its_files() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    let mut json = fixture("resolving");
    r.but_prints(&json);
    insta::assert_snapshot!(common::ok(&r.status()));
    json["conflicted_files"] = json!([]);
    json["resolved_files"] = json!(["r.txt", "s.txt"]);
    r.but_prints(&json);
    let text = common::ok(&r.status());
    assert!(
        text.ends_with("\n\nNo file still has conflicts.\nResolved files:\n  r.txt\n  s.txt\n"),
        "{text}"
    );
}

/// `but` says 0 commits behind when it cannot count them: with no remote-tracking branch or no
/// local one, recorded with neither compared, or with no remote and a target that has moved.
#[test]
fn a_target_but_cannot_count_on_is_not_up_to_date() {
    let r = Repo::new();
    let base = r.commit("base", "base");
    r.enrol();
    let mut json = fixture("no-remote-tracking-branch");
    json["worktrees"] = json!([]);
    r.but_prints(&json);
    let ends = |line: &str| {
        let text = common::ok(&r.status());
        assert!(text.ends_with(&format!("\n\n{line}\n")), "{text}");
    };
    ends("Target origin/main, up to date.");
    r.git(&["update-ref", "-d", "refs/remotes/origin/main"]);
    ends("Target origin/main, not compared: its remote-tracking branch does not exist.");
    r.git(&["update-ref", "refs/remotes/origin/main", &base]);
    r.git(&["checkout", "-q", "-b", "work"]);
    r.git(&["update-ref", "-d", "refs/heads/main"]);
    ends("Target origin/main, not compared: its local branch does not exist.");
    r.git(&["update-ref", "refs/heads/main", &base]);
    r.git(&["config", "--unset", "branch.main.remote"]);
    r.git(&["config", "gitbutler.project.targetCommitId", &base]);
    ends("Target main, up to date.");
    let moved = r.commit("more", "more");
    r.git(&["update-ref", "refs/heads/main", &moved]);
    ends("Target main, not compared: it has moved since the workspace last took it in.");
}

#[test]
fn outside_a_git_repository_it_fails() {
    let r = Repo::new();
    fs::remove_dir_all(r.dir().join(".git")).unwrap();
    let o = r.status();
    assert_eq!(common::code(&o), 1, "{}", common::text(&o));
    assert!(
        common::stderr(&o).contains("is in no git repository"),
        "{}",
        common::text(&o)
    );
}

/// `but status` would set up a workspace; `ai git status` does not run it.
#[test]
fn a_repository_without_a_workspace_fails_before_but_runs() {
    let r = Repo::new();
    r.commit("base", "base");
    let ran = r.tmp.path().join("ran");
    r.but(&format!("touch '{}'", ran.display()));
    let o = r.status();
    assert_eq!(common::code(&o), 1, "{}", common::text(&o));
    let e = common::stderr(&o);
    assert!(e.contains("has no GitButler workspace"), "{e}");
    assert_eq!(e.lines().count(), 1, "{e}");
    assert!(!ran.exists(), "but ran");
}

#[test]
fn a_failing_but_fails_with_what_it_said() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    r.but("echo 'Error: the workspace is broken' >&2; echo 'Hint: fix it' >&2; exit 3");
    let o = r.status();
    assert_eq!(common::code(&o), 1, "{}", common::text(&o));
    assert_eq!(
        common::stderr(&o),
        "but status --json failed (exit status: 3): Error: the workspace is broken Hint: fix \
         it\n"
    );
    assert_eq!(common::stdout(&o), "");
}

#[test]
fn without_but_it_fails() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    let o = common::ai(r.tmp.path())
        .args(["git", "status"])
        .current_dir(r.dir())
        .env("PATH", r.bin())
        .output()
        .unwrap();
    assert_eq!(common::code(&o), 1, "{}", common::text(&o));
    assert_eq!(
        common::stderr(&o),
        "Cannot run but: there is no but program on PATH.\n"
    );
}

/// A field `ai` uses that is missing fails with one line and prints nothing.
#[test]
fn json_missing_a_field_ai_uses_fails_and_prints_nothing() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    let mut json = fixture("stacks");
    json["stacks"][0]["branches"][0]["commits"][0]
        .as_object_mut()
        .unwrap()
        .remove("message");
    r.but_prints(&json);
    let o = r.status();
    assert_eq!(common::code(&o), 1, "{}", common::text(&o));
    let e = common::stderr(&o);
    assert_eq!(e.lines().count(), 1, "{e}");
    assert!(
        e.contains("but status --json printed what ai cannot read"),
        "{e}"
    );
    assert!(e.contains("missing field `message`"), "{e}");
    assert_eq!(common::stdout(&o), "");
}

/// A field that can be null but is never left out fails when it is missing.
#[test]
fn json_missing_a_field_that_can_be_null_fails() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    for (at, field) in [
        ("", "upstreamState"),
        ("/worktrees/0", "reference"),
        ("/worktrees/0", "base"),
    ] {
        let mut json = fixture("worktree");
        let object = json.pointer_mut(at).unwrap().as_object_mut().unwrap();
        object.remove(field).unwrap();
        r.but_prints(&json);
        let o = r.status();
        assert_eq!(common::code(&o), 1, "{}", common::text(&o));
        let e = common::stderr(&o);
        assert!(e.contains(&format!("missing field `{field}`")), "{e}");
    }
}

/// A field `ai` uses that has another type fails the same way.
#[test]
fn json_with_a_field_of_the_wrong_type_fails_and_prints_nothing() {
    let r = Repo::new();
    r.commit("base", "base");
    r.enrol();
    let mut json = fixture("stacks");
    json["upstreamState"]["behind"] = json!("many");
    r.but_prints(&json);
    let o = r.status();
    assert_eq!(common::code(&o), 1, "{}", common::text(&o));
    let e = common::stderr(&o);
    assert_eq!(e.lines().count(), 1, "{e}");
    assert!(e.contains("invalid type"), "{e}");
    assert_eq!(common::stdout(&o), "");
}
