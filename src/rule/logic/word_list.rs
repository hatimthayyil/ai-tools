//! The word list: how a tool call is recognised as one or more acts.

use std::collections::{BTreeMap, BTreeSet};

/// What identifies an act in a tool call, such as "git commit". Here it is only a name. How it
/// matches the text of a call is not decided here.
pub type Pattern = String;

/// Acts, each with the patterns that identify it. A pattern may identify several acts.
pub type WordList = BTreeMap<String, BTreeSet<Pattern>>;

/// The patterns that match a tool call. Nothing else about it matters here.
pub type ToolCall = BTreeSet<Pattern>;

/// Set the patterns of an act: puts these in the place of those that it has, if any. With no
/// patterns, the act is taken out of the list.
pub fn set_patterns(list: &mut WordList, act: &str, patterns: BTreeSet<Pattern>) {
    if patterns.is_empty() {
        list.remove(act);
    } else {
        list.insert(act.to_owned(), patterns);
    }
}

/// The acts that a tool call is recognised as: those with at least one pattern that matches it.
pub fn acts_of(list: &WordList, call: &ToolCall) -> BTreeSet<String> {
    list.iter()
        .filter(|(_, patterns)| !patterns.is_disjoint(call))
        .map(|(act, _)| act.clone())
        .collect()
}
