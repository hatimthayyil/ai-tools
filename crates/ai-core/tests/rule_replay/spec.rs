//! The specification's types, as Quint writes their values, and what each is in Rust. A value of
//! one of these types with a field that the type here does not name fails the test. That does not
//! hold of the fields of an action itself.

use std::collections::BTreeMap;

use ai_core::rule::{self, ToolCall};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(tag = "tag", content = "value", deny_unknown_fields)]
enum Hukm {
    Wajib,
    Mandub,
    Mubah,
    Makruh,
    Haram,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    act: String,
    hukm: Hukm,
    says: String,
    shart: String,
    mani: String,
    hikma: String,
}

pub type RuleBook = BTreeMap<String, Rule>;

#[derive(Deserialize)]
#[serde(tag = "tag", content = "value", deny_unknown_fields)]
pub enum Refusal {
    RuleIsInvalid,
    NameIsTaken,
    NameIsAbsent,
}

#[derive(Deserialize)]
#[serde(tag = "tag", content = "value", deny_unknown_fields)]
enum Kind {
    Warning,
    Reminder,
    Note,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shown {
    kind: Kind,
    shown: Rule,
}

#[derive(Deserialize)]
#[serde(tag = "tag", content = "value", deny_unknown_fields)]
pub enum Outcome {
    Done,
    Added(RuleBook),
    NotDone(Refusal),
    Answered {
        call: ToolCall,
        answer: BTreeMap<String, Shown>,
    },
}

impl From<Hukm> for rule::Hukm {
    fn from(hukm: Hukm) -> Self {
        match hukm {
            Hukm::Wajib => Self::Wajib,
            Hukm::Mandub => Self::Mandub,
            Hukm::Mubah => Self::Mubah,
            Hukm::Makruh => Self::Makruh,
            Hukm::Haram => Self::Haram,
        }
    }
}

impl From<Rule> for rule::Rule {
    fn from(rule: Rule) -> Self {
        Self {
            act: rule.act,
            hukm: rule.hukm.into(),
            says: rule.says,
            shart: rule.shart,
            mani: rule.mani,
            hikma: rule.hikma,
        }
    }
}

pub fn book(book: RuleBook) -> rule::RuleBook {
    book.into_iter()
        .map(|(name, rule)| (name, rule.into()))
        .collect()
}

impl From<Refusal> for rule::Refusal {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::RuleIsInvalid => Self::RuleIsInvalid,
            Refusal::NameIsTaken => Self::NameIsTaken,
            Refusal::NameIsAbsent => Self::NameIsAbsent,
        }
    }
}

impl From<Kind> for rule::Kind {
    fn from(kind: Kind) -> Self {
        match kind {
            Kind::Warning => Self::Warning,
            Kind::Reminder => Self::Reminder,
            Kind::Note => Self::Note,
        }
    }
}

impl From<Shown> for rule::Shown {
    fn from(shown: Shown) -> Self {
        Self {
            kind: shown.kind.into(),
            shown: shown.shown.into(),
        }
    }
}

impl From<Outcome> for super::Outcome {
    fn from(outcome: Outcome) -> Self {
        match outcome {
            Outcome::Done => Self::Done,
            Outcome::Added(others) => Self::Added(book(others)),
            Outcome::NotDone(why) => Self::NotDone(why.into()),
            Outcome::Answered { call, answer } => Self::Answered {
                call,
                answer: answer
                    .into_iter()
                    .map(|(name, shown)| (name, shown.into()))
                    .collect(),
            },
        }
    }
}
