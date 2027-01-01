//! What Tab offers for a thread's name or a harness: clap_complete's engine calls these when the shell runs
//! `ai` with `COMPLETE=<shell>` set. They only read: no lock, no write, no log, no prompt.
//!
//! Errors are never hidden elsewhere in `ai`. Here any error gives no candidates instead, since a
//! Tab press must print nothing but candidates.

use std::{env, ffi::OsStr, fs};

use anyhow::Result;
use clap_complete::CompletionCandidate;

use crate::{
    harness::Harness,
    project::PROJECTS,
    settings_file::Homes,
    thread::store::{Store, folder_id},
};

/// The threads of the project at or above the current directory, each with its `[threads.<name>]
/// description` as its help. A settings file whose thread tables can't be read loses the help,
/// not the names.
pub fn threads() -> Vec<CompletionCandidate> {
    let here = || -> Result<_> {
        let store = Store::open_in(&Homes::user()?, &env::current_dir()?)?;
        let settings = store.settings().threads().unwrap_or_default();
        Ok(store
            .threads()?
            .into_iter()
            .map(|t| {
                let help = settings.get(t.name()).and_then(|s| s.description.clone());
                CompletionCandidate::new(t.name()).help(help.map(Into::into))
            })
            .collect())
    };
    here().unwrap_or_default()
}

/// Every harness ai knows, by the name `--harness` takes, in the order of [`Harness::ALL`].
pub fn harnesses() -> Vec<CompletionCandidate> {
    Harness::ALL
        .map(|h| CompletionCandidate::new(h.name()))
        .into()
}

/// Claude Code, for a command that works with no other harness.
pub fn claude() -> Vec<CompletionCandidate> {
    vec![CompletionCandidate::new(Harness::Claude.name())]
}

/// What `ai thread move` reads as a project: the folders of `~/ai/projects` that a project's id
/// holds, by name, those that start with `current`.
pub fn projects(current: &OsStr) -> Vec<CompletionCandidate> {
    let (Some(current), Ok(homes)) = (current.to_str(), Homes::user()) else {
        return Vec::new();
    };
    folders(&homes)
        .into_iter()
        .filter(|p| p.starts_with(current))
        .map(CompletionCandidate::new)
        .collect()
}

/// A thread's address, `<project>.<thread>`, for `ai thread move`: each project [`projects`]
/// gives, with the dot, since a thread's name must follow; then, once `current` is a project's
/// name and a dot, that project's threads.
pub fn addresses(current: &OsStr) -> Vec<CompletionCandidate> {
    let (Some(current), Ok(homes)) = (current.to_str(), Homes::user()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for p in folders(&homes) {
        let dotted = format!("{p}.");
        if dotted.starts_with(current) && current != dotted {
            out.push(CompletionCandidate::new(dotted));
        } else if current.starts_with(&dotted)
            && let Ok(threads) = Store::named(&homes, &p, &homes.repo).and_then(|s| s.threads())
        {
            out.extend(
                threads
                    .iter()
                    .map(|t| format!("{p}.{}", t.name()))
                    .filter(|a| a.starts_with(current))
                    .map(CompletionCandidate::new),
            );
        }
    }
    out
}

/// The names of the folders of `~/ai/projects` in `homes` that a project's id holds; none on an
/// error.
pub fn folders(homes: &Homes) -> Vec<String> {
    let Ok(entries) = fs::read_dir(homes.repo.join(PROJECTS)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| matches!(folder_id(homes, n), Ok(Some(_))))
        .collect();
    names.sort();
    names
}
