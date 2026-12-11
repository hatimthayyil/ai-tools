//! What `ai git status` reads: `but status --json`, run as a program, and from git config and its
//! worktrees, read with gix, the [`Facts`] the JSON leaves out. It reads no commit. It writes
//! nothing.

use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, anyhow, bail};
use gix::bstr::ByteSlice;

use super::status::{Facts, Status};
use crate::{command, file::pretty};

/// The config key in which `but` keeps its target's ref: present once a repository has a
/// GitButler workspace.
const TARGET: &str = "gitbutler.project.targetref";

/// The status of the GitButler workspace of the repository at `dir` as [`super::status::render`]
/// writes it.
pub fn status(dir: &Path) -> Result<String> {
    let repo = workspace(dir)?;
    let status = but(dir)?;
    let facts = facts(&repo, &status)?;
    Ok(super::status::render(&status, &facts))
}

/// The repository at `dir`, which must have a GitButler workspace. Checked before `but` runs,
/// since `but status` sets up a workspace in a repository that has none.
fn workspace(dir: &Path) -> Result<gix::Repository> {
    let repo =
        gix::discover(dir).with_context(|| format!("{} is in no git repository.", pretty(dir)))?;
    if repo.config_snapshot().string(TARGET).is_none() {
        bail!(
            "The repository at {} has no GitButler workspace: its git config has no {TARGET}.",
            pretty(repo.workdir().unwrap_or(repo.git_dir()))
        );
    }
    Ok(repo)
}

/// What `but status --json`, run in `dir`, printed. Fails with what `but` said when it fails,
/// and names the part it cannot read when it prints what [`Status`] does not hold.
fn but(dir: &Path) -> Result<Status> {
    let mut c = Command::new("but");
    c.args(["status", "--json"])
        .current_dir(dir)
        .stderr(Stdio::piped());
    let out = match command::output(&mut c, command::LIMIT) {
        Ok(Some(out)) => out,
        Ok(None) => bail!(
            "but status --json did not end within {} seconds, so it was stopped.",
            command::LIMIT.as_secs()
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            bail!("Cannot run but: there is no but program on PATH.")
        }
        Err(e) => return Err(anyhow!(e).context("Cannot run but.")),
    };
    if !out.status.success() {
        bail!(
            "but status --json failed ({}): {}",
            out.status,
            said(&out.stderr, &out.stdout)
        );
    }
    serde_json::from_slice(&out.stdout)
        .context("but status --json printed what ai cannot read; is but newer than ai knows?")
}

/// What a program said on `stderr`, else on `stdout`, on one line.
fn said(stderr: &[u8], stdout: &[u8]) -> String {
    let text = match String::from_utf8_lossy(stderr).trim() {
        "" => String::from_utf8_lossy(stdout).into_owned(),
        s => s.to_string(),
    };
    let text = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    match text.is_empty() {
        true => "it said nothing.".to_string(),
        false => text,
    }
}

/// What git tells of `status` in `repo`: the target's name and the linked worktrees' folders.
pub fn facts(repo: &gix::Repository, status: &Status) -> Result<Facts> {
    let facts = Facts {
        target: target(repo)?,
        worktrees: worktrees(repo)?,
    };
    for w in &status.worktrees {
        if !facts.worktrees.contains_key(&w.reference) {
            bail!(
                "but lists worktree {} on {}, but git has no worktree with it checked out.",
                w.name,
                w.reference
            );
        }
    }
    Ok(facts)
}

/// The target's name: the branch `but` targets, as the remote-tracking branch it tracks if it
/// tracks one, as `origin/main`.
fn target(repo: &gix::Repository) -> Result<String> {
    let config = repo.config_snapshot();
    let full = config
        .string(TARGET)
        .with_context(|| format!("git config has no {TARGET}."))?
        .to_str_lossy()
        .into_owned();
    let Some(branch) = full.strip_prefix("refs/heads/") else {
        return Ok(full);
    };
    let remote = config.string(format!("branch.{branch}.remote").as_str());
    let merge = config.string(format!("branch.{branch}.merge").as_str());
    Ok(match (remote, merge) {
        (Some(remote), Some(merge)) if remote.as_slice() != b"." => {
            let merge = merge.to_str_lossy();
            let on = merge.strip_prefix("refs/heads/").unwrap_or(&merge);
            format!("{}/{on}", remote.to_str_lossy())
        }
        _ => branch.to_string(),
    })
}

/// The folder of each linked worktree, by the ref of the branch it has checked out.
fn worktrees(repo: &gix::Repository) -> Result<HashMap<String, PathBuf>> {
    let mut out = HashMap::new();
    for proxy in repo.worktrees()? {
        let dir = proxy.base()?;
        let wt = proxy.into_repo_with_possibly_inaccessible_worktree()?;
        if let Some(head) = wt.head_name()? {
            out.insert(head.as_bstr().to_str_lossy().into_owned(), dir);
        }
    }
    Ok(out)
}
