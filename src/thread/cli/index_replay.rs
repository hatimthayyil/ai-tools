//! The sequences of `spec/index_replay.qnt` on a thread, as [`crate::index::replay`] repeats them.

use std::fs;

use quint_connect::{Result, quint_test};
use serde_json::json;
use tempfile::TempDir;

use super::{index_says, indexed};
use crate::{
    index::{
        self, Asked, LENGTH,
        replay::{Example, Replay, Span, Store},
    },
    thread::{
        self,
        store::Snapshot,
        table::Counts,
        testing::{attach, init, sync},
    },
};

/// A thread with one session, whose transcript has a line for each note.
struct Thread {
    dir: TempDir,
    store: thread::Store,
    lines: Vec<String>,
    read: Option<Snapshot>,
}

impl Store for Thread {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let store = init(dir.path(), &["dev"]);
        attach("dev", "claude", "one", None).apply(&store).unwrap();
        Thread {
            dir,
            store,
            lines: Vec::new(),
            read: None,
        }
    }

    /// The first note is a message, which starts the only turn, and each other a reply in it. A
    /// note that is not counted is a tool call.
    fn add(&mut self, pieces: &[String]) -> Result<()> {
        let n = self.lines.len();
        // Marks that are no words fill a line up to the length of a piece.
        let long = |p: &String| format!("{p}{}", " -".repeat(LENGTH - p.split(' ').count()));
        let text = match pieces {
            [one] => one.clone(),
            _ => pieces.iter().map(long).collect::<Vec<_>>().join("\n"),
        };
        let (role, content) = match (n, pieces) {
            (0, _) => ("user", json!(text)),
            (_, []) => (
                "assistant",
                json!([{"type": "tool_use", "id": "t", "name": "Bash", "input": {"command": "cost"}}]),
            ),
            _ => ("assistant", json!([{"type": "text", "text": text}])),
        };
        let line = json!({
            "type": role,
            "uuid": n.to_string(),
            "parentUuid": n.checked_sub(1).map(|p| p.to_string()),
            "timestamp": format!("2026-01-01T00:00:{n:02}Z"),
            "origin": {"kind": "human"},
            "message": {"role": role, "model": "claude", "content": content},
        });
        self.lines.push(format!("{line}\n"));
        let path = self.dir.path().join("one.jsonl");
        fs::write(&path, self.lines.concat())?;
        sync("claude", "one", Some(&path)).apply(&self.store)?;
        Ok(())
    }

    fn read(&mut self) -> Result<()> {
        self.read = Some(self.store.thread("dev")?.snapshot()?);
        Ok(())
    }

    fn id(s: Span) -> String {
        match s.count {
            1 => format!("0.{}", s.first),
            n => format!("0.{}+{n}", s.first),
        }
    }

    fn answer(&self, asked: &Asked, example: &Example) -> Result<Option<index::Answer>> {
        let branch = indexed(self.read.as_ref().unwrap(), None, Counts::default())?;
        Ok(index_says(&branch, asked, |notes| example.index(notes)))
    }
}

/// Every sequence but those that only a memory can have.
#[quint_test(
    spec = "spec/index_replay.qnt",
    test = "(?!.*OnAMemory).*Test",
    max_samples = 1
)]
fn a_thread_answers_as_specified() -> impl quint_connect::Driver {
    Replay::<Thread>::new()
}
