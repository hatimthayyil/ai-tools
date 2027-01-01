//! Where a conversation of a thread goes on: with the harness of the thread's latest session, in the
//! directory where that one worked.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use app_core::ThreadId;

use crate::{
    error,
    file::pretty,
    harness::Harness,
    project::{PROJECTS, read_id},
    settings_file::Homes,
    thread::{Snapshot, Store},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// That of the latest session.
    pub harness: Harness,
    pub directory: PathBuf,
}

impl Place {
    /// What the user is told where nothing says it.
    pub fn unknown() -> String {
        "Nothing says in which folder the latest session of this thread worked.".into()
    }

    /// That of `thread`, a thread of the folders under `~/ai/projects`. The error says to the user what is not
    /// known.
    pub fn read(homes: &Homes, thread: &ThreadId) -> Result<Place, String> {
        let root = homes.repo.join(PROJECTS).join(&thread.project);
        let snapshot = || -> Result<Option<Snapshot>> {
            let id = read_id(&root)?.with_context(|| {
                format!(
                    "{} holds no id to say which project's it is.",
                    pretty(&root)
                )
            })?;
            let store = Store::in_folder(homes, root.clone(), id, &homes.repo)?;
            let all = store.threads()?;
            let its = all.into_iter().find(|t| t.name() == thread.name);
            its.map(|t| t.snapshot()).transpose()
        };
        match snapshot() {
            Ok(Some(snapshot)) => Place::of(&snapshot),
            Ok(None) => Err(Place::unknown()),
            Err(e) => Err(error::line(&e)),
        }
    }

    /// The thread says where its latest session has its transcript, and that says where the session worked.
    fn of(snapshot: &Snapshot) -> Result<Place, String> {
        let bindings = snapshot.bindings().map_err(|e| error::line(&e))?;
        // The one furthest along the thread, as `ai thread resume` chooses.
        let latest = bindings
            .iter()
            .max_by_key(|b| (b.tip.or(b.graft), b.attached))
            .ok_or("No session of this thread says in which folder to work.")?;
        let harness: Harness = latest.harness.parse().map_err(|e| error::line(&e))?;
        let directory = ran_in(harness, latest.transcript.as_deref())?;
        Ok(Place { harness, directory })
    }
}

/// Where the session of `transcript` worked, or why that is not known.
fn ran_in(harness: Harness, transcript: Option<&Path>) -> Result<PathBuf, String> {
    let Some(transcript) = transcript else {
        return Err(
            "This thread does not say where the transcript of its latest session is, which \
                    would tell in which folder to work."
                .into(),
        );
    };
    let is_gone = |e: io::Error| e.kind() == io::ErrorKind::NotFound;
    if fs::metadata(transcript).is_err_and(is_gone) {
        return Err(format!(
            "The transcript of this thread's latest session, which told in which folder to work, is \
             gone: {}",
            pretty(transcript)
        ));
    }
    let unreadable = |e: String| format!("It is not known in which folder to work. {e}");
    match harness.adapter().ran_in(transcript) {
        Ok(Some(directory)) => Ok(directory),
        Err(e) => Err(unreadable(error::line(&e))),
        // Claude Code's says so too of a transcript that it cannot read.
        Ok(None) => Err(match read_through(transcript) {
            Err(e) => unreadable(format!("Cannot read {}: {e}", pretty(transcript))),
            Ok(_) => format!(
                "The transcript of this thread's latest session does not say in which folder it worked: {}",
                pretty(transcript)
            ),
        }),
    }
}

/// Reads the file at `path` to its end, for the error that it may give.
fn read_through(path: &Path) -> io::Result<u64> {
    io::copy(&mut fs::File::open(path)?, &mut io::sink())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn it_says_why_the_folder_is_not_known() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("s.jsonl");
        for harness in [Harness::Claude, Harness::Codex] {
            let why = |transcript| ran_in(harness, transcript).unwrap_err();
            assert!(why(None).contains("does not say where the transcript"));
            assert!(why(Some(&file)).contains("is gone"));
            fs::write(&file, "{\"type\": \"none\"}\n").unwrap();
            assert!(why(Some(&file)).contains("does not say in which folder"));
            fs::remove_file(&file).unwrap();
            // It is there, and no one can read it as a file.
            assert!(why(Some(dir.path())).contains("Cannot read"), "{harness}");
        }
    }
}
