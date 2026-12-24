//! Moving every project's threads from the thread store of format 6 to the layout of format 7.
//! Format 6 kept a project's threads and the store's `format` in [`OLD_DIR`] of the project's
//! folder of `~/ai`, and this machine's files for them in [`OLD_DIR`]`/<project id>` of `~/.ai`;
//! a thread kept its subagents in `agents.jsonl` and their items in `agents/`. Format 7 keeps the
//! threads in `threads/` of the folder and the format in the folder's `format`, this machine's
//! files in `projects/<project id>` of `~/.ai`, and a thread's subagents in [`SUBAGENTS`] and
//! [`SUBAGENT_ITEMS`]. Every file keeps its bytes.
//!
//! The writers' and compactors' locks of format 6 on this machine are taken first, so a running
//! summariser finishes and none writes meanwhile. Every folder is checked before anything moves:
//! a name its `threads/` already holds, as after a thread's folder was restored from `~/ai`'s
//! history into [`OLD_DIR`], is refused, and nothing changes. The folders are then converted,
//! and `~/ai` committed once; then this machine's files move. Each part is done only while not
//! yet done, so a run cut short is finished by the next. A second machine gets the converted
//! `~/ai` through git, and moves only its own files.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use ai_tools::{
    file::{self, AtPath, pretty},
    project::PROJECTS,
    repo,
    settings_file::Homes,
    text::plural,
    thread::{FORMAT, OLD_DIR, SUBAGENT_ITEMS, SUBAGENTS, THREADS},
};
use anyhow::{Context, Result, bail};

use super::{
    Options,
    old::{entries, entries_if},
};

/// The format this converts.
const FROM: u32 = 6;

/// A format-6 store's format file, in [`OLD_DIR`].
const FORMAT_FILE: &str = "format";

/// A format-6 thread's subagents, and its directory of their items, each with the name format 7
/// gives it.
const RENAMES: [(&str, &str); 2] = [("agents.jsonl", SUBAGENTS), ("agents", SUBAGENT_ITEMS)];

/// The locks of a format-6 thread among this machine's files for it, in the order its ai took
/// them: its compactor's, then its writers'.
const LOCKS: [&str; 2] = ["compact.lock", "write.lock"];

/// What the conversion found to do, or did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub dry_run: bool,
    /// Each project's folder of `~/ai` that held threads as format 6 kept them.
    pub folders: Vec<Folder>,
    /// The ids of the projects whose files on this machine move.
    pub machine: Vec<String>,
    /// Where this machine's files move from and to: [`OLD_DIR`] and [`PROJECTS`] of `~/.ai`.
    pub from: PathBuf,
    pub to: PathBuf,
}

/// One project's folder of `~/ai` to convert.
#[derive(Debug, PartialEq, Eq)]
pub struct Folder {
    /// The folder.
    pub dir: PathBuf,
    /// The threads in its [`OLD_DIR`], by name.
    pub threads: Vec<String>,
}

impl Folder {
    fn old(&self) -> PathBuf {
        self.dir.join(OLD_DIR)
    }
}

/// Converts the threads in `homes` from format 6, or with `dry_run` tells what it would convert.
pub fn convert(homes: &Homes, opts: Options) -> Result<Report> {
    let from = homes.machine.join(OLD_DIR);
    let to = homes.machine.join(PROJECTS);
    let _locks = lock(&from)?;
    let folders = plan_folders(homes)?;
    let machine = plan_machine(&from, &to)?;
    let report = Report {
        dry_run: opts.dry_run,
        folders,
        machine,
        from,
        to,
    };
    if opts.dry_run {
        return Ok(report);
    }
    if !report.folders.is_empty() {
        repo::ensure(&homes.repo)?;
        let _commits = repo::lock(&homes.repo)?;
        for f in &report.folders {
            move_folder(&repo::git_dir(&homes.repo), f)?;
        }
    }
    commit(homes, &report.folders)?;
    move_machine(&report)?;
    Ok(report)
}

/// The writers' and compactors' locks of every format-6 thread in this machine's files `from`,
/// each taken once whoever holds it lets go; it makes no file.
fn lock(from: &Path) -> Result<Vec<file::Lock>> {
    let mut threads = Vec::new();
    for (_, project, kind) in entries_if(from)? {
        if kind.is_dir() {
            for (_, thread, kind) in entries_if(&project.join(THREADS))? {
                if kind.is_dir() {
                    threads.push(thread);
                }
            }
        }
    }
    let mut locks = Vec::new();
    for name in LOCKS {
        for t in &threads {
            let p = t.join(name);
            if file::held(&p)? {
                eprintln!(
                    "threads: waiting for the ai that holds {} to finish, to convert the threads.",
                    pretty(&p)
                );
            }
            locks.extend(file::lock_existing(&p)?);
        }
    }
    Ok(locks)
}

/// Every project's folder of `homes.repo` that holds [`OLD_DIR`], checked: an error, and nothing
/// to convert, unless each holds a store of format 6 whose threads can all move.
fn plan_folders(homes: &Homes) -> Result<Vec<Folder>> {
    let mut out = Vec::new();
    for (_, dir, kind) in entries_if(&homes.repo.join(PROJECTS))? {
        if kind.is_dir() && dir.join(OLD_DIR).exists() {
            out.push(plan_folder(&dir)?);
        }
    }
    Ok(out)
}

/// The folder `dir`, checked: its [`OLD_DIR`] holds a store of format 6, and only that; its own
/// format, if it names one, is [`FORMAT`]; each thread's name is free in its `threads/`; and no
/// thread holds both a file's name of format 6 and of format 7.
fn plan_folder(dir: &Path) -> Result<Folder> {
    let old = dir.join(OLD_DIR);
    match file::format(&old, "thread")? {
        None | Some(FROM) => {}
        Some(v) => bail!(
            "Cannot convert {}: its threads are format {v}; this converts format {FROM}. Nothing \
             was converted.",
            pretty(&old)
        ),
    }
    match file::format(dir, "thread")? {
        None | Some(FORMAT) => {}
        Some(v) => bail!(
            "Cannot convert {}: {} names format {v}, and this converts to format {FORMAT}. \
             Nothing was converted.",
            pretty(&old),
            pretty(&dir.join(FORMAT_FILE))
        ),
    }
    let not_part = |p: &Path| {
        anyhow::anyhow!(
            "Cannot convert {}: {} is not part of a thread store of format {FROM}. Nothing was \
             converted.",
            pretty(&old),
            pretty(p)
        )
    };
    for (name, p, kind) in entries(&old)? {
        let known = (name == FORMAT_FILE && kind.is_file()) || (name == THREADS && kind.is_dir());
        if !known {
            return Err(not_part(&p));
        }
    }
    let mut threads = Vec::new();
    for (name, src, kind) in entries_if(&old.join(THREADS))? {
        if !kind.is_dir() {
            return Err(not_part(&src));
        }
        let dst = dir.join(THREADS).join(&name);
        if fs::symlink_metadata(&dst).is_ok() {
            bail!(
                "Cannot convert {}: {} is a thread of the same name. Move one of them to a name \
                 no thread has, then run ai convert again. Nothing was converted.",
                pretty(&src),
                pretty(&dst)
            );
        }
        for (was, now) in RENAMES {
            if fs::symlink_metadata(src.join(was)).is_ok()
                && fs::symlink_metadata(src.join(now)).is_ok()
            {
                bail!(
                    "Cannot convert {}: it holds both {was} and {now}. Nothing was converted.",
                    pretty(&src)
                );
            }
        }
        threads.push(name);
    }
    Ok(Folder {
        dir: dir.to_path_buf(),
        threads,
    })
}

/// The projects, by id, whose files on this machine are in `from` and move to `to`, checked: an
/// error, and nothing to move, unless each is a directory whose place in `to` is free.
fn plan_machine(from: &Path, to: &Path) -> Result<Vec<String>> {
    let mut ids = Vec::new();
    for (id, src, kind) in entries_if(from)? {
        if !kind.is_dir() {
            bail!(
                "Cannot move {}: {} is not a project's files. Nothing was moved.",
                pretty(from),
                pretty(&src)
            );
        }
        let dst = to.join(&id);
        if fs::symlink_metadata(&dst).is_ok() {
            bail!(
                "Cannot move {} to {}, which exists. Move what you keep of the one into the \
                 other, remove {}, then run ai convert again. Nothing was moved.",
                pretty(&src),
                pretty(&dst),
                pretty(&src)
            );
        }
        ids.push(id);
    }
    Ok(ids)
}

/// Converts the folder `f`: its format first, then each thread, its subagents' files renamed
/// before it moves; [`OLD_DIR`] last, once empty. `tmp`, outside the folder on its file
/// system, is where its format file is written before it is renamed in.
fn move_folder(tmp: &Path, f: &Folder) -> Result<()> {
    file::ensure_format(tmp, &f.dir, FORMAT)?;
    let (old, threads) = (f.old(), f.dir.join(THREADS));
    fs::create_dir_all(&threads).at(&threads)?;
    for name in &f.threads {
        let src = old.join(THREADS).join(name);
        for (was, now) in RENAMES {
            let p = src.join(was);
            if fs::symlink_metadata(&p).is_ok() {
                file::rename_new(&p, &src.join(now)).at(&p)?;
            }
        }
        file::rename_new(&src, &threads.join(name)).at(&src)?;
    }
    let (emptied, format) = (old.join(THREADS), old.join(FORMAT_FILE));
    gone(fs::remove_dir(&emptied), &emptied)?;
    gone(fs::remove_file(&format), &format)?;
    fs::remove_dir(&old).at(&old)
}

/// `r`, the removal of `p`, with `p` already gone taken as done.
fn gone(r: io::Result<()>, p: &Path) -> Result<()> {
    match r {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r.at(p),
    }
}

/// Commits, as one commit of `homes.repo`, each folder converted in `folders`, and each whose
/// [`OLD_DIR`] HEAD holds though the folder no longer does, which a run cut short before its
/// commit leaves; nothing if none.
fn commit(homes: &Homes, folders: &[Folder]) -> Result<()> {
    if !repo::exists(&homes.repo) {
        return Ok(());
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    for (_, dir, kind) in entries_if(&homes.repo.join(PROJECTS))? {
        let rel = dir
            .strip_prefix(&homes.repo)
            .expect("a project's folder is in the user's repository")
            .to_path_buf();
        let converted = folders.iter().any(|f| f.dir == dir);
        let left = kind.is_dir()
            && !dir.join(OLD_DIR).exists()
            && repo::head_holding(&homes.repo, &rel.join(OLD_DIR))?.is_some();
        if converted || left {
            paths.push(rel);
        }
    }
    if paths.is_empty() {
        return Ok(());
    }
    let rels: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
    repo::commit_paths(
        &homes.repo,
        &rels,
        "ai",
        "ai convert: each project's threads from agents/ to threads/",
    )
    .with_context(|| {
        format!(
            "Converted the threads in {}, but cannot commit them",
            pretty(&homes.repo.join(PROJECTS))
        )
    })
}

/// Moves this machine's files of each project in `r` from [`Report::from`] to [`Report::to`],
/// then removes the emptied [`Report::from`].
fn move_machine(r: &Report) -> Result<()> {
    if !r.from.exists() {
        return Ok(());
    }
    if !r.machine.is_empty() {
        fs::create_dir_all(&r.to).at(&r.to)?;
    }
    for id in &r.machine {
        let src = r.from.join(id);
        file::rename_new(&src, &r.to.join(id)).at(&src)?;
    }
    fs::remove_dir(&r.from).at(&r.from)
}

/// One line per part converted, as `ai convert` prints it; none when there was nothing to do.
pub fn describe(r: &Report) -> Vec<String> {
    let (convert, moved) = match r.dry_run {
        true => ("would convert", "would move"),
        false => ("converted", "moved"),
    };
    let mut out: Vec<String> = r
        .folders
        .iter()
        .map(|f| {
            format!(
                "threads: {convert} {} from {} to {}.",
                plural(f.threads.len() as u64, "thread"),
                pretty(&f.old()),
                pretty(&f.dir.join(THREADS))
            )
        })
        .collect();
    if !r.machine.is_empty() {
        out.push(format!(
            "threads: {moved} this machine's files for the threads of {} from {} to {}.",
            plural(r.machine.len() as u64, "project"),
            pretty(&r.from),
            pretty(&r.to)
        ));
    }
    out
}
