//! What `ai git status` reads: `but status --json`, run as a program, and from git config and its
//! worktrees, with their indexes, read with gix, the [`Facts`] the JSON leaves out. It reads no
//! commit. It writes nothing.

use std::{
    collections::HashMap,
    io,
    path::Path,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, anyhow, bail};
use gix::bstr::ByteSlice;

use super::status::{Facts, Linked, Resolution, Status};
use crate::{command, file::pretty};

/// The config key in which `but` keeps its target's ref: present once a repository has a
/// GitButler workspace.
const TARGET: &str = "gitbutler.project.targetref";

/// What `but status --json` printed.
enum Printed {
    Status(Status),
    Resolution(Resolution),
}

/// The status of the GitButler workspace of the repository at `dir` as [`super::status::render`]
/// writes it, or, while a conflicted commit is being resolved, as
/// [`super::status::render_resolution`] does.
pub fn status(dir: &Path) -> Result<String> {
    let repo = workspace(dir)?;
    match but(dir)? {
        Printed::Status(status) => {
            let facts = facts(&repo, &status)?;
            Ok(super::status::render(&status, &facts))
        }
        Printed::Resolution(resolution) => Ok(super::status::render_resolution(&resolution)),
    }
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
/// and names the part it cannot read when it prints what neither [`Status`] nor [`Resolution`]
/// holds.
fn but(dir: &Path) -> Result<Printed> {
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
    printed(&out.stdout)
        .context("but status --json printed what ai cannot read; is but newer than ai knows?")
}

/// Reads `json` as a [`Resolution`] if it has that one's `conflicted_files`, else as a
/// [`Status`], whose own is `conflictedFiles`.
fn printed(json: &[u8]) -> serde_json::Result<Printed> {
    let json: serde_json::Value = serde_json::from_slice(json)?;
    match json.get("conflicted_files") {
        Some(_) => serde_json::from_value(json).map(Printed::Resolution),
        None => serde_json::from_value(json).map(Printed::Status),
    }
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

/// What git tells of `status` in `repo`: the target's name, the main worktree's folder and whether
/// its HEAD is detached, and the linked worktrees' folders and conflicted files. Fails if the JSON
/// leaves out how the target stands for another reason than the one [`Status::upstream_state`]
/// gives.
pub fn facts(repo: &gix::Repository, status: &Status) -> Result<Facts> {
    let main = repo.main_repo()?;
    let head = main.head()?;
    if status.upstream_state.is_none() && !head.is_unborn() {
        bail!("but status --json does not say how far behind the target the workspace is.");
    }
    Ok(Facts {
        target: target(repo)?,
        main: main.workdir().unwrap_or(main.git_dir()).to_path_buf(),
        detached: head.is_detached(),
        worktrees: worktrees(repo, status)?,
    })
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

/// The folder and the conflicted files of each linked worktree `status` lists, by its name. The
/// others are not read, so one whose files under `.git/worktrees` are damaged, which `but` leaves
/// out, does no harm.
fn worktrees(repo: &gix::Repository, status: &Status) -> Result<HashMap<String, Linked>> {
    let known = repo.worktrees()?;
    let mut out = HashMap::new();
    for w in &status.worktrees {
        let proxy = known
            .iter()
            .find(|p| p.id().to_str_lossy() == w.name.as_str())
            .with_context(|| {
                format!(
                    "but lists worktree {}, but git has no worktree of that name.",
                    w.name
                )
            })?;
        let folder = proxy
            .base()
            .with_context(|| format!("Cannot read where worktree {} is.", w.name))?;
        let conflicted = conflicted(proxy)
            .with_context(|| format!("Cannot read the index of worktree {}.", w.name))?;
        out.insert(w.name.clone(), Linked { folder, conflicted });
    }
    Ok(out)
}

/// The files with unresolved conflicts in the index of `worktree`, in the index's order.
fn conflicted(worktree: &gix::worktree::Proxy<'_>) -> Result<Vec<String>> {
    let repo = worktree
        .clone()
        .into_repo_with_possibly_inaccessible_worktree()?;
    let index = repo.index_or_empty()?;
    let mut paths: Vec<String> = index
        .entries()
        .iter()
        .filter(|e| e.stage_raw() != 0)
        .map(|e| e.path(&index).to_str_lossy().into_owned())
        .collect();
    // A conflicted file has an entry for each side.
    paths.dedup();
    Ok(paths)
}
