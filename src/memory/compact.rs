//! What a model is asked for the memory's summaries.

use anyhow::Result;

use crate::{
    summariser::{Backend, Block, Spend, WORDS, Who, ruler, write_line},
    text::flat,
    tree::Coord,
};

pub const COMPACT: &str = include_str!("prompts/compact.txt");
/// What a call is told of the lines beneath its two texts.
const BENEATH: &str = "Below is what these two texts were made from, oldest first, with each text listed under the one it went into. Use it to check what the two texts mean, who decided each thing and whether it still stands, and to spell names as they were first written.";

/// What one compactor call builds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// One message, as `kind: text`.
    Compress(String),
    /// Two adjacent lines.
    Merge(SourceText, SourceText),
}

/// A line a call reads, with the lines it was made from, as deep as the call is shown them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceText {
    pub text: String,
    /// Oldest first; none where the call is shown no deeper, or at a note.
    pub from: Vec<SourceText>,
}

#[derive(Clone, Debug)]
pub struct Job {
    pub node: Coord,
    pub step: Step,
}

fn step_text(step: &Step) -> String {
    let scale = ruler(WORDS);
    match step {
        Step::Compress(m) => {
            format!(
                "{scale}Here is one long text in place of two. Shorten it into a summary in the same way, in at most {WORDS} words:\n{m}"
            )
        }
        Step::Merge(a, b) => format!(
            "{scale}Here are two texts, the earlier one first. Combine them into one summary, in at most {WORDS} words:\nEarlier: {}\nLater: {}{}",
            flat(&a.text),
            flat(&b.text),
            beneath(a, b)
        ),
    }
}

/// What two texts to combine were made from, each line indented under the one it went into;
/// nothing when neither is shown any deeper.
fn beneath(a: &SourceText, b: &SourceText) -> String {
    fn list(out: &mut String, from: &[SourceText], indent: usize) {
        for s in from {
            *out += &format!("\n{:indent$}- {}", "", flat(&s.text));
            list(out, &s.from, indent + 2);
        }
    }
    let mut out = String::new();
    for (name, s) in [("earlier", a), ("later", b)] {
        if !s.from.is_empty() {
            out += &format!("\n\nThe {name} text was made from:");
            list(&mut out, &s.from, 0);
        }
    }
    match out.is_empty() {
        true => out,
        false => format!("\n\n{BENEATH}{out}"),
    }
}

/// The user message of a call: the step alone, with no ids (the model would copy them).
pub fn message(job: &Job) -> Vec<Block> {
    vec![Block::new(step_text(&job.step))]
}

/// Builds one node with [`write_line`], adding what its requests took to `spent`. Returns who
/// wrote it, and the line.
pub fn summarize(backend: &dyn Backend, job: &Job, spent: &mut Spend) -> Result<(Who, String)> {
    write_line(backend, COMPACT, &message(job), WORDS, &job.node, spent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::summariser::SCALE;

    #[test]
    fn steps_carry_no_ids_and_no_context() {
        let alone = |text: &str| SourceText {
            text: text.into(),
            from: Vec::new(),
        };
        let job = Job {
            node: Coord::new(1, 0),
            step: Step::Merge(alone("user: hi"), alone("ai: a\nb")),
        };
        let m = message(&job);
        assert_eq!(m.len(), 1, "the step alone: no context");
        assert!(m[0].text.starts_with(&format!(
            "This is how long 50 words is. The text is filler and means nothing:\n{SCALE}\n\n"
        )));
        assert!(
            m[0].text.ends_with(
                "Here are two texts, the earlier one first. Combine them into one summary, in at most 50 words:\nEarlier: user: hi\nLater: ai: a b"
            )
        );
        let c = step_text(&Step::Compress("tool: x\ny".into()));
        assert!(c.ends_with(
            "Here is one long text in place of two. Shorten it into a summary in the same way, in at most 50 words:\ntool: x\ny"
        ));
        assert!(!c.contains("bytes"));
    }
}
