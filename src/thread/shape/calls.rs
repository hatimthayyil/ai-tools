//! What the store does not record of subagents, found in what was said: the call that started one, and the
//! item of one that a report repeats.

use std::collections::{BTreeMap, HashMap};

use ai_core::thread_v1::Id;
use jiff::Timestamp;
use serde_json::Value;

use super::{
    id, item_id,
    stream::{At, Of, Stream},
};

use crate::{
    harness::Harness,
    thread::model::{Item, Kind},
};

/// The tool by which a subagent of Claude Code gives its report.
const HAND_BACK: &str = "SubagentHandback";

/// The tool by which Claude Code starts a subagent, and what its output puts before the id of the one.
const AGENT: &str = "Agent";
const AGENT_ID: &str = "agentId: ";

/// Lets go of the words of a tool call or of its output, unless this looks for a subagent in them.
pub fn let_go(item: &mut Item) {
    match &mut item.kind {
        Kind::ToolCall { name, input, .. } if name != HAND_BACK => *input = Value::Null,
        Kind::ToolResult { output, .. } if !output.contains(AGENT_ID) => *output = String::new(),
        _ => {}
    }
}

/// Finds the caller of each subagent that the store has none for: the call whose output names it, as
/// `ai app` does.
pub fn find_callers(streams: &mut [Stream]) {
    let mut callers: HashMap<(String, String), At> = HashMap::new();
    for (stream, of) in streams.iter().enumerate() {
        let mut calls: HashMap<&str, usize> = HashMap::new();
        for (i, said) in of.said.iter().enumerate() {
            match &said.item.kind {
                Kind::ToolCall { id, name, .. } if name == AGENT => {
                    calls.insert(id, i);
                }
                Kind::ToolResult { id, output, .. } => {
                    if let Some(&i) = calls.get(id.as_str())
                        && let Some(started) = started(output)
                        && started != of.name
                    {
                        let started = (of.harness.clone(), started.to_owned());
                        callers.entry(started).or_insert(At { stream, i });
                    }
                }
                _ => {}
            }
        }
    }
    for stream in streams {
        if let Of::Subagent { caller, .. } = &mut stream.of
            && caller.is_none()
        {
            let own = (stream.harness.clone(), stream.name.clone());
            *caller = callers.get(&own).copied();
        }
    }
}

/// The subagent that a call of [`AGENT`] started. Its id is on a line of its own, after the report if the
/// call waited for that, so the last such line is the one.
fn started(output: &str) -> Option<&str> {
    let id = output.lines().rev().find_map(|l| l.strip_prefix(AGENT_ID));
    id?.split_whitespace().next()
}

/// The words of a message, without what there is between them.
fn plain(words: &str) -> String {
    words.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The subagent that an item names as the one that its call started, if it is an output that names one.
pub fn names_started(item: &Item) -> Option<&str> {
    match &item.kind {
        Kind::ToolResult { output, .. } => started(output),
        _ => None,
    }
}

/// What the subagents said, to tell whose report a message is. Of the words it keeps the sums alone, as it is
/// kept with a thread for the reports that come later.
pub struct Reports {
    /// Each stream that is a subagent.
    subagents: Vec<Option<Sender>>,
    /// The items of each subagent, by its stream.
    said: BTreeMap<usize, Vec<Sent>>,
    /// The items that say some words.
    words: HashMap<Id, Vec<Sent>>,
    /// Those of them that hand a report back, each with the length of its words and their sum.
    hand_backs: Vec<(Sent, usize, Id)>,
}

/// What a report can say that it is from.
struct Sender {
    harness: String,
    kind: String,
    description: String,
    sidethread: Id,
}

/// An item of a subagent.
#[derive(Clone, Copy)]
pub struct Sent {
    pub stream: usize,
    pub id: Id,
    ts: Timestamp,
}

/// A message is a report, and nothing tells whose.
pub struct Unclear;

fn sum(words: &str) -> Id {
    id("words", &[words])
}

impl Reports {
    pub fn new(streams: &[Stream]) -> Reports {
        let sender = |stream: &Stream| match &stream.of {
            Of::Session => None,
            Of::Subagent {
                kind, description, ..
            } => Some(Sender {
                harness: stream.harness.clone(),
                kind: kind.clone(),
                description: description.clone(),
                sidethread: stream.sidethread_id(),
            }),
        };
        Reports {
            subagents: streams.iter().map(sender).collect(),
            said: BTreeMap::new(),
            words: HashMap::new(),
            hand_backs: Vec::new(),
        }
    }

    /// The sidethread that a stream is, if it is a subagent.
    pub fn sidethread(&self, stream: usize) -> Option<Id> {
        Some(self.subagents[stream].as_ref()?.sidethread)
    }

    /// `item` was said in `stream`, and may be a report's sender.
    pub fn said(&mut self, stream: usize, item: &Item) {
        if self.subagents[stream].is_none() {
            return;
        }
        let sent = Sent {
            stream,
            id: item_id(&item.id),
            ts: item.ts,
        };
        self.said.entry(stream).or_default().push(sent);
        let words = match &item.kind {
            Kind::Text(text) => plain(text),
            Kind::ToolCall { name, input, .. } if name == HAND_BACK => {
                let words = plain(input["message"].as_str().unwrap_or_default());
                if !words.is_empty() {
                    self.hand_backs.push((sent, words.len(), sum(&words)));
                }
                words
            }
            _ => return,
        };
        // One that says nothing would be taken for the sender of any report without words.
        if !words.is_empty() {
            self.words.entry(sum(&words)).or_default().push(sent);
        }
    }

    /// The item that sent `report`, which is in `stream`. None for a message that is not a subagent's. It
    /// is, of the items that subagents of the report's harness said before it, the first that is found:
    ///
    /// - the last one that says the same words, if one sidethread alone says them;
    /// - the last one of the sidethread that the report names by its description, if it is the only one;
    /// - the last one that hands back the words that the report ends with, after any others of the harness, if
    ///   it is of one sidethread alone, and of the description or type that the report names.
    pub fn sender(&self, stream: usize, report: &Item) -> Result<Option<Sent>, Unclear> {
        let Kind::Work { from, text } = &report.kind else {
            return Ok(None);
        };
        let words = match report.id.harness.parse::<Harness>() {
            Ok(harness) => plain(&harness.adapter().open(from, text).body),
            Err(_) => plain(text),
        };
        // A harness brings the reports of its own subagents alone, though another's can say the same words.
        let is_of_harness = |sender: &Sender| sender.harness == report.id.harness;
        let can_send = |sent: &Sent| {
            let sender = self.subagents[sent.stream].as_ref();
            sent.stream != stream && sent.ts <= report.ts && sender.is_some_and(is_of_harness)
        };
        let same = self.words.get(&sum(&words)).into_iter().flatten().copied();
        if let Some(sent) = only(same.filter(can_send)) {
            return Ok(Some(sent));
        }
        let sender = |stream: usize| self.subagents[stream].as_ref();
        let described = self.said.iter().filter(|(stream, _)| {
            sender(**stream).is_some_and(|sender| sender.description == *from)
        });
        let described = described.flat_map(|(_, said)| said).copied();
        if let Some(sent) = only(described.filter(can_send)) {
            return Ok(Some(sent));
        }
        let is_named = |sender: &Sender| sender.description == *from || sender.kind == *from;
        let ending = self.hand_backs.iter().filter(|(sent, length, handed)| {
            let end = words.len().checked_sub(*length);
            let parts = end.and_then(|end| words.split_at_checked(end));
            sender(sent.stream).is_some_and(is_named)
                && parts.is_some_and(|(before, end)| {
                    (before.is_empty() || before.ends_with(' ')) && sum(end) == *handed
                })
        });
        let ending = ending.map(|&(sent, ..)| sent);
        match only(ending.filter(can_send)) {
            Some(sent) => Ok(Some(sent)),
            None if (self.subagents.iter().flatten()).any(|s| is_of_harness(s) && is_named(s)) => {
                Err(Unclear)
            }
            None => Ok(None),
        }
    }
}

/// The last of some items, if all are of one stream.
fn only(items: impl Iterator<Item = Sent>) -> Option<Sent> {
    let items: Vec<Sent> = items.collect();
    let last = items.last().copied()?;
    let is_one = items.iter().all(|sent| sent.stream == last.stream);
    is_one.then_some(last)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::model::SourceId;

    fn item(harness: &str, entry: &str, kind: Kind) -> Item {
        Item {
            id: SourceId {
                harness: harness.into(),
                session: "s".into(),
                entry: entry.into(),
            },
            parent: None,
            ts: Timestamp::UNIX_EPOCH,
            kind,
            ends_turn: false,
        }
    }

    /// The reports of a session, the stream 0, and of a subagent of each of `harnesses`, all described as
    /// `description`.
    fn reports(harnesses: &[&str], description: &str) -> Reports {
        let subagent = |harness: &&str| {
            Some(Sender {
                harness: (*harness).into(),
                kind: String::new(),
                description: description.into(),
                sidethread: id("sidethread", &[harness]),
            })
        };
        Reports {
            subagents: [None]
                .into_iter()
                .chain(harnesses.iter().map(subagent))
                .collect(),
            said: BTreeMap::new(),
            words: HashMap::new(),
            hand_backs: Vec::new(),
        }
    }

    #[test]
    fn a_report_is_unclear_only_where_it_names_a_subagent_of_its_own_harness() {
        let reports = reports(&["claude"], "kiln");
        let report = |harness: &str| {
            let (from, text) = ("kiln".into(), "The kiln is cold.".into());
            reports.sender(0, &item(harness, "c", Kind::Work { from, text }))
        };
        assert!(matches!(report("claude"), Err(Unclear)));
        assert!(matches!(report("codex"), Ok(None)), "not a subagent's");
    }

    /// The store has no subagent of Codex's yet. The words of one are to be found once it has.
    #[test]
    fn a_report_in_an_envelope_is_of_the_subagent_that_said_its_words() {
        let mut reports = reports(&["claude", "codex"], "");
        let words = || Kind::Text("The kiln is cold.".into());
        reports.said(1, &item("claude", "a", words()));
        reports.said(2, &item("codex", "b", words()));
        let text = "Message Type: FINAL_ANSWER\nTask name: /root\nSender: /root/kiln\nPayload:\n\
                    The kiln is cold.";
        let report = Kind::Work {
            from: "/root/kiln".into(),
            text: text.into(),
        };
        let sent = reports.sender(0, &item("codex", "c", report));
        assert!(matches!(sent, Ok(Some(Sent { stream: 2, .. }))));
    }
}
