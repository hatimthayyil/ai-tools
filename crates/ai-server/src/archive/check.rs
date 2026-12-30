//! The checks of the archive: as often as a snapshot of the store is taken, all that the archive has is read
//! and compared with the records.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    thread::{self, JoinHandle},
    time::Duration,
};

use anyhow::{Context, Result};
use jiff::Timestamp;

use super::Archive;
use crate::{
    api::{ArchiveStatus, Span},
    store::{
        Store,
        export::{LOOK, Stop},
    },
};

/// The file in the data folder that has the time of the last check that found nothing wrong.
const NOTE: &str = "archive-checked";

/// Checks the archive whenever that is due, on a thread of its own, until this is dropped.
pub struct Checks {
    stop: Arc<Stop>,
    status: Arc<Mutex<ArchiveStatus>>,
    /// `None` once its end has been waited for.
    thread: Option<JoinHandle<()>>,
}

impl Checks {
    pub fn start(archive: Arc<Archive>, store: Arc<Store>, every: Duration) -> io::Result<Checks> {
        let (stop, status) = (Arc::<Stop>::default(), Arc::default());
        let thread = {
            let (stop, status) = (stop.clone(), Arc::clone(&status));
            thread::Builder::new()
                .name("archive-checks".to_owned())
                .spawn(move || keep_checking(&archive, &store, every, &stop, &status))?
        };
        Ok(Checks {
            stop,
            status,
            thread: Some(thread),
        })
    }

    pub fn status(&self) -> ArchiveStatus {
        let status = self.status.lock();
        status.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// It cuts off a check under way, and waits for the thread's end.
impl Drop for Checks {
    fn drop(&mut self) {
        self.stop.tell();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            eprintln!("The thread that checks the archive had failed.");
        }
    }
}

fn keep_checking(
    archive: &Archive,
    store: &Store,
    every: Duration,
    stop: &Stop,
    status: &Mutex<ArchiveStatus>,
) {
    let tell = |told: ArchiveStatus| {
        if let Some(failure) = &told.failure {
            eprintln!("The check of the archive failed: {failure}");
        }
        *status.lock().unwrap_or_else(PoisonError::into_inner) = told;
    };
    let mut last = match noted(&archive.note) {
        Ok(last) => last,
        Err(e) => {
            // It only says when the next is due, which is now then.
            eprintln!("{e:#}");
            None
        }
    };
    tell(ArchiveStatus {
        last,
        failure: None,
    });
    // A check that found damage is not noted, so a server that starts again finds that at once.
    let mut tried = last;
    loop {
        let now = Timestamp::now();
        // A time to come is of a clock that was wrong.
        let is_due = tried.is_none_or(|tried| {
            Duration::try_from(now.duration_since(tried)).map_or(true, |since| since >= every)
        });
        if is_due {
            tried = Some(now);
            let checked = archive.check(store, stop).and_then(|checked| {
                if matches!(checked, Checked::Whole) {
                    fs::write(&archive.note, format!("{now}\n"))
                        .with_context(|| format!("Cannot write {}", archive.note.display()))?;
                }
                Ok(checked)
            });
            let failure = match checked {
                Ok(Checked::CutOff) => return,
                Ok(Checked::Empty) => None,
                Ok(Checked::Whole) => {
                    last = Some(now);
                    None
                }
                Ok(Checked::Damaged(damage)) => Some(told(&damage)),
                Err(e) => Some(format!("{e:#}")),
            };
            tell(ArchiveStatus { last, failure });
        }
        if stop.wait(LOOK.min(every)) {
            return;
        }
    }
}

/// How a check ended.
enum Checked {
    CutOff,
    /// There is nothing to check.
    Empty,
    Whole,
    /// How each version is damaged that is.
    Damaged(Vec<String>),
}

fn told(damage: &[String]) -> String {
    let versions = match damage.len() {
        1 => "1 version of a file is".to_owned(),
        count => format!("{count} versions of files are"),
    };
    format!(
        "{versions} damaged. {} An earlier backup may have it whole.",
        damage[0]
    )
}

impl Archive {
    /// Compares every block with its record, and notes which versions are damaged.
    fn check(&self, store: &Store, stop: &Stop) -> Result<Checked> {
        let sessions = store.archived_sessions()?;
        if sessions.is_empty() {
            return Ok(Checked::Empty);
        }
        let mut damages = Vec::new();
        for archived in sessions.iter().flat_map(|session| &session.files) {
            for version in &archived.versions {
                let span = Span {
                    file: archived.file.clone(),
                    version: version.number,
                    from: 0,
                    length: version.length,
                };
                let mut damage = None;
                for block in store.blocks(&span)?.context("The store lost blocks")? {
                    if stop.is_told() {
                        return Ok(Checked::CutOff);
                    }
                    damage = self.text(&block)?.err();
                    if damage.is_some() {
                        break;
                    }
                }
                self.note_damage(&archived.file, version.number, damage.clone());
                damages.extend(damage);
            }
        }
        Ok(match damages.is_empty() {
            true => Checked::Whole,
            false => Checked::Damaged(damages),
        })
    }
}

pub fn note(data_folder: &Path) -> PathBuf {
    data_folder.join(NOTE)
}

fn noted(note: &Path) -> Result<Option<Timestamp>> {
    let cannot = || format!("Cannot read {}", note.display());
    match fs::read_to_string(note) {
        Ok(time) => Ok(Some(time.trim().parse().with_context(cannot)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(cannot),
    }
}
