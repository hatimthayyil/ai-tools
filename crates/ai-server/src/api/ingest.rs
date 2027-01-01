//! Ingest: what a session's file gained is archived, and what it says is recorded as operations of its
//! harness.

use serde::{Deserialize, Serialize};

use super::{Item, Newest, Passage, SessionId};

/// - `GET`, with a [`HarnessFile`]: what was read of that file, [`Read`].
/// - `POST`, with [`NewBytes`]: reads the body on from there. It answers with [`Ingested`]. It answers
///   409 if the file was read further meanwhile or not so far, and 403 or 422, with the reason, where the
///   file is not to be read. It records nothing then.
pub const INGEST: &str = "/v1/ingest";

/// How many bytes may be sent at once. The longest line of a harness has pictures in it, and what it
/// sends its model at once is limited to 32 MB.
pub const LONGEST_INGEST: usize = 256 << 20;

/// The file of a session, as its harness has it. A subagent's file is that of a session of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessFile {
    pub harness: String,
    /// The harness's own id of the session.
    pub key: String,
    /// Where it is, which tells whether the harness rewrites it, and is what an error names.
    pub path: String,
}

/// What was read of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Read {
    /// What the archive has of it, which ends where its last line that was read does. Absent if none was.
    pub newest: Option<Newest>,
}

/// The query that says what the bytes of the body are. They need not end where a line does: what comes
/// after the last whole line is left for the next time. Their sender has seen that the file still holds what
/// was read of it before.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewBytes {
    pub harness: String,
    pub key: String,
    pub path: String,
    /// The byte that they start at: where what was read ends.
    pub from: u64,
    /// Whether they are the last that the file has.
    pub completes: bool,
}

/// What was read, and what became of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ingested {
    /// How far the file is read now.
    pub to: u64,
    /// Each line is an entry of the session's.
    pub lines: u64,
    /// The entries that say nothing of a conversation, which have no item.
    pub silent: u64,
    /// The entries that are copies from another session, which have no item either.
    pub copies: u64,
    /// The items recorded, those in turns and those aside.
    pub items: u64,
    /// The turns begun.
    pub turns: u64,
    pub aside: u64,
}

impl Ingested {
    /// Both, one after the other.
    pub fn and(self, next: Ingested) -> Ingested {
        Ingested {
            to: next.to,
            lines: self.lines + next.lines,
            silent: self.silent + next.silent,
            copies: self.copies + next.copies,
            items: self.items + next.items,
            turns: self.turns + next.turns,
            aside: self.aside + next.aside,
        }
    }
}

/// The content of an item.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Content {
    /// What the harness wrote, character for character.
    Text(String),
    /// In the archive.
    Archived(Said),
}

impl From<String> for Content {
    fn from(text: String) -> Content {
        Content::Text(text)
    }
}

/// What a part of an entry of a session's file says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Said {
    /// The entry: its line, without the newline.
    pub line: Passage,
    /// What tells the part from the others of its entry, as the harness's reader marks it. Absent for the
    /// part that has none, and where the reader cannot tell what the entry says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
}

/// An item of a session that is in no turn of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Aside<C = Content> {
    pub session: SessionId,
    pub item: Item<C>,
    pub why: WhyAside,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WhyAside {
    /// It comes before the first turn of its session, and no copies from another session before it.
    BeforeTheFirstTurn,
    /// The file is of a session, and the harness marks the entry as a subagent's of it.
    OfASubagent,
}
