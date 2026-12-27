//! A rule, and the book that holds the rules.
//!
//! The Rust of `spec/rule/`. This file is `rule.qnt`, and each file beneath it has the name of the
//! specification's file that it follows. Each type and function has its definition from there.
//!
//! An operation that is refused gives the reason and leaves the book as it was.

mod hook;
mod rule_book;
mod word_list;

use std::collections::BTreeMap;

pub use self::{
    hook::{Answer, Kind, Shown, answer_to, kind_of},
    rule_book::{Refusal, add_rule, change_rule, remove_rule, rules_on},
    word_list::{Pattern, ToolCall, WordList, acts_of, set_patterns},
};

/// How binding a rule is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hukm {
    Wajib,
    Mandub,
    Mubah,
    Makruh,
    Haram,
}

/// What to show an agent that is about to do something. In shart, mani and hikma, "" means none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    /// What the agent is about to do, such as "commit". It triggers the rule.
    pub act: String,
    pub hukm: Hukm,
    /// The rule in plain words, shown to the agent.
    pub says: String,
    /// A condition that must hold.
    pub shart: String,
    /// Something that stops the rule.
    pub mani: String,
    /// The reason.
    pub hikma: String,
}

/// Rules by name, so that no two have the same one.
pub type RuleBook = BTreeMap<String, Rule>;

/// Whether a rule can be in a book under this name.
pub fn is_valid(name: &str, given: &Rule) -> bool {
    !name.is_empty() && !given.act.is_empty() && !given.says.is_empty()
}
