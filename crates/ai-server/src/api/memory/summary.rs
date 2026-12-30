//! The writing of the summaries, which the server does by itself: how it goes, and what a client asks
//! of it.

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use super::Run;

/// `GET`: the [`Summarising`]. `GET` of `/<n>` under it: the same, with the events from the n-th on.
/// `POST` with a [`Request`]: does as it says, and answers with the [`Summarising`] after it.
pub const SUMMARIES: &str = "/v1/memory/summaries";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Request {
    /// Write every summary that is missing or stale, now, also if one failed too often before. It is
    /// refused with 409 while the writing is paused.
    Write,
    /// Begin no summary until [`Request::Resume`], also after a restart. One that is being written is
    /// finished.
    Pause,
    Resume,
}

/// How the writing of summaries goes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Summarising {
    pub is_paused: bool,
    /// Whether the server is at it. It ends when nothing is left, when tries fail too often, or, once
    /// paused, when those being written are done.
    pub is_working: bool,
    /// The tree that it writes to.
    pub tree: u64,
    /// Whether that tree is one being built, and not the current one.
    pub is_rebuilding: bool,
    /// By the power of two that is how many notes a line shows.
    pub levels: Vec<Level>,
    /// The runs whose summaries are being written.
    pub running: Vec<Run>,
    /// Those that failed and are tried again later.
    pub waiting: Vec<Run>,
    /// Why no summary was written the last time that one was tried. `None` once one is.
    pub failure: Option<SummaryFailure>,
    /// What happened since the server started, from the event that the client asked for on. The server
    /// keeps the latest ones only.
    pub events: Vec<SummaryEvent>,
    /// The number of the next event.
    pub next_event: u64,
}

/// The lines of a tree that show as many notes as each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Level {
    pub lines: u64,
    /// How many of them have their text, which is not stale.
    pub written: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SummaryFailure {
    pub time: Timestamp,
    /// The run whose summary failed; `None` if the summariser could not start at all.
    pub run: Option<Run>,
    pub error: String,
    /// How many tries failed since a summary was last written, whichever they were of.
    pub tries: u32,
    /// When it is tried again. `None` if only a new note or a request to write brings another try.
    pub next_try: Option<Timestamp>,
}

/// The end of one try to write a summary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SummaryEvent {
    pub run: Run,
    pub seconds: f64,
    pub spent: Spent,
    pub outcome: Outcome,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    Written {
        characters: usize,
    },
    Failed {
        error: String,
        tries: u32,
        /// After how many seconds it is tried again, if it is.
        next_try_after: Option<f64>,
    },
}

/// What requests to a model took.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Spent {
    pub requests: u64,
    /// Those of them that asked for the same text again, in another form or length.
    pub retries: u64,
    pub tokens: u64,
    /// In US dollars, as the harness or the provider tells it.
    pub cost: f64,
}
