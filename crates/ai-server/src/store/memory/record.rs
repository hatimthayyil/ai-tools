//! The kinds of record that make up the user's memory, and what the body of each says.

use jiff::Timestamp;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::api::{NoteId, Place, SummaryId, TreeId, Writer};

#[derive(Clone, Debug)]
pub enum MemoryRecord {
    Note(Note),
    Summary(Summary),
    NewTree(NewTree),
    UseTree(UseTree),
    DropTree(DropTree),
    Rewrite(Rewrite),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub id: NoteId,
    /// When it was written. Its record is later than that where it is brought from another store.
    pub time: Timestamp,
    pub text: String,
    #[serde(default)]
    pub writer: Writer,
    #[serde(default)]
    pub place: Place,
    /// The name of the store that it was first written to, if that is another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// A text that stands for a run of notes in a tree. It takes the place of the one that the tree had for
/// the run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    pub id: SummaryId,
    pub tree: TreeId,
    pub covers: Covers,
    pub text: String,
    /// Every note and summary that its writer was shown. `None` where that is not known, as it is brought from
    /// another store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_from: Option<Vec<Source>>,
    pub writer: Writer,
    /// When it was written. Its record is later than that where it is brought from another store.
    pub time: Timestamp,
    /// The name of the store that it was first written to, if that is another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// Notes that follow one another.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Covers {
    pub first: NoteId,
    pub last: NoteId,
}

/// Something that a summary was made from. Its id tells which it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Source {
    Note(NoteId),
    Summary(SummaryId),
}

/// A tree is made. Its number is how many were made before it, and one.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewTree {
    pub id: TreeId,
    /// The tree of which it is a copy, as that one is then. `None` for one that begins without a summary.
    ///
    /// The first tree is made with the first note and is the current one. A later one becomes the one being
    /// built.
    pub copy_of: Option<TreeId>,
}

/// A tree becomes the current one. It is then no longer the one being built, if it was.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseTree {
    pub tree: TreeId,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DropTree {
    pub tree: TreeId,
}

/// The user asks for summaries of a tree to be written again. Each holds until another takes its place.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rewrite {
    pub tree: TreeId,
    pub what: What,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum What {
    /// Every summary that the tree has then and that covers one of these notes.
    Over(Covers),
    Summary(SummaryId),
}

impl MemoryRecord {
    /// The record that a kind and a body say; `None` for a kind that is not of the memory.
    pub fn read(kind: &str, body: &str) -> serde_json::Result<Option<MemoryRecord>> {
        fn of<T: DeserializeOwned>(
            body: &str,
            record: impl FnOnce(T) -> MemoryRecord,
        ) -> serde_json::Result<Option<MemoryRecord>> {
            serde_json::from_str(body).map(|body| Some(record(body)))
        }
        match kind {
            "note" => of(body, MemoryRecord::Note),
            "summary" => of(body, MemoryRecord::Summary),
            "new-tree" => of(body, MemoryRecord::NewTree),
            "use-tree" => of(body, MemoryRecord::UseTree),
            "drop-tree" => of(body, MemoryRecord::DropTree),
            "rewrite" => of(body, MemoryRecord::Rewrite),
            _ => Ok(None),
        }
    }

    pub fn write(&self) -> serde_json::Result<(&'static str, String)> {
        Ok(match self {
            MemoryRecord::Note(note) => ("note", serde_json::to_string(note)?),
            MemoryRecord::Summary(summary) => ("summary", serde_json::to_string(summary)?),
            MemoryRecord::NewTree(new) => ("new-tree", serde_json::to_string(new)?),
            MemoryRecord::UseTree(used) => ("use-tree", serde_json::to_string(used)?),
            MemoryRecord::DropTree(dropped) => ("drop-tree", serde_json::to_string(dropped)?),
            MemoryRecord::Rewrite(rewrite) => ("rewrite", serde_json::to_string(rewrite)?),
        })
    }
}
