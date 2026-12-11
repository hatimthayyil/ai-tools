//! `ai git status` as a pure function: what `but status --json` printed and what git adds to it,
//! in, plain text out.
//!
//! `but`'s JSON gives the uncommitted changes, the stacks with their branches and commits, the
//! linked worktrees and how far behind the target the workspace is. git gives what the JSON
//! leaves out: the target's name and each linked worktree's folder ([`Facts`]). [`render`] writes
//! the two as plain ASCII lines, the structure carried by indentation and words, with the
//! identifiers `but`'s commands take: a path for an uncommitted file, a full name for a branch
//! and `but`'s short id for a commit.

use std::{collections::HashMap, fmt::Write, path::PathBuf};

use serde::Deserialize;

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
    /// The linked worktrees `but` made. Printed only when there are some.
    #[serde(default)]
    pub worktrees: Vec<Worktree>,
    /// The target as last fetched.
    pub upstream_state: Upstream,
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
    pub name: String,
    pub commits: Vec<Commit>,
}

/// A commit as `but` gives it. `conflicted` is null where `but` doesn't tell.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub cli_id: String,
    pub message: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub conflicted: Option<bool>,
}

/// The target as last fetched.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Upstream {
    /// How many commits the target has that the workspace's base lacks.
    pub behind: u64,
}

/// A linked worktree `but` made, with the branches it has checked out.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    pub name: String,
    /// The ref of the branch it has checked out, as `refs/heads/feat/x`.
    pub reference: String,
    pub base: WorktreeBase,
    pub uncommitted_changes: Vec<Change>,
    pub branches: Vec<Branch>,
}

/// The commit a linked worktree's branches sit on.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeBase {
    /// How many commits the target has that the worktree's base lacks.
    pub behind: u64,
}

/// What git tells that `but status --json` doesn't.
#[derive(Debug, Default)]
pub struct Facts {
    /// The target's name, as `origin/main`.
    pub target: String,
    /// Each linked worktree's folder, by the ref of the branch it has checked out.
    pub worktrees: HashMap<String, PathBuf>,
}

/// The status as plain text: the uncommitted changes, each stack's branches with their commits,
/// each linked worktree's, then the target.
pub fn render(status: &Status, facts: &Facts) -> String {
    let mut out = String::new();
    uncommitted(&mut out, status);
    for stack in &status.stacks {
        out.push('\n');
        branches(&mut out, "", &stack.branches);
    }
    for w in &status.worktrees {
        out.push('\n');
        let at = facts
            .worktrees
            .get(&w.reference)
            .map(|p| format!(" at {}", p.display()))
            .unwrap_or_default();
        let behind = match w.base.behind {
            0 => String::new(),
            n => format!(", {} behind {}", commits(n), facts.target),
        };
        let _ = writeln!(out, "Worktree {}{at}{behind}:", w.name);
        branches(&mut out, "  ", &w.branches);
    }
    out.push('\n');
    target(&mut out, status, facts);
    out
}

/// The uncommitted changes: the main worktree's, assigned ones naming their stack, conflicted
/// files, then each linked worktree's; or one line saying there are none.
fn uncommitted(out: &mut String, status: &Status) {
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
                top.name
            ));
        }
    }
    for path in &status.conflicted_files {
        lines.push(format!("conflicted {path}"));
    }
    for w in &status.worktrees {
        for c in &w.uncommitted_changes {
            lines.push(format!("{}, in worktree {}", change(c), w.name));
        }
    }
    if lines.is_empty() {
        out.push_str("No uncommitted changes.\n");
        return;
    }
    out.push_str("Uncommitted changes:\n");
    for l in lines {
        let _ = writeln!(out, "  {l}");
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
    format!("{kind} {}", c.file_path)
}

/// The branches of a stack, the top one first, each saying which branch it is stacked on, if one.
/// Each line starts with `indent`.
fn branches(out: &mut String, indent: &str, branches: &[Branch]) {
    for (i, b) in branches.iter().enumerate() {
        let on = match branches.get(i + 1) {
            Some(below) => format!(", stacked on {}", below.name),
            None => String::new(),
        };
        let end = if b.commits.is_empty() {
            ", no commits"
        } else {
            ":"
        };
        let _ = writeln!(out, "{indent}Branch {}{on}{end}", b.name);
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

/// The target's line: its name and how far behind it the workspace is.
fn target(out: &mut String, status: &Status, facts: &Facts) {
    let behind = match status.upstream_state.behind {
        0 => "up to date".to_string(),
        n => format!("{} behind", commits(n)),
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

/// A message's first line.
fn subject(message: &str) -> &str {
    message.lines().next().unwrap_or("").trim_end()
}
