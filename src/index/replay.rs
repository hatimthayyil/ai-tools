//! Repeats the sequences of `spec/index_replay.qnt` on a store, and compares each answer of its
//! index with the one that the specification gives, whole.
//!
//! The memory and a thread are each a [`Store`], tested beside their `index` command. Notes are
//! added to them as `ai` does, and an answer is what the command would tell. In place of the
//! score, the minimum, the limit and the joining of forms the index is given those of the
//! specification's example, whose numbers are small. Which words are near each other, and how a
//! long note is cut, is the code's own. The first step checks the example's tables against it.
//!
//! Needs `quint` on the PATH.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use anyhow::ensure;
use quint_connect::{Config, Driver, Result, Step, switch};
use serde::Deserialize;

use crate::{
    index::{self, Asked, Index, Measures, Near, Note, near, words::words},
    tree::Coord,
};

/// A store that notes are added to and that an index is made of.
pub(crate) trait Store {
    /// An empty one.
    fn new() -> Self;

    /// Adds a note of `pieces`, each a text of a line. One that is not counted has none.
    fn add(&mut self, pieces: &[String]) -> Result<()>;

    /// Reads the notes, for [`Store::answer`] to answer from.
    fn read(&mut self) -> Result<()>;

    /// The id of the notes of `s`, as a user types it.
    fn id(s: Span) -> String;

    /// What the index that `example` makes of the notes read says to `asked`, or `None` if they
    /// don't have the notes of an id.
    fn answer(&self, asked: &Asked, example: &Example) -> Result<Option<index::Answer>>;
}

/// The specification's types, as it writes them.
type Word = String;
type Key = i64;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub(crate) struct Span {
    pub first: usize,
    pub count: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Argument {
    Id(Span),
    Text(BTreeSet<Word>),
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Link {
    shared: usize,
    of_part: usize,
    in_all: usize,
    of_store: usize,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    read: Reading,
    of_store: usize,
    store_notes: usize,
    said: Said,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "tag", content = "value")]
#[expect(clippy::enum_variant_names)] // These are the specification's names.
enum Reading {
    AsWord(BTreeSet<Word>),
    AsSpan(Span),
    AsNeither,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Said {
    Words(Listing),
    NotOneWord(usize),
    NoSuchSpan(usize),
    NoWordsThere,
    NotWritten(Suggestions),
    InOneNote(usize),
    IsWholeStore,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listing {
    of_part: usize,
    part_notes: usize,
    shown: Vec<Entry>,
    more: usize,
    weak: usize,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    word: Key,
    forms: Vec<Word>,
    shared: usize,
    in_all: usize,
    in_notes: usize,
    in_all_notes: usize,
}

#[derive(Debug, PartialEq, Deserialize)]
struct Suggestions {
    suggested: Vec<Suggestion>,
    more: usize,
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Suggestion {
    word: Key,
    form: Word,
    in_notes: usize,
}

impl Answer {
    /// The code's answer in the specification's terms. A key is no part of the code's answer, so
    /// each is looked up in `key_of`. What the code tells beside it is left out: whether a search
    /// finds a word that is not written.
    fn of(answer: index::Answer, key_of: &BTreeMap<Word, Key>) -> Answer {
        let index::Answer {
            read,
            of_store,
            store_notes,
            said,
        } = answer;
        let entry = |e: index::Entry| Entry {
            word: key_of[&e.forms[0]],
            forms: e.forms,
            shared: e.shared,
            in_all: e.in_all,
            in_notes: e.in_notes,
            in_all_notes: e.in_all_notes,
        };
        let suggestion = |s: index::Suggestion| Suggestion {
            word: key_of[&s.form],
            form: s.form,
            in_notes: s.in_notes,
        };
        Answer {
            read: match read {
                index::Reading::Word(forms) => Reading::AsWord(forms.into_iter().collect()),
                index::Reading::Span(notes) => Reading::AsSpan(Span {
                    first: notes.start,
                    count: notes.len(),
                }),
                index::Reading::Neither => Reading::AsNeither,
            },
            of_store,
            store_notes,
            said: match said {
                index::Said::Words(l) => Said::Words(Listing {
                    of_part: l.of_part,
                    part_notes: l.part_notes,
                    shown: l.shown.into_iter().map(entry).collect(),
                    more: l.more,
                    weak: l.weak,
                }),
                index::Said::NotOneWord(n) => Said::NotOneWord(n),
                index::Said::NoSuchSpan(n) => Said::NoSuchSpan(n),
                index::Said::NoWordsThere => Said::NoWordsThere,
                index::Said::NotWritten(l) => Said::NotWritten(Suggestions {
                    suggested: l.suggested.into_iter().map(suggestion).collect(),
                    more: l.more,
                }),
                index::Said::InOneNote(n) => Said::InOneNote(n),
                index::Said::WholeStore => Said::IsWholeStore,
            },
        }
    }
}

/// The values that the index uses in place of its own.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Values {
    scores: BTreeMap<Link, u64>,
    minimum: u64,
    limit: u64,
    /// Whether the index joins the forms of a word by its own rule.
    own_joins: bool,
}

/// What makes an index as the specification's example has it.
#[derive(Default)]
pub(crate) struct Example {
    values: Values,
    /// The key of each word, in the notes that were read.
    keys: BTreeMap<Word, Key>,
}

impl Example {
    /// The index of `notes`.
    pub(crate) fn index<'a>(&self, notes: Vec<Note<'a>>) -> Index<'a> {
        let (keys, scores) = (self.keys.clone(), self.values.scores.clone());
        let index = match self.values.own_joins {
            true => Index::new(notes, HashSet::new()),
            false => Index::joined(notes, |_| Box::new(move |w| keys[w].to_string())),
        };
        index.measured(Measures {
            score: Box::new(move |shared, of_part, in_all, of_store| {
                scores[&Link {
                    shared,
                    of_part,
                    in_all,
                    of_store,
                }]
            }),
            minimum: self.values.minimum,
        })
    }
}

/// A run of a sequence on a store `S`.
pub(crate) struct Replay<S> {
    /// The name of the sequence.
    name: String,
    store: S,
    example: Example,
    /// What was added so far, for an error to show.
    notes: Vec<Vec<BTreeSet<String>>>,
    asked: Argument,
}

impl<S: Store> Replay<S> {
    pub(crate) fn new() -> Self {
        Replay {
            name: String::new(),
            store: S::new(),
            example: Example::default(),
            notes: Vec::new(),
            asked: Argument::Text(BTreeSet::new()),
        }
    }

    /// The store's answer, by the values of the example.
    fn answer(&self) -> Result<Option<Answer>> {
        let asked = Asked {
            what: match &self.asked {
                Argument::Id(s) => S::id(*s),
                Argument::Text(words) => join(words),
            },
            max: self.example.values.limit,
        };
        let answer = self.store.answer(&asked, &self.example)?;
        Ok(answer.map(|a| Answer::of(a, &self.example.keys)))
    }

    /// An error if the store doesn't answer as the specification does.
    fn compare(&self, spec: &Answer) -> Result<()> {
        let answer = self.answer()?;
        let same = match &answer {
            Some(a) => a == spec,
            // A thread refuses an id before it asks the index.
            None => matches!(spec.said, Said::NoSuchSpan(_)),
        };
        ensure!(
            same,
            "In the sequence '{}', the store was asked {:?}.\nIts notes: {:?}\n\
             The specification says: {spec:#?}\nThe index says: {answer:#?}",
            self.name,
            self.asked,
            self.notes
        );
        Ok(())
    }
}

/// `strings` as one line of text, which starts with a capital.
fn join(strings: &BTreeSet<String>) -> String {
    let text = strings
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" ");
    let mut cs = text.chars();
    match cs.next() {
        Some(c) => c.to_uppercase().chain(cs).collect(),
        None => text,
    }
}

/// What the example's strings are to each other.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tables {
    alphabet: Vec<Word>,
    ids: BTreeMap<String, Span>,
    inside: BTreeSet<(Word, Word)>,
    changes: BTreeMap<(Word, Word), usize>,
}

impl Tables {
    /// An error if the code reads the example's strings otherwise than the tables have them: the
    /// words, in the order of the alphabet; the ids, which are no words; whether a word is inside
    /// another; and how a word is near another that is typed. No two of the example differ in marks
    /// alone, which the specification leaves out.
    fn check(&self) -> Result<()> {
        ensure!(
            self.alphabet.is_sorted(),
            "{:?} is not sorted.",
            self.alphabet
        );
        for (id, &span) in &self.ids {
            ensure!(words(id).is_empty(), "{id} is a word.");
            let read = Coord::parse(id).map(|(first, n)| (first as usize, n as usize));
            ensure!(
                read == Some((span.first, span.count)),
                "{id} is not {span:?}."
            );
        }
        for typed in &self.alphabet {
            ensure!(words(typed) == [&**typed], "{typed} is not one word.");
            for w in self.alphabet.iter().filter(|w| *w != typed) {
                let contains = self.inside.contains(&(w.clone(), typed.clone()));
                ensure!(w.contains(typed) == contains, "Is {typed} inside {w}?");
                let how = match self.changes.get(&(typed.clone(), w.clone())) {
                    Some(1) => Some(Near::OneChange),
                    _ if contains => Some(Near::Contains),
                    Some(_) => Some(Near::TwoChanges),
                    None => None,
                };
                let found = near(typed, w);
                ensure!(found == how, "{w} is {found:?} to {typed}, not {how:?}.");
            }
        }
        Ok(())
    }
}

impl<S: Store> Driver for Replay<S> {
    /// An answer is compared in the step that gives it, so that the error can say what was asked.
    type State = ();

    fn config() -> Config {
        Config {
            state: &[],
            nondet: &["lastAction"],
        }
    }

    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            Begun(name: String, values: Values, tables: Tables) => {
                tables.check()?;
                *self = Replay::new();
                self.name = name;
                self.example.values = values;
            },
            Added(note: Vec<BTreeSet<String>>) => {
                self.store.add(&note.iter().map(join).collect::<Vec<_>>())?;
                self.notes.push(note);
            },
            Started(asked: Argument) => self.asked = asked,
            HasRead(keys: BTreeMap<Word, Key>) => {
                self.example.keys = keys;
                self.store.read()?;
            },
            Replied(answer: Answer) => self.compare(&answer)?,
            Over => {},
        })
    }
}
