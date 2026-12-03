//! Every write to a project's thread store: each kind of write is a value, applied to the
//! [`Store`] it writes.

use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

use anyhow::{Result, bail};

use crate::{
    error,
    file::pretty,
    repo::{self, Gc},
    settings::Settings,
    settings_file::Homes,
    store::Table,
    thread::{
        record::{Key, Line, LineOp},
        store::{LINES, Store},
    },
};

/// Writes the lines of thread `thread` that are not built yet, under its writer's lock. A key
/// beyond the thread's items is an error, and then nothing is written.
#[derive(Clone, Debug)]
pub struct PutLines {
    pub thread: String,
    pub lines: Vec<(Key, Line)>,
}

impl PutLines {
    /// Returns the line stored under each key, in the order given: the one written, or the one
    /// built before.
    pub fn apply(self, s: &Store) -> Result<Vec<Line>> {
        let t = s.thread(&self.thread)?;
        let _w = t.writer()?;
        let snap = t.snapshot()?;
        let n = snap.len()?;
        let mut built = snap.all_lines()?;
        let mut ops = Vec::new();
        let mut stored = Vec::with_capacity(self.lines.len());
        for (key, line) in self.lines {
            if let Some(l) = built.get(&key) {
                stored.push(l.clone());
                continue;
            }
            if key.last >= n {
                bail!("Line {key} is beyond the thread: it holds {n} items.");
            }
            built.insert(key, line.clone());
            stored.push(line.clone());
            ops.push(LineOp::Put { key, line });
        }
        t.append(LINES, &ops)?;
        Ok(stored)
    }
}

/// Drops every line of thread `thread`.
#[derive(Clone, Debug)]
pub struct DropLines {
    pub thread: String,
}

impl DropLines {
    /// Returns how many lines it dropped.
    pub fn apply(self, s: &Store) -> Result<usize> {
        let t = s.thread(&self.thread)?;
        let _w = t.writer()?;
        let n = t.snapshot()?.all_lines()?.len();
        if n > 0 {
            t.append(LINES, &[LineOp::Clear])?;
        }
        Ok(n)
    }
}

/// Drops the lines among `keys` of thread `thread` that are built.
#[derive(Clone, Debug)]
pub struct DropKeys {
    pub thread: String,
    pub keys: Vec<Key>,
}

impl DropKeys {
    /// Returns how many lines it dropped.
    pub fn apply(self, s: &Store) -> Result<usize> {
        let t = s.thread(&self.thread)?;
        let _w = t.writer()?;
        let lines = t.snapshot()?.all_lines()?;
        let keys: Vec<Key> = self
            .keys
            .into_iter()
            .filter(|k| lines.contains_key(k))
            .collect();
        if !keys.is_empty() {
            t.append(LINES, &[LineOp::Drop { keys: keys.clone() }])?;
        }
        Ok(keys.len())
    }
}

/// When a [`Commit`] is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// Before [`Commit::apply`] returns, with whatever else the queue holds ([`commit_asked`],
    /// with what `ai.toml` sets where the store was found), waiting for a commit under way: what
    /// a person runs, which tells them of a failure at once.
    Now,
    /// By a committer of its own, started unless one is running ([`repo::commit_later`]),
    /// without waiting for it: what Claude Code's hooks run. Claude Code ends a hook that
    /// outlasts its bound, SIGKILL included, so a commit made in a hook's process can be cut
    /// short with git's lock left behind; the committer is outside the hook's processes once the
    /// hook exits.
    Later,
}

/// Commits the project's folder of `~/ai` as `msg`, `when` it says, leaving the rest of the
/// repository as it is; nothing of the folder if nothing in it changed or it does not exist.
#[derive(Clone, Debug)]
pub struct Commit {
    pub msg: String,
    pub when: When,
}

impl Commit {
    /// Asks for the commit, and with [`When::Now`] makes it.
    pub fn apply(self, s: &Store) -> Result<()> {
        let rel = folder(s)?;
        match self.when {
            When::Now => {
                if let Some(rel) = rel {
                    repo::ask(&s.homes().repo, &rel, &self.msg)?;
                }
                commit_asked(s.homes(), &s.settings())?;
                Ok(())
            }
            When::Later => match rel {
                Some(rel) => repo::commit_later(s.homes(), s.cwd(), &rel, &self.msg),
                None => Ok(()),
            },
        }
    }
}

/// The project's folder, relative to `~/ai`; `None` while it does not exist.
fn folder(s: &Store) -> Result<Option<PathBuf>> {
    let homes = s.homes();
    let folder = s.project().folder(homes)?;
    if !folder.exists() {
        return Ok(None);
    }
    let rel = folder
        .strip_prefix(&homes.repo)
        .expect("a project's folder is in the user's repository");
    Ok(Some(rel.to_path_buf()))
}

/// Makes every commit `~/ai`'s queue holds ([`repo::commit_queued`]), waiting for a commit under
/// way, then starts `git gc` if `settings` say it is due ([`pack`]); how many asks it committed.
pub(super) fn commit_asked(homes: &Homes, settings: &Settings) -> Result<usize> {
    let n = repo::commit_queued(&homes.repo, "ai")?;
    pack(homes, settings);
    Ok(n)
}

/// After a commit to `~/ai`, starts `git gc` on it once the loose objects written since the last
/// one pass `[store] gc-threshold` as `settings` read it ([`repo::gc`]). The commit stands
/// whatever happens here, so a problem is only told: a bad `[store]` table each time, a missing
/// `git` once per process.
fn pack(homes: &Homes, settings: &Settings) {
    static NO_GIT: AtomicBool = AtomicBool::new(false);
    let limit = match Table::read(settings) {
        Ok(t) => t.gc_threshold(),
        Err(e) => {
            eprintln!("Cannot pack {}: {}", pretty(&homes.repo), error::line(&e));
            return;
        }
    };
    match repo::gc(&homes.repo, limit) {
        Ok(Gc::Within | Gc::Started) => {}
        Ok(Gc::NoGit) => {
            if !NO_GIT.swap(true, Ordering::Relaxed) {
                eprintln!(
                    "Cannot pack {}: no git program on PATH. Install git: ai runs git gc on it \
                     once more than [store] gc-threshold of loose objects have been written \
                     since its last one.",
                    pretty(&homes.repo)
                );
            }
        }
        Err(e) => eprintln!("Cannot pack {}: {}", pretty(&homes.repo), error::line(&e)),
    }
}
