//! The hook: which rules an agent is shown when it is about to make a tool call.

use std::collections::BTreeMap;

use super::{Hukm, Rule, RuleBook, ToolCall, WordList, acts_of};

/// How a rule is put to the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Warning,
    Reminder,
    Note,
}

/// A rule that the hook shows, with its kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub kind: Kind,
    pub shown: Rule,
}

/// The rules that the hook shows, by name, each with its kind.
pub type Answer = BTreeMap<String, Shown>;

/// The kind that each hukm gives. Mubah has none, and such a rule is not shown.
pub fn kind_of(hukm: Hukm) -> Option<Kind> {
    match hukm {
        Hukm::Haram => Some(Kind::Warning),
        Hukm::Wajib => Some(Kind::Reminder),
        Hukm::Makruh | Hukm::Mandub => Some(Kind::Note),
        Hukm::Mubah => None,
    }
}

/// The hook's answer for a tool call: every rule in the book whose act the call is recognised as,
/// and whose hukm has a kind.
pub fn answer_to(book: &RuleBook, list: &WordList, call: &ToolCall) -> Answer {
    let acts = acts_of(list, call);
    book.iter()
        .filter(|(_, rule)| acts.contains(&rule.act))
        .filter_map(|(name, rule)| {
            let kind = kind_of(rule.hukm)?;
            let shown = rule.clone();
            Some((name.clone(), Shown { kind, shown }))
        })
        .collect()
}
