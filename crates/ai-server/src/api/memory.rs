//! The user's memory: notes, which every thread of every project reads, the summaries of them, and the
//! lines that show both.

mod summary;
mod tree;

use std::{fmt, str::FromStr};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

pub use self::{summary::*, tree::*};
use super::NoteId;

/// `GET`: the [`Outline`] of the memory, in its current tree. Under it, `/trees/<n>` is that in tree n.
pub const MEMORY: &str = "/v1/memory";

/// `POST` with [`NewNotes`]: adds them all and answers with [`Added`], or adds none and answers with 409.
/// `GET`: the [`Notes`], all of them. `GET` of `/<run>` under it: those of a [`Run`].
pub const NOTES: &str = "/v1/memory/notes";

/// `POST` with [`Runs`]: the [`Lines`] of those runs. It adds nothing; the runs of one view would be
/// too many for a path.
pub const LINES: &str = "/v1/memory/lines";

/// The most characters that a line has.
pub const LINE_LENGTH: usize = 512;

/// Notes that follow one another. As text it is `2184+8`: the number of the first, and how many. One note
/// alone is `7`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub first: u64,
    pub count: u64,
}

impl fmt::Display for Run {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.count {
            1 => write!(f, "{}", self.first),
            count => write!(f, "{}+{count}", self.first),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("'{0}' is not a run of notes, such as 2184+8 or 7")]
pub struct NotARun(String);

impl FromStr for Run {
    type Err = NotARun;

    fn from_str(text: &str) -> Result<Run, NotARun> {
        let (first, count) = text.split_once('+').unwrap_or((text, "1"));
        match (first.parse(), count.parse()) {
            (Ok(first), Ok(count)) => Ok(Run { first, count }),
            _ => Err(NotARun(text.to_owned())),
        }
    }
}

/// Which AI agent wrote something. A part is empty where it is not known.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Writer {
    /// The harness, or what the agent calls itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// The harness's own id of the session.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
}

/// Where a note was written. A part is empty where there is none.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    /// The git repository, as `owner/name`, or by its folder's name if it has no remote.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// The id of the project of `ai`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// The commit that was checked out.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub branch: String,
}

/// Notes to add, in this order.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewNotes {
    pub notes: Vec<NewNote>,
    /// The number that the first is to get, if only that will do. They are refused where it would get another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<u64>,
}

/// A note to add. The client gives its id, so a note that is sent again is known for what it is.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewNote {
    pub id: NoteId,
    pub text: String,
    #[serde(default)]
    pub writer: Writer,
    #[serde(default)]
    pub place: Place,
    /// When it was written, if that is not now. It is no earlier than the note before it. A note that has a
    /// time is not new, and begins no summary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<Timestamp>,
    /// The name of the store that it was first written to, if that is another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// The answer to [`NewNotes`].
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Added {
    /// The number of each, in the order in which they were sent.
    pub numbers: Vec<u64>,
}

/// How far the memory goes, in one tree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outline {
    /// How many notes there are. They are numbered from 0.
    pub notes: u64,
    /// The number of the tree.
    pub tree: u64,
    /// The runs whose [`Line`] has no text yet.
    pub unwritten: Vec<Run>,
}

/// Notes in the order of their numbers.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Notes {
    /// Of a run that goes on past the last note, those that are there.
    pub notes: Vec<Note>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    /// How many notes came before it. It never changes.
    pub number: u64,
    pub text: String,
    pub writer: Writer,
    pub place: Place,
    /// When it was written.
    pub time: Timestamp,
    /// The device that added it.
    pub device: String,
    /// The name of the store that it was first written to, if that is another.
    pub origin: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runs {
    /// The number of the tree whose lines they are; `None` for the current one.
    #[serde(default)]
    pub tree: Option<u64>,
    pub runs: Vec<Run>,
}

/// The answer to [`Runs`], in their order.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Lines {
    /// `None` for a run that has no line: a line shows 1, 2, 4, 8 and so on notes, the first of which has
    /// a number that is a multiple of how many they are.
    pub lines: Vec<Option<Line>>,
}

/// Who wrote a summary, and when.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Written {
    pub writer: Writer,
    pub time: Timestamp,
    /// The device that added it.
    pub device: String,
    /// The name of the store that it was first written to, if that is another.
    pub origin: Option<String>,
}

/// One line that stands for a run of notes in a view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Line {
    /// The text of its summary. Without one, that of the note, or those of the run's two halves, one after
    /// the other, where that is no longer than [`LINE_LENGTH`]. `None` where it needs a summary that is not
    /// written yet.
    pub text: Option<String>,
    /// Where its text comes from, if that is a summary.
    pub summary: Option<Written>,
    /// When the first note of the run was written, and the last.
    pub first_time: Timestamp,
    pub last_time: Timestamp,
}
