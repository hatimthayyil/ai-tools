//! What the store does not record of subagents, found in what was said: the call that started one, and the
//! item of one that a report repeats.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::stream::{At, Of, Stream};
use serde_json::Value;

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

/// What the subagents said, to tell whose report a message is.
pub struct Reports<'s> {
    streams: &'s [Stream],
    /// What a report can say that it is from: the description of a subagent, or its type.
    from: HashSet<&'s str>,
    /// The items of each subagent, by its stream.
    said: BTreeMap<usize, Vec<At>>,
    /// The items that say some words.
    words: HashMap<String, Vec<At>>,
    /// Those of them that hand a report back, each with its words.
    hand_backs: Vec<(At, String)>,
}

/// A message is a report, and nothing tells whose.
pub struct Unclear;

impl<'s> Reports<'s> {
    pub fn new(streams: &'s [Stream]) -> Reports<'s> {
        Reports {
            streams,
            from: streams.iter().flat_map(names).collect(),
            said: BTreeMap::new(),
            words: HashMap::new(),
            hand_backs: Vec::new(),
        }
    }

    /// The item at `at` was said, and may be a report's sender.
    pub fn said(&mut self, at: At) {
        let stream = &self.streams[at.stream];
        if matches!(stream.of, Of::Session) {
            return;
        }
        self.said.entry(at.stream).or_default().push(at);
        let words = match &stream.said[at.i].item.kind {
            Kind::Text(text) => plain(text),
            Kind::ToolCall { name, input, .. } if name == HAND_BACK => {
                let words = plain(input["message"].as_str().unwrap_or_default());
                if !words.is_empty() {
                    self.hand_backs.push((at, words.clone()));
                }
                words
            }
            _ => return,
        };
        // One that says nothing would be taken for the sender of any report without words.
        if !words.is_empty() {
            self.words.entry(words).or_default().push(at);
        }
    }

    /// The item that sent the report at `at`. None for a message that is not a subagent's. It is, of the
    /// items that were said before the report, the first that is found:
    ///
    /// - the last one that says the same words, if one sidethread alone says them;
    /// - the last one of the sidethread that the report names by its description, if it is the only one;
    /// - the last one that hands back the words that the report ends with, after any others of the harness, if
    ///   it is of one sidethread alone, and of the description or type that the report names.
    pub fn sender(&self, at: At) -> Result<Option<At>, Unclear> {
        let report = &self.streams[at.stream].said[at.i].item;
        let Kind::Work { from, text } = &report.kind else {
            return Ok(None);
        };
        let words = match report.id.harness.parse::<Harness>() {
            Ok(harness) => plain(&harness.adapter().open(text).body),
            Err(_) => plain(text),
        };
        let can_send = |sender: &At| {
            let ts = self.streams[sender.stream].said[sender.i].item.ts;
            sender.stream != at.stream && ts <= report.ts
        };
        let same = self.words.get(&words).into_iter().flatten().copied();
        if let Some(sender) = only(same.filter(can_send)) {
            return Ok(Some(sender));
        }
        let described = self.said.iter().filter(|(stream, _)| {
            matches!(&self.streams[**stream].of, Of::Subagent { description, .. } if description == from)
        });
        let described = described.flat_map(|(_, said)| said).copied();
        if let Some(sender) = only(described.filter(can_send)) {
            return Ok(Some(sender));
        }
        let ending = self.hand_backs.iter().filter(|(sender, handed)| {
            let mut names = names(&self.streams[sender.stream]);
            let before = words.strip_suffix(handed.as_str());
            let is_end = before.is_some_and(|before| before.is_empty() || before.ends_with(' '));
            names.any(|name| name == from) && is_end
        });
        let ending = ending.map(|&(sender, _)| sender);
        match only(ending.filter(can_send)) {
            Some(sender) => Ok(Some(sender)),
            None if self.from.contains(from.as_str()) => Err(Unclear),
            None => Ok(None),
        }
    }
}

/// What a report calls a subagent by. A session has no such name.
fn names(stream: &Stream) -> impl Iterator<Item = &str> {
    let names = match &stream.of {
        Of::Session => None,
        Of::Subagent {
            kind, description, ..
        } => Some([kind.as_str(), description.as_str()]),
    };
    names.into_iter().flatten()
}

/// The last of some items, if all are of one stream.
fn only(items: impl Iterator<Item = At>) -> Option<At> {
    let items: Vec<At> = items.collect();
    let last = items.last().copied()?;
    let is_one = items.iter().all(|at| at.stream == last.stream);
    is_one.then_some(last)
}
