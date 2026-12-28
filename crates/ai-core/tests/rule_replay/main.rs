//! Repeats runs of `spec/rule/machine_replay.qnt` on the Rust rule book. At each look, which is
//! after every operation, it compares the book, the word list and what the operation told.
//!
//! A run that fails prints a seed. `QUINT_SEED=<seed>` in the environment has it again, and
//! `QUINT_VERBOSE=1` prints each step.
//!
//! Needs `quint` on the PATH.

mod spec;

use std::{collections::BTreeSet, fmt::Debug};

use ai_core::rule::{
    Answer, Pattern, Refusal, Rule, RuleBook, ToolCall, WordList, add_rule, answer_to, change_rule,
    remove_rule, rules_on, set_patterns,
};
use anyhow::ensure;
use quint_connect::{Config, Driver, Result, Step, quint_run, quint_test, switch};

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

#[quint_test(
    spec = "../../spec/rule/machine_replay.qnt",
    test = ".*Test",
    max_samples = 1
)]
fn the_fixed_runs_do_as_specified() -> impl Driver {
    Replay::new()
}

/// Other runs each time, of 20 operations. A look is a step too, and the first is at the empty
/// book.
#[quint_run(
    spec = "../../spec/rule/machine_replay.qnt",
    init = "begins",
    step = "anyStep",
    max_samples = 24,
    max_steps = 41
)]
fn any_sequence_of_operations_does_as_specified() -> impl Driver {
    Replay::new()
}
