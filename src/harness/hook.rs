//! What a harness's hooks tell ai, and what ai answers them: `ai thread hook <harness>`. A
//! harness's [`Hook`] reads its hook's input into an [`Event`] and writes an [`Answer`] in its
//! hook output format; what ai does for an event is the same for every harness.

use std::path::PathBuf;

use anyhow::Result;

/// How a harness's hook input and output are read and written.
pub trait Hook {
    /// The event `input` tells of: the JSON the harness's hook gives on stdin. An error when it
    /// is not one, or lacks a field ai needs.
    fn event(&self, input: &[u8]) -> Result<Event>;

    /// `answer` to `event` in the harness's hook output format, lines told to the user included;
    /// empty when it has nothing to say.
    fn answer(&self, event: &Event, answer: &Answer) -> Result<String>;
}

/// An event of a harness's session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The session's id.
    pub session: String,
    /// Its transcript, when the hook names it.
    pub transcript: Option<PathBuf>,
    pub kind: Kind,
}

/// What happened to the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// It started, as `how` says. `after` is the session before it in the same window, when the
    /// hook tells it: this one goes on from that one.
    Start { how: Began, after: Option<String> },
    /// A turn of it ended.
    TurnEnd,
    /// It ended.
    End,
    /// A fold of it asks for its thread's view.
    Fold,
}

/// How a session started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Began {
    /// New, at the harness's start.
    New,
    /// New, in a window whose session was cleared.
    Cleared,
    /// Resumed.
    Resumed,
    /// Anew after a compaction.
    Compacted,
}

/// What ai answers an event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// The thread the session is attached to, after the event; `None` when it is attached to
    /// none, and when ai failed.
    pub thread: Option<String>,
    /// Text for the model: the thread's view.
    pub context: Option<String>,
    /// Lines for the user beside what failed, each once: warnings, such as that an earlier
    /// commit of `~/ai` failed or that a file a thread read is gone, which a command other than
    /// `ai thread hook` prints on stderr ([`crate::tell`]).
    pub told: Vec<String>,
    /// What failed, for the user: a line, and for some failures, such as a view's build whose
    /// lines failed, a line for each part that failed after it. The rest of the answer is what
    /// ai did all the same: a commit ai could not ask for leaves the thread and the view.
    pub failed: Option<String>,
}

impl Answer {
    /// The answer to an event of a session attached to no thread, or one ai did nothing for.
    pub fn none() -> Answer {
        Answer::default()
    }

    /// The answer to an event of a session attached to `thread`.
    pub fn attached(thread: String) -> Answer {
        Answer {
            thread: Some(thread),
            ..Answer::default()
        }
    }

    /// The answer to an event ai failed at, `failed` saying how.
    pub fn failed(failed: String) -> Answer {
        Answer {
            failed: Some(failed),
            ..Answer::default()
        }
    }
}
