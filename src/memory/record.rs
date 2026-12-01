//! The records the memory keeps: a message and the node a summary is, with the time stamps they
//! carry, and which sources need no summary.

use jiff::{civil::DateTime, tz::TimeZone};
use serde::{Deserialize, Serialize};

use crate::{
    summariser::{NODE, Who},
    text::flat,
};

const TS: &str = "%Y%m%dT%H%M%SZ";

/// What a message is: the user's words, the AI's, a tool call, or a note.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, clap::ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    User,
    Ai,
    Tool,
    Note,
}

impl Kind {
    /// Its name, as a message's label gives it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::User => "user",
            Kind::Ai => "ai",
            Kind::Tool => "tool",
            Kind::Note => "note",
        }
    }

    /// Whether this kind shows in the view: a tool call's line is empty, seen only by zooming.
    pub fn shown(self) -> bool {
        self != Kind::Tool
    }
}

/// Where a message was written: the repository, the project, and the `HEAD` and branch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub repo: String,
    pub project: String,
    pub head: String,
    pub branch: String,
}

/// A leaf of the memory: what was said or noted, when, where and by whom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub ts: String,
    pub kind: Kind,
    pub origin: String,
    pub place: Place,
    pub who: Who,
    pub text: String,
}

/// A summary in the tree: its text, when and by whom it was written, and whether it is stale.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Node {
    pub ts: String,
    pub origin: String,
    pub who: Who,
    /// Built from sources that have changed since: the text stays until it is rebuilt.
    pub stale: bool,
    pub text: String,
}

/// A field's value as the memory stores it: whitespace becomes `_`, so every line that shows the
/// field keeps it one word.
pub fn field(v: &str) -> String {
    v.chars()
        .map(|c| if c.is_whitespace() { '_' } else { c })
        .collect()
}

/// Whether `ts` is a time stamp in the form the memory writes.
pub fn valid_ts(ts: &str) -> bool {
    DateTime::strptime(TS, ts).is_ok()
}

impl Message {
    /// Unstamped: [`crate::memory::Store::append`] gives it the time it lands in the log.
    pub fn new(kind: Kind, text: &str) -> Message {
        Message {
            ts: String::new(),
            kind,
            origin: String::new(),
            place: Place::default(),
            who: Who::default(),
            text: text.into(),
        }
    }

    /// The message as the tree sees it: a note bare, a chat message as `kind: text`.
    pub fn label(&self) -> String {
        match self.kind {
            Kind::Note => self.text.clone(),
            k => format!("{}: {}", k.name(), self.text),
        }
    }

    /// Its leaf: the flat label, or empty for a kind not [`Kind::shown`].
    pub fn line(&self) -> String {
        if self.kind.shown() {
            flat(&self.label())
        } else {
            String::new()
        }
    }

    /// `YYYY-MM-DD HH:MM` in the time zone `tz`.
    pub fn time_in(&self, tz: &TimeZone) -> String {
        let at = DateTime::strptime(TS, &self.ts)
            .and_then(|dt| dt.to_zoned(TimeZone::UTC))
            .expect("a decoded timestamp");
        at.with_time_zone(tz.clone())
            .strftime("%Y-%m-%d %H:%M")
            .to_string()
    }
}

/// The time now, as a time stamp.
pub fn now() -> String {
    ts(jiff::Timestamp::now().to_zoned(TimeZone::UTC).datetime())
}

fn ts(dt: DateTime) -> String {
    dt.strftime(TS).to_string()
}

/// The midnight that starts `date`, in UTC, as a time stamp.
pub fn midnight(date: jiff::civil::Date) -> String {
    ts(date.to_datetime(jiff::civil::Time::midnight()))
}

/// A source that fits in [`NODE`] characters is its own node: `kind: text`, or two lines joined.
pub fn free(text: String) -> Option<String> {
    (text.chars().count() <= NODE).then_some(text)
}

/// `a` and `b` as one line; an empty side (hidden tool calls) adds nothing.
pub fn joined(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b.into(),
        (_, true) => a.into(),
        _ => format!("{a} {b}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_shows_as_its_label_and_time() {
        let m = Message {
            ts: "20261003T142233Z".into(),
            ..Message::new(Kind::Tool, "line one\n\nline two\n")
        };
        assert_eq!(m.label(), "tool: line one\n\nline two\n");
        assert_eq!(m.line(), "");
        let note = Message {
            kind: Kind::Note,
            ..m.clone()
        };
        assert_eq!(note.label(), "line one\n\nline two\n");
        assert_eq!(note.line(), "line one  line two ");
        let tz = TimeZone::fixed(jiff::tz::offset(-15));
        assert_eq!(m.time_in(&tz), "2026-10-02 23:22");
        assert_eq!(m.time_in(&TimeZone::UTC), "2026-10-03 14:22");
        assert_eq!(field("feature/a b\tc"), "feature/a_b_c");
    }

    #[test]
    fn free_nodes_fit() {
        assert_eq!(free("x".repeat(NODE)).map(|s| s.len()), Some(NODE));
        assert_eq!(free("x".repeat(NODE + 1)), None);
        assert!(free("é".repeat(NODE)).is_some());
        assert_eq!(joined("a", "b"), "a b");
    }
}
