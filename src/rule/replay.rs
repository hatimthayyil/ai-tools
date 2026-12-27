//! Repeats runs of `spec/rule/machine_replay.qnt` on the Rust rule book. At each look, which is
//! after every operation, it compares the book, the word list and what the operation told.
//!
//! A run that fails prints a seed. `QUINT_SEED=<seed>` in the environment has it again, and
//! `QUINT_VERBOSE=1` prints each step.
//!
//! Needs `quint` on the PATH.

use std::{collections::BTreeSet, fmt::Debug};

use anyhow::ensure;
use quint_connect::{Config, Driver, Result, Step, quint_run, quint_test, switch};

use super::logic::{
    Answer, Pattern, Refusal, Rule, RuleBook, ToolCall, WordList, add_rule, answer_to, change_rule,
    remove_rule, rules_on, set_patterns,
};

/// What an operation tells the one who asked for it.
#[derive(Debug, PartialEq)]
enum Outcome {
    Done,
    Added(RuleBook),
    NotDone(Refusal),
    Answered { call: ToolCall, answer: Answer },
}

struct Replay {
    book: RuleBook,
    word_list: WordList,
    outcome: Outcome,
}

impl Replay {
    fn new() -> Self {
        Self {
            book: RuleBook::new(),
            word_list: WordList::new(),
            outcome: Outcome::Done,
        }
    }
}

/// What is told of an operation on the book: `told`, or why it was refused.
fn outcome_of(result: std::result::Result<(), Refusal>, told: Outcome) -> Outcome {
    match result {
        Ok(()) => told,
        Err(why) => Outcome::NotDone(why),
    }
}

fn compare<T: Debug + PartialEq>(what: &str, rust: &T, spec: &T) -> Result {
    ensure!(
        rust == spec,
        "{what} is {rust:#?}\nin Rust, and in the specification {spec:#?}"
    );
    Ok(())
}

impl Driver for Replay {
    /// All of it is compared in the step that looks.
    type State = ();

    fn config() -> Config {
        Config {
            state: &[],
            nondet: &["lastAction"],
        }
    }

    #[expect(non_snake_case)] // `wordList` is the specification's name.
    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            Begun => *self = Replay::new(),
            AddRule(name: String, added: spec::Rule) => {
                let added = Rule::from(added);
                let others = rules_on(&self.book, &added.act);
                let result = add_rule(&mut self.book, &name, added);
                self.outcome = outcome_of(result, Outcome::Added(others));
            },
            ChangeRule(name: String, changed: spec::Rule) => {
                let result = change_rule(&mut self.book, &name, changed.into());
                self.outcome = outcome_of(result, Outcome::Done);
            },
            RemoveRule(name: String) => {
                let result = remove_rule(&mut self.book, &name);
                self.outcome = outcome_of(result, Outcome::Done);
            },
            SetPatterns(act: String, patterns: BTreeSet<Pattern>) => {
                set_patterns(&mut self.word_list, &act, patterns);
                self.outcome = Outcome::Done;
            },
            AskHook(call: ToolCall) => {
                let answer = answer_to(&self.book, &self.word_list, &call);
                self.outcome = Outcome::Answered { call, answer };
            },
            // `switch!` passes over a field that is not named here, so a new variable of the machine
            // that `Look` carries is compared only once it is added.
            Look(book: spec::RuleBook, wordList: WordList, outcome: spec::Outcome) => {
                compare("the book", &self.book, &spec::book(book))?;
                compare("the word list", &self.word_list, &wordList)?;
                compare("the outcome", &self.outcome, &outcome.into())?;
            },
        })
    }
}

/// The specification's types, as Quint writes their values, and what each is in Rust. A value of
/// one of these types with a field that the type here does not name fails the test. That does not
/// hold of the fields of an action itself.
mod spec {
    use std::collections::BTreeMap;

    use serde::Deserialize;

    use crate::rule::logic::{self, ToolCall};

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

    impl From<Hukm> for logic::Hukm {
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

    impl From<Rule> for logic::Rule {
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

    pub fn book(book: RuleBook) -> logic::RuleBook {
        book.into_iter()
            .map(|(name, rule)| (name, rule.into()))
            .collect()
    }

    impl From<Refusal> for logic::Refusal {
        fn from(refusal: Refusal) -> Self {
            match refusal {
                Refusal::RuleIsInvalid => Self::RuleIsInvalid,
                Refusal::NameIsTaken => Self::NameIsTaken,
                Refusal::NameIsAbsent => Self::NameIsAbsent,
            }
        }
    }

    impl From<Kind> for logic::Kind {
        fn from(kind: Kind) -> Self {
            match kind {
                Kind::Warning => Self::Warning,
                Kind::Reminder => Self::Reminder,
                Kind::Note => Self::Note,
            }
        }
    }

    impl From<Shown> for logic::Shown {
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
}

#[quint_test(
    spec = "spec/rule/machine_replay.qnt",
    test = ".*Test",
    max_samples = 1
)]
fn the_fixed_runs_do_as_specified() -> impl Driver {
    Replay::new()
}

/// Other runs each time, of 20 operations. A look is a step too, and the first is at the empty
/// book.
#[quint_run(
    spec = "spec/rule/machine_replay.qnt",
    init = "begins",
    step = "anyStep",
    max_samples = 24,
    max_steps = 41
)]
fn any_sequence_of_operations_does_as_specified() -> impl Driver {
    Replay::new()
}
