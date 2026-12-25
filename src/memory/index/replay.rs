//! The sequences of `spec/index_replay.qnt` on a memory, as [`crate::index::replay`] repeats them.

use anyhow::ensure;
use quint_connect::{Result, quint_test};
use tempfile::TempDir;

use crate::{
    file,
    index::{
        self, Asked,
        replay::{Example, Replay, Span, Store},
    },
    memory::{Append, Init, Kind, Message, Site, Snapshot},
    repo,
    settings_file::Homes,
};

/// A memory, whose notes are each one piece.
struct Memory {
    _dir: TempDir,
    /// Held, so that a note starts no program to commit it: that program would be the tests.
    _committer: file::Lock,
    /// Leaked, since what was read refers to it.
    store: &'static crate::memory::Store,
    read: Option<Snapshot<'static>>,
}

impl Store for Memory {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let homes = Homes::at(dir.path());
        repo::ensure(&homes.repo).unwrap();
        let committer = repo::git_dir(&homes.repo).join("ai-committer.lock");
        let committer = file::lock(&committer).unwrap();
        let (store, _) = Init.apply(&Site(homes)).unwrap();
        Memory {
            _dir: dir,
            _committer: committer,
            store: Box::leak(Box::new(store)),
            read: None,
        }
    }

    fn add(&mut self, pieces: &[String]) -> Result<()> {
        ensure!(pieces.len() == 1, "A note of a memory is one piece.");
        let note = Append {
            msg: "note".into(),
            items: vec![Message::new(Kind::Note, &pieces[0])],
        };
        note.apply(self.store)?;
        Ok(())
    }

    fn read(&mut self) -> Result<()> {
        self.read = Some(self.store.snapshot()?);
        Ok(())
    }

    fn id(s: Span) -> String {
        match s.count {
            1 => s.first.to_string(),
            n => format!("{}+{n}", s.first),
        }
    }

    fn answer(&self, asked: &Asked, example: &Example) -> Result<Option<index::Answer>> {
        let messages = super::messages(self.read.as_ref().unwrap())?;
        Ok(Some(super::answer(&messages, asked, |notes| {
            example.index(notes)
        })))
    }
}

/// Every sequence but those that only a thread can have.
#[quint_test(
    spec = "spec/index_replay.qnt",
    test = "(?!.*OnAThread).*Test",
    max_samples = 1
)]
fn the_memory_answers_as_specified() -> impl quint_connect::Driver {
    Replay::<Memory>::new()
}
