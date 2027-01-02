//! A thread's blocks, made of its items as `ai`'s server tells them: what the core holds of them, and
//! beside it what each of them says.

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock},
};

use ai_server::api::{self, Says, ToldItem};
use app_core::{Block, BlockId, Kind, Turn};
use maud::Html;

use super::page;
use crate::thread::Marker;

/// What a block says, and its HTML once that was made.
#[derive(Debug)]
pub struct Piece {
    pub text: Text,
    /// What could not be told of it, as the harness's reader notes that.
    pub notes: Vec<String>,
    /// How many items it has.
    items: u64,
    html: OnceLock<Html>,
}

/// A message is never split.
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
    /// The run of tool calls and results between two other blocks, with what is unknown among them. It can
    /// hold no call: a marker can stand between a call and its result.
    Tools {
        calls: usize,
        unknown: usize,
        has_output: bool,
    },
    Marker(Marker),
}

pub type Pieces = HashMap<BlockId, Arc<Piece>>;

impl Piece {
    fn new(text: Text, notes: &[String]) -> Piece {
        Piece {
            text,
            notes: notes.to_vec(),
            items: 1,
            html: OnceLock::new(),
        }
    }

    pub fn html(&self) -> &Html {
        self.html.get_or_init(|| page::block(self))
    }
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

    /// What an item says that is a block of its own; `None` for one that is of a run.
    fn alone(says: &Says) -> Option<Text> {
        Some(match says {
            Says::User { text } => Text::User(text.clone()),
            Says::Agent { from, text, notice } => Text::Agent {
                from: from.clone(),
                notice: notice.clone(),
                text: text.clone(),
            },
            Says::Assistant { text } => Text::Assistant(text.clone()),
            Says::Marker(marker) => Text::Marker(match marker {
                api::Marker::Compaction => Marker::Compaction,
                api::Marker::Summary => Marker::Summary,
                api::Marker::Interrupt => Marker::Interrupt,
                api::Marker::Failed { error, .. } => Marker::Failed(error.clone()),
            }),
            Says::ToolCall { .. } | Says::ToolResult { .. } | Says::Unknown => return None,
        })
    }
}

/// The blocks of `items`, which follow each other, each with the turn that it is in.
///
/// A block's id is that of its first item, and its revision is how many items it has. An item does not
/// change until all are `forgotten` once more, and a run only grows, so these say what a block covers. A piece
/// of `known` that is the same still stays; there is none from before the items were forgotten.
pub fn of<'a>(
    items: impl IntoIterator<Item = (Turn, &'a ToldItem)>,
    known: &Pieces,
    forgotten: u64,
) -> (Vec<Block>, Pieces) {
    let revision = |piece: &Piece| (forgotten << 32) + piece.items;
    let mut blocks: Vec<Block> = Vec::new();
    let mut pieces: Vec<Arc<Piece>> = Vec::new();
    for (turn, item) in items {
        let run = |calls: &mut usize, unknown: &mut usize, has_output: &mut bool| match item.says {
            Says::ToolCall { .. } => *calls += 1,
            Says::ToolResult { .. } => *has_output = true,
            _ => *unknown += 1,
        };
        let id = BlockId(item.id.to_string());
        let piece = match Text::alone(&item.says) {
            Some(text) => match known.get(&id) {
                Some(piece) => piece.clone(),
                None => Arc::new(Piece::new(text, &item.notes)),
            },
            None => {
                if let (Some(block), Some(last)) = (blocks.last_mut(), pieces.last_mut())
                    && block.turn.number == turn.number
                    && let Some(piece) = Arc::get_mut(last)
                    && let Text::Tools {
                        calls,
                        unknown,
                        has_output,
                    } = &mut piece.text
                {
                    run(calls, unknown, has_output);
                    piece.notes.extend_from_slice(&item.notes);
                    piece.items += 1;
                    block.revision = revision(piece);
                    continue;
                }
                let (mut calls, mut unknown, mut has_output) = (0, 0, false);
                run(&mut calls, &mut unknown, &mut has_output);
                let text = Text::Tools {
                    calls,
                    unknown,
                    has_output,
                };
                Arc::new(Piece::new(text, &item.notes))
            }
        };
        blocks.push(Block {
            id,
            revision: revision(&piece),
            kind: piece.text.kind(),
            turn,
        });
        pieces.push(piece);
    }
    let pieces = blocks.iter().zip(pieces).map(|(block, piece)| {
        let same = known.get(&block.id).filter(|k| k.items == piece.items);
        (block.id.clone(), same.cloned().unwrap_or(piece))
    });
    let pieces = pieces.collect();
    (blocks, pieces)
}

/// Whether the thread that ends with `items`, newest first, ends in the middle of work: it goes on after a
/// message and after a tool call, and is done after the assistant's words and after a failed run, unless the
/// turn goes on after that. What cannot be told and a compaction say nothing of it, so what stands before them
/// does.
pub fn is_working<'a>(items: impl IntoIterator<Item = &'a ToldItem>) -> bool {
    let says = items.into_iter().find_map(|item| match &item.says {
        Says::User { .. } | Says::Agent { .. } => Some(true),
        Says::ToolCall { .. } | Says::ToolResult { .. } => Some(true),
        Says::Assistant { .. } => Some(false),
        Says::Marker(api::Marker::Interrupt) => Some(false),
        Says::Marker(api::Marker::Failed { goes_on, .. }) => Some(*goes_on),
        Says::Marker(api::Marker::Compaction | api::Marker::Summary) | Says::Unknown => None,
    });
    says.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn item(nth: u64, says: Value, notes: Value) -> ToldItem {
        let id = format!("item_{nth:026}");
        let item = json!({
            "id": id, "harness": "claude", "time": null, "says": says, "notes": notes, "content": "",
        });
        serde_json::from_value(item).unwrap()
    }

    /// A line for each block: the number of its first item, its revision, its turn and what it says.
    fn lines(blocks: &[Block], pieces: &Pieces) -> Vec<String> {
        let line = |b: &Block| {
            let number: u64 = b.id.0.strip_prefix("item_").unwrap().parse().unwrap();
            let piece = &pieces[&b.id];
            assert_eq!(piece.text.kind(), b.kind);
            format!(
                "{number} r{} t{} {:?} {:?}",
                b.revision, b.turn.number, piece.text, piece.notes
            )
        };
        blocks.iter().map(line).collect()
    }

    /// A run of tool calls is one block, which keeps its id as it grows, with what is unknown among them. A
    /// marker is a block too.
    #[test]
    fn tool_calls_between_two_messages_are_one_block() {
        let call = json!({"kind": "tool-call", "call": "c", "name": "Bash", "input": {}});
        let result = json!({"kind": "tool-result", "call": "c", "output": "", "has_failed": null});
        let said = |kind: &str| json!({"kind": kind, "text": "Dry."});
        let items = [
            (0, said("user"), json!([])),
            (0, call.clone(), json!([])),
            (0, json!({"kind": "unknown"}), json!(["a shelf"])),
            (0, result.clone(), json!(["a picture"])),
            (0, call, json!([])),
            (
                0,
                json!({"kind": "marker", "marker": "interrupt"}),
                json!([]),
            ),
            (0, result, json!([])),
            (1, said("user"), json!([])),
            (1, said("assistant"), json!([])),
        ];
        let items: Vec<(Turn, ToldItem)> = (0..)
            .zip(items)
            .map(|(nth, (number, says, notes))| {
                (Turn { number, time: None }, item(nth, says, notes))
            })
            .collect();
        let of = |upto: usize, known: &Pieces| {
            of(
                items[..upto].iter().map(|(turn, item)| (*turn, item)),
                known,
                0,
            )
        };
        let (blocks, begun) = of(3, &Pieces::new());
        insta::assert_snapshot!(lines(&blocks, &begun).join("\n"), @r#"
        0 r1 t0 User("Dry.") []
        1 r2 t0 Tools { calls: 1, unknown: 1, has_output: false } ["a shelf"]
        "#);
        let (blocks, pieces) = of(items.len(), &begun);
        insta::assert_snapshot!(lines(&blocks, &pieces).join("\n"), @r#"
        0 r1 t0 User("Dry.") []
        1 r4 t0 Tools { calls: 2, unknown: 1, has_output: true } ["a shelf", "a picture"]
        5 r1 t0 Marker(Interrupt) []
        6 r1 t0 Tools { calls: 0, unknown: 0, has_output: true } []
        7 r1 t1 User("Dry.") []
        8 r1 t1 Assistant("Dry.") []
        "#);
        let first = &blocks[0].id;
        assert!(
            Arc::ptr_eq(&begun[first], &pieces[first]),
            "it is made once"
        );
    }

    #[test]
    fn a_thread_is_at_work_until_the_assistant_has_spoken_or_is_stopped() {
        let says = |kind: &str| match kind {
            "call" => json!({"kind": "tool-call", "call": "c", "name": "Bash", "input": {}}),
            "interrupt" | "compaction" => json!({"kind": "marker", "marker": kind}),
            "unknown" => json!({"kind": "unknown"}),
            "failed" | "failed in passing" => json!({
                "kind": "marker", "marker": "failed", "error": "", "goes_on": kind != "failed",
            }),
            _ => json!({"kind": kind, "text": ""}),
        };
        for (kinds, expected) in [
            (&["user"][..], true),
            (&["user", "assistant"], false),
            (&["user", "assistant", "call"], true),
            (&["user", "call", "interrupt"], false),
            (&["user", "call", "failed"], false),
            (&["user", "call", "failed in passing"], true),
            (&["user", "call", "failed in passing", "assistant"], false),
            (&["user", "assistant", "unknown", "compaction"], false),
            (&["user", "call", "unknown"], true),
            (&["unknown"], false),
            (&[], false),
        ] {
            let items: Vec<ToldItem> = (0..)
                .zip(kinds)
                .map(|(nth, kind)| item(nth, says(kind), json!([])))
                .collect();
            assert_eq!(is_working(items.iter().rev()), expected, "{kinds:?}");
        }
    }
}
