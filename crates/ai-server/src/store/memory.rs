//! The user's memory as the records say it: its notes, its summaries, and the trees of lines that show
//! both.

mod record;
mod summary;
mod tree;

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use anyhow::Result;
use jiff::{Timestamp, tz::TimeZone};

pub use self::{record::MemoryRecord, summary::Due};
use self::{
    record::{Covers, DropTree, NewTree, Note, Rewrite, Source, Summary, UseTree, What},
    tree::{Node, Tree, fitting},
};
use super::{Change, Store, model::Model, record::Record};
use crate::api::{
    self, AnyId, NewNote, NoteId, Outline, Run, SummaryId, TreeChange, TreeId, Trees,
};

#[derive(Debug, PartialEq)]
pub struct Memory {
    /// By number.
    notes: Vec<Note>,
    /// The number of a note is how many records of notes come before its own. This is the one place that
    /// gives it.
    ///
    /// It rests on all records having one order, which they have while a device begins to add only after
    /// the one before it has ended. Once devices sync, a note's number is to be given when the note is
    /// confirmed, as the counts of a thread are.
    numbers: HashMap<NoteId, usize>,
    /// Of every tree, in the order of their records.
    summaries: Vec<Written>,
    places: HashMap<SummaryId, usize>,
    /// By number, without those that were dropped. The first is there before it has a record.
    trees: BTreeMap<u64, Tree>,
    /// The ids of all, the dropped ones too, in the order of their records. A tree's number is its place
    /// here, from 1.
    tree_ids: Vec<TreeId>,
    current: u64,
    building: Option<u64>,
}

/// A summary, with places instead of ids.
#[derive(Debug, PartialEq)]
struct Written {
    id: SummaryId,
    writer: api::Writer,
    time: Timestamp,
    /// The line that it is of, whichever its tree.
    node: Node,
    /// The summaries that it was made from. A note never changes, so those are left out.
    made_from: Vec<usize>,
}

impl Default for Memory {
    fn default() -> Memory {
        Memory {
            notes: Vec::new(),
            numbers: HashMap::new(),
            summaries: Vec::new(),
            places: HashMap::new(),
            trees: BTreeMap::from([(1, Tree::default())]),
            current: 1,
            building: None,
            tree_ids: Vec::new(),
        }
    }
}

impl Memory {
    /// Takes in what a record says. Refused, it changes nothing and says why.
    pub fn take_in(&mut self, record: MemoryRecord) -> Result<(), String> {
        match record {
            MemoryRecord::Note(note) => self.add_note(note),
            MemoryRecord::Summary(summary) => self.add_summary(summary)?,
            MemoryRecord::NewTree(NewTree { id, copy_of }) => {
                if self.building.is_some() || copy_of.is_none() != self.tree_ids.is_empty() {
                    return Err(format!("the tree {id} cannot be made now"));
                }
                if let Some(other) = copy_of {
                    let copy = self.tree(self.tree_number(other)?)?.clone();
                    let number = self.tree_ids.len() as u64 + 1;
                    self.trees.insert(number, copy);
                    self.building = Some(number);
                }
                self.tree_ids.push(id);
            }
            MemoryRecord::UseTree(UseTree { tree }) => {
                let tree = self.tree_number(tree)?;
                self.tree(tree)?;
                self.current = tree;
                self.building = self.building.filter(|building| *building != tree);
            }
            MemoryRecord::DropTree(DropTree { tree }) => {
                let tree = self.tree_number(tree)?;
                self.tree(tree)?;
                if tree == self.current {
                    return Err(format!(
                        "tree {tree} is current: make another tree current before dropping it"
                    ));
                }
                self.trees.remove(&tree);
                self.building = self.building.filter(|building| *building != tree);
            }
            MemoryRecord::Rewrite(Rewrite { tree, what }) => {
                self.rewrite(self.tree_number(tree)?, what)?;
            }
        }
        Ok(())
    }

    fn add_note(&mut self, note: Note) {
        let text = fitting(on_one_line(&note.text));
        for tree in self.trees.values_mut() {
            tree.add_note(text.clone());
        }
        self.numbers.insert(note.id, self.notes.len());
        self.notes.push(note);
    }

    fn add_summary(&mut self, summary: Summary) -> Result<(), String> {
        let number = self.tree_number(summary.tree)?;
        self.tree(number)?;
        let (first, last) = self.ends(summary.covers)?;
        let node = Node::of(Run {
            first: first as u64,
            count: (last + 1).saturating_sub(first) as u64,
        });
        let node = node.ok_or("no line shows the notes that the summary covers")?;
        let mut made_from = Vec::new();
        for source in summary.made_from {
            match source {
                Source::Note(note) => {
                    self.number(note)?;
                }
                Source::Summary(id) => {
                    let source = self.place(id)?;
                    // Whether it is out of date is worked out from those that cover fewer.
                    if self.summaries[source].node.power >= node.power {
                        return Err(format!("the summary {id} covers too much to be a source"));
                    }
                    made_from.push(source);
                }
            }
        }
        let place = self.summaries.len();
        self.places.insert(summary.id, place);
        self.summaries.push(Written {
            id: summary.id,
            writer: summary.writer,
            time: summary.time,
            node,
            made_from,
        });
        let tree = self.trees.get_mut(&number).expect("it was seen");
        tree.summarise(node, place, on_one_line(&summary.text).into());
        Ok(())
    }

    fn rewrite(&mut self, number: u64, what: What) -> Result<(), String> {
        self.tree(number)?;
        let nodes: Vec<Node> = match what {
            What::Summary(id) => vec![self.summaries[self.place(id)?].node],
            What::Over(covers) => {
                let (first, last) = self.ends(covers)?;
                let covers = |&node: &Node| {
                    let ends = node.ends();
                    ends.0 <= last && first <= ends.1
                };
                let nodes = self.tree(number)?.nodes().map(|(node, _)| node);
                nodes.filter(covers).collect()
            }
        };
        let tree = self.trees.get_mut(&number).expect("it was seen");
        nodes.into_iter().for_each(|node| tree.rewrite(node));
        Ok(())
    }

    fn tree(&self, number: u64) -> Result<&Tree, String> {
        let tree = self.trees.get(&number);
        tree.ok_or_else(|| format!("no tree {number}"))
    }

    fn tree_number(&self, id: TreeId) -> Result<u64, String> {
        let place = self.tree_ids.iter().position(|its| *its == id);
        let place = place.ok_or_else(|| format!("there is no tree {id}"))?;
        Ok(place as u64 + 1)
    }

    /// The id of the tree with this number. Every one has an id once there is a note.
    fn tree_id(&self, number: u64) -> Result<TreeId, String> {
        self.tree(number)?;
        let id = self.tree_ids.get(number as usize - 1).copied();
        id.ok_or_else(|| "the memory has no notes yet".to_owned())
    }

    fn number(&self, id: NoteId) -> Result<usize, String> {
        let number = self.numbers.get(&id).copied();
        number.ok_or_else(|| format!("there is no note {id}"))
    }

    fn place(&self, id: SummaryId) -> Result<usize, String> {
        let place = self.places.get(&id).copied();
        place.ok_or_else(|| format!("there is no summary {id}"))
    }

    fn ends(&self, covers: Covers) -> Result<(usize, usize), String> {
        Ok((self.number(covers.first)?, self.number(covers.last)?))
    }

    /// The ids of the first and last note of `run`, if it is one and all of it is there.
    fn covers(&self, run: Run) -> Option<Covers> {
        let last = run.first.checked_add(run.count.checked_sub(1)?)?;
        let id = |number: u64| Some(self.notes.get(usize::try_from(number).ok()?)?.id);
        Some(Covers {
            first: id(run.first)?,
            last: id(last)?,
        })
    }

    fn outline(&self, number: Option<u64>) -> Option<Outline> {
        let number = number.unwrap_or(self.current);
        let nodes = self.trees.get(&number)?.nodes();
        let unwritten = nodes.filter(|(_, line)| line.text.is_none());
        Some(Outline {
            notes: self.notes.len() as u64,
            tree: number,
            unwritten: unwritten.map(|(node, _)| node.run()).collect(),
        })
    }

    fn trees(&self) -> Trees {
        let tree = |(&number, tree): (&u64, &Tree)| api::Tree {
            number,
            stale: self.stale_count(tree),
            due: self.progress(number).map_or(0, |its| its.due.len() as u64),
        };
        Trees {
            current: self.current,
            building: self.building,
            trees: self.trees.iter().map(tree).collect(),
        }
    }
}

fn on_one_line(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

impl MemoryRecord {
    /// The id of what it makes, if that has one.
    pub fn makes(&self) -> Option<AnyId> {
        match self {
            MemoryRecord::Note(note) => Some(note.id.into()),
            MemoryRecord::Summary(summary) => Some(summary.id.into()),
            MemoryRecord::NewTree(new) => Some(new.id.into()),
            _ => None,
        }
    }
}

impl Change<'_> {
    /// Takes in and records what `record` says. Refused, it does neither and says why.
    fn remember(&mut self, record: MemoryRecord) -> Result<Result<(), String>> {
        let at = self.next()?;
        if let Err(why) = self.model.remember(record.clone(), at) {
            return Ok(Err(why));
        }
        self.writer.add(&Record::Memory(record))?;
        Ok(Ok(()))
    }

    /// The tree being built. If there is none, a copy of the current one becomes it.
    fn building(&mut self) -> Result<TreeId> {
        let memory = &self.model.memory;
        let id = |tree| memory.tree_id(tree).map_err(anyhow::Error::msg);
        if let Some(tree) = memory.building {
            return id(tree);
        }
        self.new_tree(Some(id(memory.current)?))
    }

    fn new_tree(&mut self, copy_of: Option<TreeId>) -> Result<TreeId> {
        let id = TreeId::new();
        let made = self.remember(MemoryRecord::NewTree(NewTree { id, copy_of }))?;
        made.map_err(anyhow::Error::msg)?;
        Ok(id)
    }

    fn tree(&mut self, asked: TreeChange) -> Result<Result<(), String>> {
        let memory = &self.model.memory;
        let record = match asked {
            TreeChange::Use(tree) | TreeChange::Drop(tree) => {
                let tree = match memory.tree_id(tree) {
                    Ok(tree) => tree,
                    Err(why) => return Ok(Err(why)),
                };
                match asked {
                    TreeChange::Use(_) => MemoryRecord::UseTree(UseTree { tree }),
                    _ => MemoryRecord::DropTree(DropTree { tree }),
                }
            }
            TreeChange::RewriteOver(run) => {
                let Some(covers) = memory.covers(run) else {
                    return Ok(Err(format!("the memory does not have all the notes {run}")));
                };
                let (tree, what) = (self.building()?, What::Over(covers));
                MemoryRecord::Rewrite(Rewrite { tree, what })
            }
            TreeChange::RewriteSummary(run) => {
                let tree = &memory.trees[&memory.building.unwrap_or(memory.current)];
                let line = Node::of(run).and_then(|node| tree.line(node));
                let Some(line) = line else {
                    return Ok(Err(format!("no line {run}")));
                };
                let Some(summary) = line.summary else {
                    return Ok(Err(match line.text {
                        Some(_) => format!("{run} has no summary: what it covers fits on one line"),
                        None => {
                            format!("summary {run} is not built yet: run `ai memory build` first")
                        }
                    }));
                };
                let what = What::Summary(memory.summaries[summary].id);
                let tree = self.building()?;
                MemoryRecord::Rewrite(Rewrite { tree, what })
            }
        };
        self.remember(record)
    }
}

impl Store {
    /// Adds notes to the memory, all of them or, where one is refused, none, and tells their numbers. One
    /// that is there already, sent again by a client, keeps its number.
    pub fn add_notes(&self, new: Vec<NewNote>) -> Result<Result<Vec<u64>, String>> {
        self.change(|change| {
            let mut now = now()?;
            let memory = &change.model.memory;
            let mut last = memory.notes.last().map(|note| note.time);
            let mut next = memory.notes.len();
            let (mut adding, mut numbers) = (Vec::new(), Vec::new());
            for new in new {
                if let Some(&number) = memory.numbers.get(&new.id) {
                    if !is_same(&memory.notes[number], &new) {
                        return Ok(Err(format!("the note {} is there, and is another", new.id)));
                    }
                    numbers.push(number as u64);
                    continue;
                }
                if new.text.trim().is_empty() {
                    return Ok(Err("a note needs a text".to_owned()));
                }
                // A clock that was set back gives no time before that of the last note.
                now = last.map_or(now, |last| now.max(last));
                let time = new.time.unwrap_or(now);
                if let Some(last) = last.filter(|last| time < *last) {
                    return Ok(Err(format!(
                        "a message of {} cannot follow one of {} (UTC): the log is in time order",
                        shown(time),
                        shown(last)
                    )));
                }
                last = Some(time);
                numbers.push(next as u64);
                next += 1;
                adding.push(Note {
                    id: new.id,
                    time,
                    text: new.text,
                    writer: new.writer,
                    place: new.place,
                });
            }
            if !adding.is_empty() && change.model.memory.tree_ids.is_empty() {
                change.new_tree(None)?;
            }
            for note in adding {
                let added = change.remember(MemoryRecord::Note(note))?;
                added.map_err(anyhow::Error::msg)?;
            }
            Ok(Ok(numbers))
        })
    }

    /// The outline of the memory in the tree of this number, or in the current one; `None` if there is no
    /// such tree.
    pub fn memory(&self, tree: Option<u64>) -> Result<Option<Outline>> {
        self.read(|model| Ok(model.memory.outline(tree)))
    }

    pub fn trees(&self) -> Result<Trees> {
        self.read(|model| Ok(model.memory.trees()))
    }

    pub fn change_tree(&self, asked: TreeChange) -> Result<Result<Trees, String>> {
        self.change(|change| {
            let changed = change.tree(asked)?;
            Ok(changed.map(|()| change.model.memory.trees()))
        })
    }

    /// The notes of `run` that are there, or every note.
    pub fn notes(&self, run: Option<Run>) -> Result<Vec<api::Note>> {
        self.read(|model| {
            let end = model.memory.notes.len();
            let place = |number: u64| usize::try_from(number).map_or(end, |number| number.min(end));
            let (first, end) = match run {
                Some(run) => (place(run.first), place(run.first.saturating_add(run.count))),
                None => (0, end),
            };
            let notes = model.memory.notes[first..end].iter().zip(first..);
            Ok(notes
                .map(|(note, number)| told(model, note, number))
                .collect())
        })
    }

    /// The line of each of `runs` in a tree, or in the current one; `None` for a run that has none. `None`
    /// for all if there is no such tree.
    pub fn lines(&self, tree: Option<u64>, runs: &[Run]) -> Result<Option<Vec<Option<api::Line>>>> {
        self.read(|model| {
            let memory = &model.memory;
            let tree = memory.trees.get(&tree.unwrap_or(memory.current));
            Ok(tree.map(|tree| runs.iter().map(|run| line(model, tree, *run)).collect()))
        })
    }
}

/// The time to give to something that is recorded now: to the millisecond, as the times of records are.
fn now() -> Result<Timestamp> {
    Ok(Timestamp::from_millisecond(
        Timestamp::now().as_millisecond(),
    )?)
}

/// Whether `new` says what `note` does. A client that left the time to the server does so again.
fn is_same(note: &Note, new: &NewNote) -> bool {
    note.text == new.text
        && note.writer == new.writer
        && note.place == new.place
        && new.time.is_none_or(|time| time == note.time)
}

/// The device that added the note or summary with this id.
fn device(model: &Model, id: impl Into<AnyId>) -> String {
    let (device, _) = model.record_of(id).expect("a record made it");
    device.to_owned()
}

fn told(model: &Model, note: &Note, number: usize) -> api::Note {
    api::Note {
        number: number as u64,
        text: note.text.clone(),
        writer: note.writer.clone(),
        place: note.place.clone(),
        time: note.time,
        device: device(model, note.id),
    }
}

fn line(model: &Model, tree: &Tree, run: Run) -> Option<api::Line> {
    let node = Node::of(run)?;
    let line = tree.line(node)?;
    let (first, last) = node.ends();
    let written = |summary: usize| {
        let summary = &model.memory.summaries[summary];
        api::Written {
            writer: summary.writer.clone(),
            time: summary.time,
            device: device(model, summary.id),
        }
    };
    Some(api::Line {
        text: line.text.as_ref().map(|text: &Arc<str>| text.to_string()),
        summary: line.summary.map(written),
        first_time: model.memory.notes[first].time,
        last_time: model.memory.notes[last].time,
    })
}

fn shown(time: Timestamp) -> impl std::fmt::Display {
    time.to_zoned(TimeZone::UTC).strftime("%Y-%m-%d %H:%M")
}
