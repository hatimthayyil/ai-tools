//! What a harness's hooks tell ai, and what ai answers them: `ai thread hook <harness>`. A
//! harness's [`Hook`] reads its hook's input into an [`Event`] and writes an [`Answer`] in its
//! hook output format; what ai does for an event is the same for every harness, and so are the
//! instructions for a fold's handoff ([`instructions`]) but for their opening, which is the
//! harness's.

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

    /// The opening of the instructions for a fold's handoff ([`instructions`]), a paragraph or
    /// more ending in a newline. For a fold the user asked for: how they asked for it in this
    /// harness, where their direction is, and where the work goes on once the handoff is
    /// written. For an `automatic` fold, one ai starts at the end of the turn that reaches
    /// `[thread] fold-at`: that the context window is nearly full, so ai folds now, that there
    /// is no direction, and where the work goes on.
    fn fold_opening(&self, automatic: bool) -> &'static str;
}

/// The instructions for a fold's handoff that are the same in every harness: what to write, in
/// which parts, how to cite it, and how to aim it at a direction.
const COMMON: &str = include_str!("prompts/fold.txt");

/// The instructions for a fold's handoff in the harness `hook` answers for, for a fold the user
/// asked for or an `automatic` one: its opening ([`Hook::fold_opening`]), a blank line, then
/// what every harness's fold asks for.
pub fn instructions(hook: &dyn Hook, automatic: bool) -> String {
    format!("{}\n{COMMON}", hook.fold_opening(automatic))
}

/// An event of a harness's session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The session's id.
    pub session: String,
    /// Its transcript, when the hook names it.
    pub transcript: Option<PathBuf>,
    /// How full its context is, when the hook tells it.
    pub usage: Option<Usage>,
    pub kind: Kind,
}

/// How full a session's context is: the tokens it holds against the point where its harness
/// compacts it or starts it anew, or, for a harness that does neither, its window. A hook that
/// knows only a share tells it as tokens of a point of 100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Usage {
    /// The tokens the context holds.
    pub tokens: u64,
    /// The tokens it holds when the harness compacts it; 0 when the harness does not know.
    pub point: u64,
}

impl Usage {
    /// Whether the context holds `percent` percent of the point or more; never for a point of 0,
    /// which a harness that does not know the point may tell.
    pub fn reached(&self, percent: u8) -> bool {
        self.point > 0
            && u128::from(self.tokens) * 100 >= u128::from(self.point) * u128::from(percent)
    }
}

/// What happened to the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// It started, as `how` says. `after` is the session before it in the same window, when the
    /// hook tells it: this one goes on from that one.
    Start { how: Began, after: Option<String> },
    /// A turn of it ended. ai's answer may ask the harness to fold the session now
    /// ([`Answer::instructions`]).
    TurnEnd,
    /// It ended.
    End,
    /// A fold of it asks for its thread's view and the instructions for its handoff.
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
    /// New, as a fork: a session that starts from a copy of another's turns, or of some of them.
    /// It is one of its own beside the other, unless the end of the other's transcript says that
    /// it went on in this one ([`crate::harness::Adapter::went_on_in`]).
    Forked,
}

/// What ai answers an event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// The thread the session is attached to, after the event; `None` when it is attached to
    /// none, and when ai failed.
    pub thread: Option<String>,
    /// Text for the model: the thread's view.
    pub context: Option<String>,
    /// Text for the model: the instructions for a fold's handoff ([`instructions`]).
    ///
    /// - In an answer to a fold ([`Kind::Fold`]): always, attached or not, failed or not, with
    ///   the opening for a fold the user asked for.
    /// - In an answer to a turn's end ([`Kind::TurnEnd`]): "fold now". The session's context
    ///   reached `[thread] fold-at` in that turn, with `auto-fold` on
    ///   ([`crate::thread::Table::folds`]), so the harness is to have the model write the
    ///   handoff from these instructions, which open as an automatic fold's, then fold the
    ///   session as its own fold does. Absent, the session goes on. How the harness carries
    ///   this out is its own, such as by blocking the turn's end with the instructions, or by
    ///   running its fold once the turn is over. ai asks for it in no answer yet.
    /// - In any other answer: absent.
    pub instructions: Option<String>,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_context_reaches_a_share_of_its_point_from_that_many_tokens_on() {
        let usage = |tokens| Usage {
            tokens,
            point: 245_000,
        };
        assert!(!usage(195_999).reached(80));
        assert!(usage(196_000).reached(80));
        assert!(usage(245_000).reached(100));
        assert!(usage(0).reached(0));
        let unknown = |tokens| Usage { tokens, point: 0 };
        assert!(
            !unknown(0).reached(80) && !unknown(1).reached(1) && !unknown(u64::MAX).reached(0),
            "an unknown point is never reached"
        );
        let share = Usage {
            tokens: 79,
            point: 100,
        };
        assert!(!share.reached(80) && share.reached(79));
        let huge = Usage {
            tokens: u64::MAX,
            point: u64::MAX,
        };
        assert!(huge.reached(100), "no overflow");
    }
}
