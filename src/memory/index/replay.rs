//! The sequences of `spec/index_replay.qnt` on a memory, as [`crate::index::replay`] repeats them.

use std::time::Duration;

use ai_server::{
    api::{NewNote, NoteId, Place, Writer},
    client::Client,
    server::Server,
    summaries::Setup,
};
use anyhow::ensure;
use quint_connect::{Result, quint_test};
use tempfile::TempDir;

use crate::{
    index::{
        self, Asked,
        replay::{Example, Replay, Span, Store},
    },
    memory::{Memory, Message},
    server,
    settings_file::Homes,
};

/// A memory, whose notes are each one piece.
struct Served {
    client: Client,
    read: Option<Vec<Message>>,
    _server: Server,
    _dir: TempDir,
}

impl Store for Served {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let homes = Homes::at(dir.path());
        Served {
            _server: server::start_with(&homes, Setup::none()).unwrap(),
            client: Client::new(&homes.machine).unwrap(),
            read: None,
            _dir: dir,
        }
    }

    fn add(&mut self, pieces: &[String]) -> Result<()> {
        ensure!(pieces.len() == 1, "A note of a memory is one piece.");
        let note = NewNote {
            id: NoteId::new(),
            text: pieces[0].clone(),
            writer: Writer::default(),
            place: Place::default(),
            time: None,
            origin: None,
        };
        self.client.add_notes(vec![note], Duration::from_secs(30))?;
        Ok(())
    }

    fn read(&mut self) -> Result<()> {
        self.read = Some(Memory::of(&self.client).messages()?);
        Ok(())
    }

    fn id(s: Span) -> String {
        match s.count {
            1 => s.first.to_string(),
            n => format!("{}+{n}", s.first),
        }
    }

    fn answer(&self, asked: &Asked, example: &Example) -> Result<Option<index::Answer>> {
        let messages = self.read.as_ref().unwrap();
        Ok(Some(super::answer(messages, asked, |notes| {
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
    Replay::<Served>::new()
}
