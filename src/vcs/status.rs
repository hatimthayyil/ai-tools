//! `ai git status` as a pure function: what `but status --json` printed and what git adds to it,
//! in, plain text out.
//!
//! `but`'s JSON gives the uncommitted changes, the stacks with their branches and commits, the
//! linked worktrees and how far behind the target the workspace is. git gives what the JSON
//! leaves out, as the target's name and each linked worktree's folder ([`Facts`]). [`render`] writes
//! the two as plain lines, the structure carried by indentation and words, with the
//! identifiers `but`'s commands take: a path for an uncommitted file, a full name for a branch
//! and `but`'s short id for a commit. While `but resolve` has a conflicted commit checked out,
//! the JSON gives that commit's files in place of all this, and [`render_resolution`] writes them.

use std::{borrow::Cow, collections::HashMap, fmt::Write, path::PathBuf};

use serde::{Deserialize, de::IgnoredAny};

/// The part of what `but status --json` prints that the output uses. Other fields are ignored;
/// one of these that is missing or of another type fails the read.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// The changes of the main worktree no stack holds.
    pub uncommitted_changes: Vec<Change>,
    /// The main worktree's files with conflict markers left by an update, which `but` leaves out
    /// of [`Status::uncommitted_changes`]. Printed only when there are some.
    #[serde(default)]
    pub conflicted_files: Vec<String>,
    /// The stacks of the workspace, each a block of its own.
    pub stacks: Vec<Stack>,
    /// The linked worktrees `but` lists, also those made with `git worktree add`. Printed only when
    /// there are some.
    #[serde(default)]
    pub worktrees: Vec<Worktree>,
    /// The target as last fetched; null while the checkout's branch has no commits.
    #[serde(deserialize_with = "Option::deserialize")]
    pub upstream_state: Option<Upstream>,
}

/// What `but status --json` prints in place of a [`Status`] from `but resolve <commit>`, which
/// checks a conflicted commit out, until `but resolve finish` or `but resolve cancel`.
#[derive(Debug, Deserialize)]
pub struct Resolution {
    /// The files that still have conflicts.
    pub conflicted_files: Vec<String>,
    /// The files that had conflicts and have none left.
    pub resolved_files: Vec<String>,
}

/// An uncommitted change to a file.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    /// The file's path from the worktree's root; for a rename, its new path.
    pub file_path: String,
    /// `but`'s word for the kind of change: `added`, `removed`, `modified`, `renamed` or, from a
    /// newer `but`, another, which is printed as it is.
    pub change_type: String,
}

/// A stack: branches one on another, the top one first.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stack {
    /// The uncommitted changes `but` has assigned to this stack.
    pub assigned_changes: Vec<Change>,
    pub branches: Vec<Branch>,
}

/// A branch and the commits it has over the branch it sits on, the newest first.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Branch {
    /// Its full name; empty for commits no branch holds, as on a detached HEAD.
    pub name: String,
    pub commits: Vec<Commit>,
    /// The commits only its remote has, without those `but` takes for other versions of commits here:
    /// older ones, from before a rewrite here, or newer ones, rewritten elsewhere. Always empty for
    /// a branch of a linked worktree, whatever its remote has.
    pub upstream_commits: Vec<IgnoredAny>,
    /// `but`'s word for how the branch stands to its remote. [`FORCE`] is the one read here.
    pub branch_status: String,
}

/// The [`Branch::branch_status`] of a branch whose remote has commits it lacks, whether pushed by
/// others, rewritten here or rewritten elsewhere, and whether or not the branch has commits of its
/// own to push.
const FORCE: &str = "unpushedCommitsRequiringForce";

/// A commit as `but` gives it. `conflicted` is null where `but` doesn't tell.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub cli_id: String,
    pub commit_id: String,
    pub message: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub conflicted: Option<bool>,
}

/// The target as last fetched.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Upstream {
    /// How many commits the target has that the workspace's base lacks; 0 also when `but` cannot
    /// tell ([`Facts::uncounted`]).
    pub behind: u64,
}

/// A linked worktree `but` lists, with the branches it has checked out.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    /// Its name in git, the folder of `.git/worktrees` that is its own.
    pub name: String,
    /// The ref of the branch it has checked out, as `refs/heads/feat/x`; null while its HEAD is
    /// detached, as during a rebase.
    #[serde(deserialize_with = "Option::deserialize")]
    pub reference: Option<String>,
    /// Null when `but` finds no history it has in common with the workspace or the target.
    #[serde(deserialize_with = "Option::deserialize")]
    pub base: Option<WorktreeBase>,
    pub uncommitted_changes: Vec<Change>,
    pub branches: Vec<Branch>,
}

/// The commit a linked worktree's branches sit on.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeBase {
    pub commit_id: String,
    /// Whether the commit is one of a stack's or of another worktree's, not one of the target's.
    pub in_workspace: bool,
    /// How many commits the target has that the worktree's base lacks. Absent when the base is in
    /// the workspace, and when the target's remote-tracking branch doesn't exist.
    pub behind: Option<u64>,
}

/// What git tells that `but status --json` doesn't.
#[derive(Debug, Default)]
pub struct Facts {
    /// The target's name, as `origin/main`.
    pub target: String,
    /// Why the 0 `but` gives for the commits the workspace lacks of the target isn't a count, when
    /// it isn't one.
    pub uncounted: Option<&'static str>,
    /// The main worktree's folder.
    pub main: PathBuf,
    /// Whether the main worktree's HEAD is detached.
    pub detached: bool,
    /// What git tells of each linked worktree, by the worktree's name.
    pub worktrees: HashMap<String, Linked>,
}

/// What git tells of a linked worktree.
#[derive(Debug, Default)]
pub struct Linked {
    pub folder: PathBuf,
    /// Its files with unresolved conflicts, which `but` gives for the main worktree alone.
    pub conflicted: Vec<String>,
}

/// The status as plain text: the uncommitted changes, each stack's branches with their commits,
/// each linked worktree's, then the target.
pub fn render(status: &Status, facts: &Facts) -> String {
    let mut out = String::new();
    uncommitted(&mut out, status, facts);
    for stack in &status.stacks {
        out.push('\n');
        branches(&mut out, "", &stack.branches, facts.detached);
    }
    for w in &status.worktrees {
        out.push('\n');
        let at = facts
            .worktrees
            .get(&w.name)
            .map(|l| format!(" at {}", path(&l.folder.to_string_lossy())))
            .unwrap_or_default();
        let base = base(w, status, facts);
        let _ = writeln!(out, "Worktree {}{at}{base}:", w.name);
        branches(&mut out, "  ", &w.branches, w.reference.is_none());
    }
    out.push('\n');
    target(&mut out, status, facts);
    out
}

/// The status as plain text while a conflicted commit is being resolved: its files that still have
/// conflicts, then those that have none left.
pub fn render_resolution(resolution: &Resolution) -> String {
    let mut out =
        "A commit's conflicts are being resolved. Branches and uncommitted changes are not \
                   shown until but resolve finish or but resolve cancel.\n\n"
            .to_string();
    match resolution.conflicted_files.is_empty() {
        true => out.push_str("No file still has conflicts.\n"),
        false => files(
            &mut out,
            "Files with conflicts",
            &resolution.conflicted_files,
        ),
    }
    if !resolution.resolved_files.is_empty() {
        files(&mut out, "Resolved files", &resolution.resolved_files);
    }
    out
}

/// `title`, then each of `paths` on a line of its own.
fn files(out: &mut String, title: &str, paths: &[String]) {
    let _ = writeln!(out, "{title}:");
    for p in paths {
        let _ = writeln!(out, "  {}", path(p));
    }
}

/// What the worktree `w` sits on, for its header: the commit, if a branch of the workspace or of
/// another worktree holds it, else how far behind the target it is, if it is.
fn base(w: &Worktree, status: &Status, facts: &Facts) -> String {
    let target = &facts.target;
    match &w.base {
        None => format!(", no history found in common with {target}"),
        Some(b) if b.in_workspace => format!(", on commit {}", holder(&b.commit_id, status)),
        Some(b) => match b.behind {
            None => format!(", not compared with {target}"),
            Some(0) => String::new(),
            Some(n) => format!(", {} behind {target}", commits(n)),
        },
    }
}

/// The commit with the full id `id` as `but`'s id and the branch that holds it. `but` can leave
/// that branch out of its JSON; the commit is then named by the start of its full id alone.
fn holder(id: &str, status: &Status) -> String {
    let stacks = status.stacks.iter().flat_map(|s| &s.branches);
    let worktrees = status.worktrees.iter().flat_map(|w| &w.branches);
    for b in stacks.chain(worktrees) {
        if let Some(c) = b.commits.iter().find(|c| c.commit_id == id) {
            return format!("{} of {}", c.cli_id, name(b));
        }
    }
    id.chars().take(7).collect()
}

/// The uncommitted changes under the checkout each is in, since `but` finds a file by its path
/// only in the checkout it runs in: the main worktree's, assigned ones naming their stack, then
/// each linked worktree's, conflicted files last; or one line saying there are none in any.
fn uncommitted(out: &mut String, status: &Status, facts: &Facts) {
    let mut lines = Vec::new();
    for c in &status.uncommitted_changes {
        lines.push(change(c));
    }
    for s in &status.stacks {
        let Some(top) = s.branches.first() else {
            continue;
        };
        for c in &s.assigned_changes {
            lines.push(format!(
                "{}, assigned to the stack of {}",
                change(c),
                name(top)
            ));
        }
    }
    for p in &status.conflicted_files {
        lines.push(format!("conflicted {}", path(p)));
    }
    let main = format!(
        "the main checkout at {}",
        path(&facts.main.to_string_lossy())
    );
    let mut checkouts = vec![(main, lines)];
    for w in &status.worktrees {
        let mut lines: Vec<String> = w.uncommitted_changes.iter().map(change).collect();
        for p in facts
            .worktrees
            .get(&w.name)
            .iter()
            .flat_map(|l| &l.conflicted)
        {
            lines.push(format!("conflicted {}", path(p)));
        }
        checkouts.push((format!("worktree {}", w.name), lines));
    }
    checkouts.retain(|(_, lines)| !lines.is_empty());
    if checkouts.is_empty() {
        out.push_str("No uncommitted changes.\n");
    }
    for (checkout, lines) in checkouts {
        let _ = writeln!(out, "Uncommitted changes in {checkout}:");
        for l in lines {
            let _ = writeln!(out, "  {l}");
        }
    }
}

/// An uncommitted change: its kind, then its path.
fn change(c: &Change) -> String {
    let kind = match c.change_type.as_str() {
        "added" => "added",
        "removed" => "deleted",
        "modified" => "modified",
        "renamed" => "renamed to",
        other => other,
    };
    format!("{kind} {}", path(&c.file_path))
}

/// A path as it is, or, when it holds a control character such as a newline, in quotes with the
/// character escaped, so that it stays on its line and the terminal doesn't act on it.
fn path(path: &str) -> Cow<'_, str> {
    match path.contains(char::is_control) {
        true => format!("{path:?}").into(),
        false => path.into(),
    }
}

/// How a line that isn't the branch's own calls a branch.
fn name(b: &Branch) -> &str {
    match b.name.as_str() {
        "" => "no branch",
        name => name,
    }
}

/// The branches of a stack, the top one first, each saying which branch it is stacked on, if one.
/// Commits no branch holds print as `No branch`, which says so when it is for a `detached` HEAD.
/// Each line starts with `indent`.
fn branches(out: &mut String, indent: &str, branches: &[Branch], detached: bool) {
    for (i, b) in branches.iter().enumerate() {
        let on = match branches.get(i + 1) {
            Some(below) => format!(", stacked on {}", name(below)),
            None => String::new(),
        };
        let (none, end) = match b.commits.is_empty() {
            true => (", no commits", ""),
            false => ("", ":"),
        };
        let remote = remote(b);
        let title = match b.name.as_str() {
            "" if detached => "No branch (detached HEAD)".to_string(),
            "" => "No branch".to_string(),
            name => format!("Branch {name}"),
        };
        let _ = writeln!(out, "{indent}{title}{on}{none}{remote}{end}");
        for c in &b.commits {
            let conflicted = if c.conflicted == Some(true) {
                " (conflicted)"
            } else {
                ""
            };
            let _ = writeln!(
                out,
                "{indent}  {} {}{conflicted}",
                c.cli_id,
                subject(&c.message)
            );
        }
    }
}

/// What only the remote of `b` has, for its header, or nothing if `but` tells of nothing. Where
/// `but` lists no commits ([`Branch::upstream_commits`]), its [`FORCE`] still tells that there are
/// some.
fn remote(b: &Branch) -> String {
    match b.upstream_commits.len() {
        0 if b.branch_status == FORCE => ", with commits only on its remote, new or from \
             before a rewrite (but's JSON does not tell which)"
            .to_string(),
        0 => String::new(),
        n => format!(", {} only on its remote", commits(n as u64)),
    }
}

/// The target's line: its name and how far behind it the workspace is.
fn target(out: &mut String, status: &Status, facts: &Facts) {
    let behind = match status.upstream_state.as_ref().map(|u| u.behind) {
        None => "not compared: the branch checked out has no commits".to_string(),
        Some(0) => match facts.uncounted {
            Some(why) => format!("not compared: {why}"),
            None => "up to date".to_string(),
        },
        Some(n) => format!("{} behind", commits(n)),
    };
    let _ = writeln!(out, "Target {}, {behind}.", facts.target);
}

/// `1 commit`, `2 commits`.
fn commits(n: u64) -> String {
    match n {
        1 => "1 commit".to_string(),
        n => format!("{n} commits"),
    }
}

/// A message's first line with text, or `but`'s words for a message with none. Its control
/// characters other than tabs are escaped, so that the terminal doesn't act on them.
fn subject(message: &str) -> String {
    let mut lines = message.lines().map(str::trim_end);
    let line = lines.find(|l| !l.is_empty());
    let line = line.unwrap_or("(no commit message)");
    let mut out = String::with_capacity(line.len());
    for c in line.chars() {
        match c.is_control() && c != '\t' {
            true => out.extend(c.escape_default()),
            false => out.push(c),
        }
    }
    out
}
