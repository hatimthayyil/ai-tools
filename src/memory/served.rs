//! The memory as the server gives it. Each command of `ai memory` that asks it is a method of [`Memory`],
//! beside what else is its own.

use std::time::Duration;

use ai_server::{
    api::{
        self, LINE_LENGTH, Line, NewNote, Note, NoteId, Outline, Request, Run, Summarising,
        TreeChange, Trees, Writer,
    },
    client::{Client, Error},
};
use anyhow::{Context, Result, anyhow};
use jiff::Timestamp;

use super::{
    meta::{self, Meta},
    old::{Files, Site},
    record::{Kind, Message, Place, field, ts_of},
};
use crate::{
    summariser::{NODE, Who},
    tree::Coord,
};

/// How long a command waits for an answer. A note waits for the notes and thread items that others add
/// at the time.
const LIMIT: Duration = Duration::from_secs(30);

// The server says which notes need a summary, and the summariser how long one is.
const _: () = assert!(LINE_LENGTH == NODE);

/// What a view shows for a note that needs a summary, which is not written yet.
pub const PLACEHOLDER: &str = "(not summarised yet: zoom it)";

/// Which notes of the files of ai 0.21 the store lacks.
pub enum Lacks {
    Nothing,
    /// All of them, and it has no other.
    All,
    /// Those from this number on. They can still get their numbers.
    Last(u64),
    /// Some, and others have their numbers.
    Apart,
}

/// The user's memory, asked of a server.
pub struct Memory<'a> {
    client: &'a Client,
}

impl From<Coord> for Run {
    fn from(c: Coord) -> Run {
        Run {
            first: c.id(),
            count: c.n(),
        }
    }
}

impl<'a> Memory<'a> {
    pub fn of(client: &'a Client) -> Memory<'a> {
        Memory { client }
    }

    /// Adds a note, which `who` writes at `place`, and tells its number.
    pub(super) fn add(&self, text: &str, place: &Place, who: &Who) -> Result<u64> {
        let (place, who) = (place.clone(), who.clone());
        let note = NewNote {
            id: NoteId::new(),
            text: text.to_owned(),
            writer: Writer {
                agent: who.agent,
                model: who.model,
                session: who.session,
            },
            place: api::Place {
                repo: place.repo,
                project: place.project,
                head: place.head,
                branch: place.branch,
            },
            time: None,
            origin: None,
        };
        let numbers = self.client.add_notes(vec![note], LIMIT).map_err(|e| {
            let what = match e {
                // One that is stopping may have saved it before.
                Error::TimedOut(_)
                | Error::Stopping { .. }
                | Error::Unanswered(_)
                | Error::Unreadable(_) => {
                    "It is not known whether the note was saved. Look for it with `ai memory grep` before you \
                     note it again"
                }
                _ => "The note is not saved",
            };
            anyhow::Error::from(e).context(what)
        })?;
        numbers
            .first()
            .copied()
            .context("The server gave the note no number.")
    }

    /// Adds notes of days gone by, each a text and its time, and tells their numbers.
    pub(super) fn add_dated(&self, notes: &[(&str, Timestamp)]) -> Result<Vec<u64>> {
        let note = |&(text, time): &(&str, Timestamp)| NewNote {
            id: NoteId::new(),
            text: text.to_owned(),
            writer: Writer::default(),
            place: api::Place::default(),
            time: Some(time),
            origin: None,
        };
        let notes = notes.iter().map(note).collect();
        self.client.add_notes(notes, LIMIT).map_err(plain)
    }

    /// Which notes in the files at `site` the store lacks. It has them all if it has the last of them. With no
    /// note in either, a memory still in the ref of an earlier ai is an error.
    pub(super) fn lacks(&self, site: &Site) -> Result<Lacks> {
        let Some((last, old)) = site.last_note()? else {
            if self.outline(None)?.notes == 0 {
                site.check_ref()?;
            }
            return Ok(Lacks::Nothing);
        };
        let note = |number: u64| -> Result<Option<Message>> {
            let run = Run {
                first: number,
                count: 1,
            };
            Ok(self.messages_of(run)?.pop())
        };
        if note(last)?.as_ref() == Some(&old) {
            return Ok(Lacks::Nothing);
        }
        let notes = self.outline(None)?.notes;
        let Some(newest) = notes.checked_sub(1) else {
            return Ok(Lacks::All);
        };
        let files = Files::open(site)?.context("The memory's files vanished.")?;
        let snap = files.snapshot()?;
        let its = snap.messages().get(newest as usize);
        Ok(match its.is_some() && its == note(newest)?.as_ref() {
            true => Lacks::Last(notes),
            false => Lacks::Apart,
        })
    }

    /// The outline of tree `tree`, or of the current one.
    pub(super) fn outline(&self, tree: Option<u64>) -> Result<Outline> {
        self.client.memory(tree, LIMIT).map_err(plain)
    }

    pub(super) fn trees(&self) -> Result<Trees> {
        self.client.trees(LIMIT).map_err(plain)
    }

    pub(super) fn change_tree(&self, change: TreeChange) -> Result<Trees> {
        self.client.change_tree(change, LIMIT).map_err(plain)
    }

    /// How the writing of summaries goes, with the events from number `from` on, or without any.
    pub(super) fn summarising(&self, from: Option<u64>) -> Result<Summarising> {
        self.client.summarising(from, LIMIT).map_err(plain)
    }

    pub(super) fn ask(&self, request: Request) -> Result<Summarising> {
        self.client.ask_for_summaries(request, LIMIT).map_err(plain)
    }

    /// Every note, by number.
    pub fn messages(&self) -> Result<Vec<Message>> {
        let notes = self.client.notes(LIMIT)?;
        Ok(notes.into_iter().map(message).collect())
    }

    /// The notes of `run` that there are.
    pub(super) fn messages_of(&self, run: impl Into<Run>) -> Result<Vec<Message>> {
        let notes = self.client.notes_of(run.into(), LIMIT)?;
        Ok(notes.into_iter().map(message).collect())
    }

    /// The line of each of `coords` in tree `tree`, or in the current one; `None` for one beyond the last
    /// note.
    pub(super) fn lines(&self, tree: Option<u64>, coords: &[Coord]) -> Result<Vec<Option<Line>>> {
        let runs = coords.iter().map(|&c| c.into()).collect();
        self.client.lines(tree, runs, LIMIT).map_err(plain)
    }

    /// `lines` as they are printed, each with the head that `meta` gives it.
    pub(super) fn printed(&self, lines: &[(Coord, Line)], meta: &Meta) -> Result<Vec<meta::Line>> {
        // The fields are of every note under a line, and the dates of the first and last alone.
        let first = lines.iter().map(|(c, _)| c.id()).min().unwrap_or(0);
        let end = lines.iter().map(|(c, _)| c.end()).max().unwrap_or(0);
        let count = end - first;
        let messages = match meta.fields.is_empty() {
            true => Vec::new(),
            false => self.messages_of(Run { first, count })?,
        };
        let print = |(c, line): &(Coord, Line)| {
            let ends = [line.first_time, line.last_time].map(|time| Message {
                ts: ts_of(time),
                ..Message::new(Kind::Note, "")
            });
            let of = match meta.fields.is_empty() {
                true => &ends[..],
                false => &messages[(c.id() - first) as usize..(c.end() - first) as usize],
            };
            meta.line(*c, of, line.text.as_deref().unwrap_or(PLACEHOLDER))
        };
        Ok(lines.iter().map(print).collect())
    }
}

/// What the server refused, in its own words; any other error as it is.
fn plain(e: Error) -> anyhow::Error {
    match e {
        Error::Refused { status, message } if status.is_client_error() => anyhow!(message),
        e => e.into(),
    }
}

/// Where a note or summary was first written: the store that it was brought from, or the device that added
/// it.
pub(super) fn origin(of: Option<String>, device: &str) -> String {
    of.unwrap_or_else(|| short(device))
}

/// The short form of a device's id, by which the commands name it: enough to tell a user's devices apart.
pub(super) fn short(device: &str) -> String {
    let id = device.strip_prefix("device_").unwrap_or(device);
    id.chars().take(6).collect()
}

pub(super) fn who(writer: Writer) -> Who {
    Who {
        agent: field(&writer.agent),
        model: field(&writer.model),
        session: field(&writer.session),
    }
}

/// A note as the commands show it: with its time in the memory's form, and each field as one word.
fn message(note: Note) -> Message {
    Message {
        ts: ts_of(note.time),
        kind: Kind::Note,
        origin: origin(note.origin, &note.device),
        place: Place {
            repo: field(&note.place.repo),
            project: field(&note.place.project),
            head: field(&note.place.head),
            branch: field(&note.place.branch),
        },
        who: who(note.writer),
        text: note.text,
    }
}
