//! What the entries of a session's file become in the store.

use anyhow::{Context, Result, bail};
use rusqlite::Statement;
use serde::{Serialize, de::IgnoredAny};

use super::{
    Change, RECORD, Store,
    block::Block,
    record::{Record, Wrote},
};
use crate::{
    api::{
        Aside, HarnessOperation, Ingested, Item, ItemId, NewItem, NewSession, NewTurn, OnThread,
        OperationId, Passage, Said, SessionFile, SessionId, ThreadOperation, TurnEnd, TurnId,
        WhyAside,
    },
    ingest::{Entry, EntryId, Of},
};

/// A line of a session's file, where the archive has it, and what it says.
pub struct Line {
    pub at: Passage,
    pub entry: Entry,
}

/// The id of the session that `harness` names `key`.
pub fn session_of(harness: &str, key: &str) -> SessionId {
    SessionId::of(&name(&(harness, key)))
}

/// A name that no other parts make. Ids are made of it, so how it is written must never change.
fn name(parts: &impl Serialize) -> String {
    serde_json::to_string(parts).expect("names and numbers are JSON")
}

impl Store {
    /// Records `blocks`, which are of the file of the session `key` and hold `lines`, and what the lines
    /// say, in one change. It begins the session if it is not there, and the threads that have it open take
    /// in what it gained.
    pub fn record_lines(
        &self,
        harness: &str,
        key: &str,
        blocks: Vec<Block>,
        lines: Vec<Line>,
    ) -> Result<Ingested> {
        self.change(|change| {
            let id = session_of(harness, key);
            if change.model.record_of(id).is_none() {
                let (harness, key) = (harness.to_owned(), key.to_owned());
                change.harness(HarnessOperation::BeginSession(NewSession {
                    id,
                    harness,
                    key,
                }))?;
            }
            let mut reading = Reading {
                harness,
                key,
                session: id,
                turn: change.model.open_turn(id),
                goes_on: change.model.archived.has_copies(&SessionFile::of(id)),
                select: change.db.prepare(RECORD)?,
                done: Ingested::default(),
            };
            for line in lines {
                reading.line(change, line)?;
            }
            let done = reading.done;
            // What is aside is in no turn, so no thread takes it in.
            if done.items > done.aside {
                change.sync(id)?;
            }
            for block in blocks {
                change.add_block(Block {
                    is_read: true,
                    has_copies: done.copies > 0,
                    ..block
                })?;
            }
            Ok(done)
        })
    }
}

impl Change<'_> {
    /// Does and records what a harness did. It is an error if that is refused.
    fn harness(&mut self, operation: HarnessOperation) -> Result<()> {
        let at = self.next()?;
        let done = self.model.harness(&operation, at);
        done.map_err(anyhow::Error::msg)?;
        self.writer.add(&Record::of_harness(operation))
    }

    /// Syncs each open segment that names the session.
    fn sync(&mut self, session: SessionId) -> Result<()> {
        for (thread, segment) in self.model.open_segments_of(session) {
            let id = OperationId::new();
            let operation = OnThread::Sync { segment };
            let done = self.thread(&ThreadOperation {
                id,
                thread,
                operation,
            })?;
            done.map_err(anyhow::Error::msg)?;
        }
        Ok(())
    }

    fn put_aside(&mut self, aside: Aside) -> Result<()> {
        let at = self.next()?;
        let done = self.model.put_aside(&aside, at);
        done.map_err(anyhow::Error::msg)?;
        self.writer.add(&Record::Aside(aside))
    }
}

/// A session's file as it is read.
struct Reading<'a> {
    harness: &'a str,
    key: &'a str,
    session: SessionId,
    /// The turn that the session is in.
    turn: Option<TurnId>,
    /// Whether copies from another session came before. Before its first turn, what comes then carries on a
    /// turn that was opened in that session.
    goes_on: bool,
    /// [`RECORD`].
    select: Statement<'a>,
    done: Ingested,
}

/// Whether the items of an entry are in the store.
enum Held {
    No,
    /// Another entry of the session has the harness's id of this one.
    Here,
    /// Another session has the entry, which this one has a copy of.
    Elsewhere,
}

impl Reading<'_> {
    fn line(&mut self, change: &mut Change, Line { at, entry }: Line) -> Result<()> {
        self.done.lines += 1;
        if entry.of == Of::Another {
            self.pass_over();
            return Ok(());
        }
        if entry.parts.is_empty() {
            self.done.silent += 1;
            return Ok(());
        }
        let id = match self.held(change, &entry)? {
            Held::No => entry.id.as_ref(),
            Held::Here => None,
            Held::Elsewhere => {
                self.pass_over();
                return Ok(());
            }
        };
        for part in &entry.parts {
            let name = self.name_of(id, entry.offset, part.mark.as_deref());
            let item = Item {
                id: ItemId::of(&name),
                content: crate::api::Content::Archived(Said {
                    line: at.clone(),
                    part: part.mark.clone(),
                }),
            };
            self.done.items += 1;
            let session = self.session;
            let why = match self.turn {
                _ if entry.of == Of::Subagent => WhyAside::OfASubagent,
                _ if part.opens || (self.turn.is_none() && self.goes_on) => {
                    if let Some(turn) = self.turn {
                        change.harness(HarnessOperation::EndTurn(TurnEnd { session, turn }))?;
                    }
                    let id = TurnId::of(&name);
                    change.harness(HarnessOperation::BeginTurn(NewTurn {
                        id,
                        session,
                        first_item: item,
                    }))?;
                    self.turn = Some(id);
                    self.done.turns += 1;
                    continue;
                }
                Some(_) => {
                    change.harness(HarnessOperation::AddItem(NewItem { session, item }))?;
                    continue;
                }
                None => WhyAside::BeforeTheFirstTurn,
            };
            change.put_aside(Aside { session, item, why })?;
            self.done.aside += 1;
        }
        Ok(())
    }

    /// An entry that is a copy.
    fn pass_over(&mut self) {
        self.done.copies += 1;
        self.goes_on = true;
    }

    /// Whether the store has an item of the entry's own id. A reader of another version may have told the
    /// parts otherwise, or none of them, so the name of the entry itself is looked for too.
    fn held(&mut self, change: &Change, entry: &Entry) -> Result<Held> {
        if entry.id.is_none() {
            return Ok(Held::No);
        }
        let marks = entry.parts.iter().map(|part| part.mark.as_deref());
        let mut held = Held::No;
        for mark in marks.chain([None]) {
            let name = self.name_of(entry.id.as_ref(), entry.offset, mark);
            match self.session_with(change, ItemId::of(&name))? {
                Some(session) if session == self.session => held = Held::Here,
                Some(_) => return Ok(Held::Elsewhere),
                None => {}
            }
        }
        Ok(held)
    }

    /// What the id of an item is made of: its harness, the harness's id of the entry and the mark of the
    /// part, so that a copy is known by it. An id that other sessions have too, and the place of an entry
    /// that has none, stand with the session.
    fn name_of(&self, id: Option<&EntryId>, offset: u64, mark: Option<&str>) -> String {
        let (harness, key) = (self.harness, self.key);
        match id {
            Some(EntryId::Anywhere(id)) => name(&(harness, "id", id, mark)),
            Some(EntryId::InSession(id)) => name(&(harness, "session", key, "id", id, mark)),
            None => name(&(harness, "session", key, "at", offset, mark)),
        }
    }

    /// The session that the store has an item under, in a turn or aside.
    fn session_with(&mut self, change: &Change, item: ItemId) -> Result<Option<SessionId>> {
        let Some((device, sequence_number)) = change.model.record_of(item) else {
            return Ok(None);
        };
        let (kind, body): (String, String) = self
            .select
            .query_row((device, sequence_number), |row| row.try_into())?;
        let record = Record::<IgnoredAny>::read(&kind, &body)
            .with_context(|| format!("Record {sequence_number} of {device} cannot be read"))?;
        Ok(Some(match record {
            Record::Harness(Wrote {
                wrote: HarnessOperation::BeginTurn(turn),
                ..
            }) => turn.session,
            Record::Harness(Wrote {
                wrote: HarnessOperation::AddItem(item),
                ..
            }) => item.session,
            Record::Aside(aside) => aside.session,
            _ => bail!("Record {sequence_number} of {device} does not make the item {item}."),
        }))
    }
}
