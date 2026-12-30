//! The lines of a tree: the text that shows each run of notes, and the summary that it is of.

use std::sync::Arc;

use crate::api::{LINE_LENGTH, Run};

/// The place of a line in a tree. It shows as many notes as two to the power, and is the `at`-th that does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Node {
    pub power: usize,
    pub at: usize,
}

impl Node {
    /// The line that shows `run`, if a line can.
    pub fn of(run: Run) -> Option<Node> {
        let is_line = run.count.is_power_of_two() && run.first.is_multiple_of(run.count);
        is_line.then_some(Node {
            power: run.count.checked_ilog2()? as usize,
            at: usize::try_from(run.first / run.count).ok()?,
        })
    }

    pub fn run(self) -> Run {
        Run {
            first: (self.at as u64) << self.power,
            count: 1 << self.power,
        }
    }

    /// The numbers of the first note that it shows, and of the last.
    pub fn ends(self) -> (usize, usize) {
        let first = self.at << self.power;
        (first, first + (1 << self.power) - 1)
    }

    /// The lines that show its two halves; not for a single note.
    pub fn halves(self) -> [Node; 2] {
        [0, 1].map(|half| Node {
            power: self.power - 1,
            at: self.at * 2 + half,
        })
    }

    fn over(self) -> Node {
        Node {
            power: self.power + 1,
            at: self.at / 2,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub text: Option<Arc<str>>,
    /// The place of its summary among those of the memory. A line without one has the text of its note, or
    /// those of its halves, if they fit.
    pub summary: Option<usize>,
    /// Whether the user asked for the summary to be written again since it was written.
    pub is_to_rewrite: bool,
}

/// By power, then by place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tree(Vec<Vec<Line>>);

impl Tree {
    /// Adds the lines that end with a new note, whose text is `text` where it fits on a line.
    pub fn add_note(&mut self, text: Option<Arc<str>>) {
        let mut line = Line {
            text,
            ..Line::default()
        };
        for power in 0.. {
            if self.0.len() == power {
                self.0.push(Vec::new());
            }
            let lines = &mut self.0[power];
            lines.push(line);
            if !lines.len().is_multiple_of(2) {
                return;
            }
            line = Line {
                text: joined(&lines[lines.len() - 2..]),
                ..Line::default()
            };
        }
    }

    pub fn line(&self, node: Node) -> Option<&Line> {
        self.0.get(node.power)?.get(node.at)
    }

    pub fn lines(&self) -> &[Vec<Line>] {
        &self.0
    }

    /// Every line with its place, those of the fewest notes first.
    pub fn nodes(&self) -> impl Iterator<Item = (Node, &Line)> {
        let of = |(power, lines): (usize, &'_ Vec<Line>)| (power, lines.len());
        let sizes: Vec<_> = self.0.iter().enumerate().map(of).collect();
        let nodes = sizes
            .into_iter()
            .flat_map(|(power, count)| (0..count).map(move |at| Node { power, at }));
        nodes.map(|node| (node, &self.0[node.power][node.at]))
    }

    /// Gives the line at `node`, which is there, the summary `summary` of the text `text`.
    pub fn summarise(&mut self, node: Node, summary: usize, text: Arc<str>) {
        self.0[node.power][node.at] = Line {
            text: Some(text),
            summary: Some(summary),
            is_to_rewrite: false,
        };
        // The lines over it that have no summary of their own are of its text.
        let mut below = node;
        while let over = below.over()
            && self.line(over).is_some_and(|line| line.summary.is_none())
        {
            let first = below.at & !1;
            let text = joined(&self.0[below.power][first..first + 2]);
            self.0[over.power][over.at].text = text;
            below = over;
        }
    }

    /// Marks the summary of the line at `node`, if it has one, as to be written again.
    pub fn rewrite(&mut self, node: Node) {
        let line = self.0.get_mut(node.power);
        if let Some(line) = line.and_then(|lines| lines.get_mut(node.at)) {
            line.is_to_rewrite = line.summary.is_some();
        }
    }
}

/// The texts of two lines as one, if both have one and it fits.
fn joined(halves: &[Line]) -> Option<Arc<str>> {
    let [first, second] = halves else {
        return None;
    };
    fitting(format!(
        "{} {}",
        first.text.as_deref()?,
        second.text.as_deref()?
    ))
}

pub fn fitting(text: String) -> Option<Arc<str>> {
    (text.chars().count() <= LINE_LENGTH).then(|| text.into())
}
