//! Which process holds a session: the one that `ai app` converses with it by. Two processes on one
//! session write to one transcript, and messages of one can then be missing. A harness's own list of
//! what runs is asked too, but two starts at nearly the same time are both not in it yet.

use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, Write},
    path::PathBuf,
};

use anyhow::Result;

use crate::{
    file::{AtPath, pretty},
    pid::Process,
    tell::tell,
    thread::{
        record::check_id,
        store::{Store, local},
    },
};

impl Store {
    /// The process that holds `session`, if it still runs.
    pub(crate) fn holder(&self, harness: &str, session: &str) -> Result<Option<Process>> {
        let path = self.holder_file(harness, session)?;
        match path.exists() {
            true => self.hold_file(path, None),
            false => Ok(None),
        }
    }

    /// Has `process` hold `session` until it ends. The process that holds it already, when that is
    /// another and still runs: then nothing changes.
    pub(crate) fn hold(
        &self,
        harness: &str,
        session: &str,
        process: Process,
    ) -> Result<Option<Process>> {
        self.hold_file(self.holder_file(harness, session)?, Some(process))
    }

    /// Beside the session's lock, on this machine alone.
    fn holder_file(&self, harness: &str, session: &str) -> Result<PathBuf> {
        check_id(harness, "harness")?;
        check_id(session, "session")?;
        let dir = local(self.homes(), self.id())
            .join("sessions")
            .join(harness);
        Ok(dir.join(format!("{session}.process")))
    }

    /// Who holds what the file at `path` is of, other than `process`, which is written there when no
    /// one does. The file's lock is held meanwhile, so of two that come at once one finds the other. A
    /// file that names no process counts as one of a process that has ended, and is emptied, so that
    /// it is told once and never keeps a session from going on.
    fn hold_file(&self, path: PathBuf, process: Option<Process>) -> Result<Option<Process>> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).at(dir)?;
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .at(&path)?;
        file.lock().at(&path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).at(&path)?;
        let holder: Option<Process> = serde_json::from_slice(&bytes).ok();
        if holder.is_none() && !bytes.is_empty() {
            tell(format!(
                "{} is damaged: it does not say which process holds its session. It is taken to be \
                 none.",
                pretty(&path)
            ));
            file.set_len(0).at(&path)?;
        }
        let holder = holder.filter(|h| h.is_there() && Some(*h) != process);
        if let (None, Some(process)) = (holder, process) {
            let line = serde_json::to_vec(&process)?;
            file.set_len(0).at(&path)?;
            file.rewind().at(&path)?;
            file.write_all(&line).at(&path)?;
        }
        Ok(holder)
    }
}
