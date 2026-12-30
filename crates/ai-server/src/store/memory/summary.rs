//! Which summaries are to be written, and from what.

use std::collections::HashSet;

use anyhow::Result;

use super::{
    Memory, MemoryRecord, Source, Summary,
    tree::{Line, Node, Tree},
};
use crate::{
    api::{Level, Run, SummaryId, Writer},
    store::{Change, Store},
    summaries::{Task, Text},
};

/// A summary to write, and what goes into its record beside its text.
pub struct Due {
    /// The tree that it is for.
    pub tree: u64,
    pub task: Task,
    made_from: Vec<Source>,
}

/// How far a tree is written.
pub struct Progress {
    pub tree: u64,
    pub is_building: bool,
    pub levels: Vec<Level>,
    /// The runs whose summaries can be written now, those of the fewest notes first.
    pub due: Vec<Run>,
}

/// Which lines of a tree have a text that holds, by power and then by place.
pub struct State {
    /// The summary of the line, or what it was made from, is to be written again.
    stale: Vec<Vec<bool>>,
}

impl Memory {
    /// Works out which summaries of `tree` are out of date. A summary is if the user asked for another, or
    /// if one that it was made from has been replaced in the tree or is out of date itself. A line without
    /// a summary is if one of its halves is.
    ///
    /// Nothing about it is kept in the records, so another rule can take the place of this one.
    pub fn state(&self, tree: &Tree) -> State {
        let mut stale: Vec<Vec<bool>> = Vec::new();
        // The latest of the summaries that the text of each line is of.
        let mut latest: Vec<Vec<Option<usize>>> = Vec::new();
        for (power, lines) in tree.lines().iter().enumerate() {
            let state = |(at, line): (usize, &Line)| {
                let halves = match power {
                    0 => None,
                    _ => Some(Node { power, at }.halves()),
                };
                let halves = halves.iter().flatten();
                let mut are_stale = halves.clone().map(|half| stale[half.power][half.at]);
                let of_halves = halves
                    .map(|half| latest[half.power][half.at])
                    .max()
                    .flatten();
                let Some(summary) = line.summary else {
                    return (are_stale.any(|is_stale| is_stale), of_halves);
                };
                let is_outdated = match &self.summaries[summary].made_from {
                    Some(sources) => sources.iter().any(|&source| {
                        let node = self.summaries[source].node;
                        let holds = tree.line(node).and_then(|line| line.summary) == Some(source);
                        !holds || stale[node.power][node.at]
                    }),
                    // It is taken to be made from its halves, as they were then.
                    None => are_stale.any(|is_stale| is_stale) || of_halves > Some(summary),
                };
                (line.is_to_rewrite || is_outdated, Some(summary))
            };
            let (is_stale, its_latest) = lines.iter().enumerate().map(state).unzip();
            stale.push(is_stale);
            latest.push(its_latest);
        }
        State { stale }
    }

    pub fn progress(&self, number: u64) -> Option<Progress> {
        let tree = self.trees.get(&number)?;
        let state = self.state(tree);
        let is_written = |node: Node| {
            let has_text = tree.line(node).is_some_and(|line| line.text.is_some());
            has_text && !state.stale[node.power][node.at]
        };
        // One that is out of date is written again, also where the texts of its halves would now fit on a line.
        let due = tree.nodes().filter(|&(node, line)| {
            let is_wanted = line.summary.is_some() || line.text.is_none();
            is_wanted
                && !is_written(node)
                && (node.power == 0 || node.halves().into_iter().all(is_written))
        });
        let level = |(power, lines): (usize, &Vec<_>)| Level {
            lines: lines.len() as u64,
            written: (0..lines.len())
                .filter(|&at| is_written(Node { power, at }))
                .count() as u64,
        };
        Some(Progress {
            tree: number,
            is_building: self.building == Some(number),
            levels: tree.lines().iter().enumerate().map(level).collect(),
            due: due.map(|(node, _)| node.run()).collect(),
        })
    }

    /// How many summaries of a tree are out of date.
    pub fn stale_count(&self, tree: &Tree) -> u64 {
        let state = self.state(tree);
        let is_stale = |(node, line): &(Node, &Line)| {
            line.summary.is_some() && state.stale[node.power][node.at]
        };
        tree.nodes().filter(is_stale).count() as u64
    }

    /// What the writer of the summary of `run` in `tree` is shown: a note too long for a line; else the
    /// texts of the run's halves, with what those stand over, down to `levels` levels in all.
    fn due(&self, tree: u64, run: Run, levels: u32) -> Option<Due> {
        let lines = self.trees.get(&tree)?;
        let node = Node::of(run)?;
        lines.line(node)?;
        let mut shown = Shown {
            memory: self,
            tree: lines,
            made_from: Vec::new(),
            has: HashSet::new(),
        };
        let texts = match node.power {
            0 => {
                shown.add(Source::Note(self.notes[node.at].id));
                vec![Text {
                    text: self.notes[node.at].text.clone(),
                    from: Vec::new(),
                }]
            }
            _ => {
                let halves = node.halves().map(|half| shown.text(half, levels));
                halves.into_iter().collect::<Option<_>>()?
            }
        };
        Some(Due {
            tree,
            task: Task { run, texts },
            made_from: shown.made_from,
        })
    }
}

/// Gathers what a writer is shown.
struct Shown<'a> {
    memory: &'a Memory,
    tree: &'a Tree,
    made_from: Vec<Source>,
    has: HashSet<Source>,
}

impl Shown<'_> {
    /// The text of a line, with those that it stands over down to `levels` levels. `None` if it has none.
    fn text(&mut self, node: Node, levels: u32) -> Option<Text> {
        let text = self.tree.line(node)?.text.as_deref()?.to_owned();
        self.add_line(node);
        let from = match node.power > 0 && levels > 1 {
            true => {
                let halves = node.halves().map(|half| self.text(half, levels - 1));
                halves.into_iter().collect::<Option<_>>()?
            }
            false => Vec::new(),
        };
        Some(Text { text, from })
    }

    /// Adds what the text of a line is of: its summary, or its note, or those of its halves.
    fn add_line(&mut self, node: Node) {
        let summary = self.tree.line(node).and_then(|line| line.summary);
        match summary {
            Some(summary) => self.add(Source::Summary(self.memory.summaries[summary].id)),
            None if node.power == 0 => self.add(Source::Note(self.memory.notes[node.at].id)),
            None => node
                .halves()
                .into_iter()
                .for_each(|half| self.add_line(half)),
        }
    }

    fn add(&mut self, source: Source) {
        if self.has.insert(source) {
            self.made_from.push(source);
        }
    }
}

impl Store {
    /// How far the tree is written that new summaries go to: the one being built, else the current one.
    pub fn summaries(&self) -> Result<Progress> {
        self.read(|model| {
            let memory = &model.memory;
            let tree = memory.building.unwrap_or(memory.current);
            Ok(memory.progress(tree).expect("a memory has that tree"))
        })
    }

    /// The task to write the summary of `run` in `tree`, whose writer is shown `levels` levels beneath it.
    /// `None` if it cannot be written: the tree was dropped, or a text is missing.
    pub fn due_summary(&self, tree: u64, run: Run, levels: u32) -> Result<Option<Due>> {
        self.read(|model| Ok(model.memory.due(tree, run, levels)))
    }

    /// Records the text that `writer` wrote for `due`. It is refused if the tree has been dropped.
    pub fn add_summary(
        &self,
        due: Due,
        text: String,
        writer: Writer,
    ) -> Result<Result<(), String>> {
        self.change(|change: &mut Change| {
            let run = due.task.run;
            let tree = match change.model.memory.tree_id(due.tree) {
                Ok(tree) => tree,
                Err(why) => return Ok(Err(why)),
            };
            let Some(covers) = change.model.memory.covers(run) else {
                return Ok(Err(format!("there are no notes {run}")));
            };
            change.remember(MemoryRecord::Summary(Summary {
                id: SummaryId::new(),
                tree,
                covers,
                text,
                made_from: Some(due.made_from),
                writer,
                time: super::now()?,
                origin: None,
            }))
        })
    }
}
