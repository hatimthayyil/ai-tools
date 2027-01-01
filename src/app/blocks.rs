//! A thread's blocks, built from the store: what the core holds of them, and beside it what each of
//! them says. Nothing is made into HTML here.

use std::collections::HashMap;

use anyhow::{Context, Result};
use app_core::{Block, BlockId, Kind, ThreadId, Turn};
use jiff::Timestamp;

use super::conversation::Place;
use crate::{
    file::pretty,
    harness::{Framed, Harness},
    project::{PROJECTS, read_id},
    settings_file::Homes,
    thread::{self, Marker, Store, Tree},
};

/// A thread as it was when it was read.
#[derive(Debug, PartialEq)]
pub struct List {
    /// Oldest first.
    pub blocks: Vec<Block>,
    /// What each block says.
    pub texts: HashMap<BlockId, Text>,
    /// Where a conversation goes on from it, or why that is not known.
    pub place: Result<Place, String>,
}

/// What a block says. A message is never split.
#[derive(Clone, Debug, PartialEq)]
pub enum Text {
    User(String),
    /// A message from another agent, and what its harness says of it.
    Agent {
        from: String,
        notice: Option<String>,
        text: String,
    },
    Assistant(String),
    /// The run of tool calls and results between two other blocks. It can hold no call: a marker can
    /// stand between a call and its result.
    Tools {
        calls: usize,
    },
    Marker(Marker),
}

impl Text {
    fn kind(&self) -> Kind {
        match self {
            Text::User(_) => Kind::User,
            Text::Agent { .. } => Kind::Agent,
            Text::Assistant(_) => Kind::Assistant,
            Text::Tools { .. } => Kind::Tools,
            Text::Marker(_) => Kind::Marker,
        }
    }
}

/// Reads `thread`: the branch of its newest item, which is the one `ai thread view` shows outside a
/// session. It opens the project by its folder, as [`Index`](super::Index) does.
pub fn read(homes: &Homes, thread: &ThreadId) -> Result<List> {
    let root = homes.repo.join(PROJECTS).join(&thread.project);
    let id = read_id(&root)?.with_context(|| {
        format!(
            "{} holds no id to say which project's it is.",
            pretty(&root)
        )
    })?;
    let snapshot = Store::in_folder(homes, root, id, &homes.repo)?
        .existing(&thread.name)?
        .snapshot()?;
    Ok(List::new(&snapshot.tree()?, Place::of(&snapshot)))
}

impl List {
    /// The blocks of the branch of `tree`'s newest item.
    ///
    /// A block's id is the number of its first item in the store, and its revision that of its last.
    /// The store only adds items, so an id stays, and a run of tool calls that grew has a higher
    /// revision. Each item has one parent, so the two say exactly which items a block covers.
    fn new(tree: &Tree, place: Result<Place, String>) -> List {
        let newest = tree.items().len().checked_sub(1);
        let mut turn = Turn {
            number: 0,
            time: Timestamp::UNIX_EPOCH,
        };
        let mut list: Vec<(Block, Text)> = Vec::new();
        for seq in newest.map(|i| tree.branch(i)).unwrap_or_default() {
            let item = &tree.items()[seq];
            let place = tree.place(seq);
            if place.item == 0 {
                turn = Turn {
                    number: place.turn,
                    time: item.ts,
                };
            }
            let text = match &item.kind {
                thread::Kind::User(t) => Text::User(t.clone()),
                thread::Kind::Work { from, text } => {
                    let harness = item.id.harness.parse::<Harness>();
                    let framed =
                        harness.map_or_else(|_| Framed::bare(text), |h| h.adapter().open(text));
                    Text::Agent {
                        from: from.clone(),
                        notice: framed.notice,
                        text: framed.body,
                    }
                }
                thread::Kind::Text(t) => Text::Assistant(t.clone()),
                thread::Kind::Marker(m) => Text::Marker(m.clone()),
                kind @ (thread::Kind::ToolCall { .. } | thread::Kind::ToolResult { .. }) => {
                    let one = usize::from(matches!(kind, thread::Kind::ToolCall { .. }));
                    if let Some((block, Text::Tools { calls })) = list.last_mut() {
                        *calls += one;
                        block.revision = seq as u64;
                        continue;
                    }
                    Text::Tools { calls: one }
                }
            };
            let block = Block {
                id: BlockId(seq.to_string()),
                revision: seq as u64,
                kind: text.kind(),
                turn,
            };
            list.push((block, text));
        }
        let (blocks, texts): (Vec<_>, Vec<_>) = list.into_iter().unzip();
        List {
            texts: blocks.iter().map(|b| b.id.clone()).zip(texts).collect(),
            blocks,
            place,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use tempfile::TempDir;

    use super::*;
    use crate::{
        project::Project,
        thread::write::{Attach, Create, Sync},
    };

    /// The blocks of a thread at two moments: once it has read `first` lines of the session in
    /// `tests/fixtures/claude/<name>.jsonl`, and once it has read all of them. A line for each block:
    /// its id, its revision, its turn, and what it says.
    fn read_twice(name: &str, first: usize) -> [Vec<String>; 2] {
        let dir = TempDir::new().unwrap();
        let (homes, checkout) = (Homes::at(&dir.path().join("home")), dir.path().join("kiln"));
        fs::create_dir_all(&homes.home).unwrap();
        fs::create_dir(&checkout).unwrap();
        Project::init_in(&checkout, &homes).unwrap();
        let store = Store::open_in(&homes, &checkout).unwrap();
        let (thread, harness, session) = ("main".to_owned(), "claude".to_owned(), "s".to_owned());
        let create = Create {
            thread: thread.clone(),
        };
        create.apply(&store).unwrap();
        let whole = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude")
            .join(name)
            .with_extension("jsonl");
        let whole = fs::read_to_string(whole).unwrap();
        let transcript = checkout.join("transcript.jsonl");
        let id = ThreadId {
            project: "kiln".into(),
            name: thread.clone(),
        };
        let blocks = || {
            let list = read(&homes, &id).unwrap();
            let line = |b: &Block| {
                let text = &list.texts[&b.id];
                assert_eq!(text.kind(), b.kind);
                let says = match text {
                    Text::User(t) => format!("user: {t}"),
                    Text::Agent { from, .. } => format!("agent {from}"),
                    Text::Assistant(t) => format!("assistant: {t}"),
                    Text::Tools { calls } => format!("tools: {calls}"),
                    Text::Marker(m) => format!("{m:?}"),
                };
                let says: String = says.chars().take(40).collect();
                format!("{} r{} t{} {says}", b.id.0, b.revision, b.turn.number)
            };
            list.blocks.iter().map(line).collect()
        };
        let begun: String = whole.split_inclusive('\n').take(first).collect();
        fs::write(&transcript, begun).unwrap();
        let attach = Attach {
            thread,
            harness: harness.clone(),
            session: session.clone(),
            transcript: Some(transcript.clone()),
        };
        attach.apply(&store).unwrap();
        let before = blocks();
        fs::write(&transcript, whole).unwrap();
        let sync = Sync {
            harness,
            session,
            transcript: Some(transcript),
        };
        sync.apply(&store).unwrap();
        [before, blocks()]
    }

    /// A run of tool calls is one block, which keeps its id as it grows. A marker is a block too.
    #[test]
    fn tool_calls_between_two_messages_are_one_block() {
        let [before, after] = read_twice("interject", 3);
        insta::assert_snapshot!(before.join("\n"), @r"
        0 r0 t0 user: Run the tests and fix what fails.
        1 r1 t0 assistant: Running the tests.
        2 r2 t0 tools: 1
        ");
        insta::assert_snapshot!(after.join("\n"), @r"
        0 r0 t0 user: Run the tests and fix what fails.
        1 r1 t0 assistant: Running the tests.
        2 r3 t0 tools: 1
        4 r4 t1 user: Skip the network tests.
        5 r5 t1 assistant: Skipping the network tests.
        6 r9 t1 tools: 2
        10 r10 t1 Interrupt
        11 r11 t2 user: Don't commit yet.
        12 r13 t2 tools: 1
        14 r14 t3 user: Show me the diff instead.
        15 r15 t3 assistant: The diff changes the test fil
        ");
    }

    /// The user went back and asked anew: the thread is the branch of its newest item.
    #[test]
    fn a_thread_is_the_branch_of_its_newest_item() {
        let [before, after] = read_twice("rewind", 7);
        insta::assert_snapshot!(before.join("\n"), @r"
        0 r0 t0 user: Add a load() function.
        1 r1 t0 assistant: Added `load()` in src/config.
        2 r2 t1 user: Rename it to read().
        3 r4 t1 tools: 1
        5 r5 t1 assistant: Renamed to `read()`.
        ");
        insta::assert_snapshot!(after.join("\n"), @r"
        0 r0 t0 user: Add a load() function.
        1 r1 t0 assistant: Added `load()` in src/config.
        6 r6 t1 user: Rename it to read_config() instead
        7 r8 t1 tools: 1
        9 r9 t1 assistant: Renamed to `read_config()`.
        ");
    }
}
