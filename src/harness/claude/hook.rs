//! Claude Code's side of `ai thread hook claude`. The ai plugin runs it with the JSON of Claude
//! Code's hook on stdin, as the plugin's handler got it, and reads the answer back. The plugin
//! is ai's own, so the input and the answer are ai's to define; they keep Claude Code's names.
//!
//! The input, one JSON object, its other fields ignored:
//!
//! - `hook_event_name`: `SessionStart`, `Stop` (a turn's end), `SessionEnd`, or `Fold`, the
//!   plugin's own event, which `/fold` sends for the thread's view and the instructions for
//!   its handoff;
//! - `session_id`;
//! - `transcript_path`, when the plugin knows it; ai finds it from the id otherwise;
//! - `source`, for `SessionStart`: `startup`, `clear`, `resume`, `compact` or `fork`, which
//!   Claude Code says of every copy of a session: one made with `/branch`, `/fork` or
//!   `--fork-session`, and the one a session moved to the background goes on in;
//! - `previous_session_id`, for `SessionStart`: the session this one goes on from, as after a
//!   `/clear`, a fold's or the user's own: the plugin tells it, as Claude Code does not.
//!
//! The answer, nothing when it has nothing to say, else one JSON object:
//!
//! - `systemMessage`: what failed, for the user;
//! - `hookSpecificOutput.hookEventName`: the input's;
//! - `hookSpecificOutput.additionalContext`: the thread's view, for the model;
//! - `hookSpecificOutput.instructions`: ai's own: the instructions for a fold's handoff, for the
//!   model ([`Answer::instructions`]). For `Fold`, always: `/fold` leaves them to the model as
//!   the command's context;
//! - `hookSpecificOutput.thread`: ai's own: the thread the session is attached to after the
//!   event, absent when it is attached to none;
//! - `hookSpecificOutput.told`: ai's own: lines for the user beside what failed, such as a
//!   warning that an earlier commit of `~/ai` failed, absent when there are none. The plugin
//!   logs them.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// The instructions for a fold's handoff: how the user asked for it, where their direction is, and
/// where the work goes on once it is written; then what to write, in which parts, how to cite it,
/// and how to aim it at a direction.
pub const INSTRUCTIONS: &str = include_str!("prompts/fold.txt");

/// An event of a session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The session's id.
    pub session: String,
    /// Its transcript, when the hook names it.
    pub transcript: Option<PathBuf>,
    pub kind: Kind,
}

/// What happened to the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// It started, as `how` says. `after` is the session before it in the same window, when the
    /// hook tells it: this one goes on from that one.
    Start { how: Began, after: Option<String> },
    /// A turn of it ended.
    TurnEnd,
    /// It ended.
    End,
    /// A fold of it asks for its thread's view and the instructions for its handoff.
    Fold,
}

/// How a session started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Began {
    /// New, at Claude Code's start.
    New,
    /// New, in a window whose session was cleared.
    Cleared,
    /// Resumed.
    Resumed,
    /// Anew after a compaction.
    Compacted,
    /// New, as a fork: a session that starts from a copy of another's turns, or of some of them.
    /// It is one of its own beside the other, unless the end of the other's transcript says that
    /// it went on in this one ([`crate::harness::Adapter::went_on_in`]).
    Forked,
}

/// What ai answers an event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// The thread the session is attached to, after the event; `None` when it is attached to
    /// none, and when ai failed.
    pub thread: Option<String>,
    /// Text for the model: the thread's view.
    pub context: Option<String>,
    /// Text for the model: the instructions for a fold's handoff ([`INSTRUCTIONS`]). In an answer
    /// to a fold ([`Kind::Fold`]): always, attached or not, failed or not. In any other answer:
    /// absent.
    pub instructions: Option<String>,
    /// Lines for the user beside what failed, each once: warnings, such as that an earlier
    /// commit of `~/ai` failed or that a file a thread read is gone, which a command other than
    /// `ai thread hook` prints on stderr ([`crate::tell`]).
    pub told: Vec<String>,
    /// What failed, for the user: a line, and for some failures, such as a view's build whose
    /// lines failed, a line for each part that failed after it. The rest of the answer is what
    /// ai did all the same: a commit ai could not ask for leaves the thread and the view.
    pub failed: Option<String>,
}

impl Answer {
    /// The answer to an event of a session attached to no thread, or one ai did nothing for.
    pub fn none() -> Answer {
        Answer::default()
    }

    /// The answer to an event of a session attached to `thread`.
    pub fn attached(thread: String) -> Answer {
        Answer {
            thread: Some(thread),
            ..Answer::default()
        }
    }

    /// The answer to an event ai failed at, `failed` saying how.
    pub fn failed(failed: String) -> Answer {
        Answer {
            failed: Some(failed),
            ..Answer::default()
        }
    }
}

/// Claude Code's hook input, as far as ai reads it.
#[derive(Deserialize)]
struct Input {
    hook_event_name: String,
    session_id: String,
    transcript_path: Option<String>,
    source: Option<String>,
    previous_session_id: Option<String>,
}

/// The event `input` tells of: the JSON the hook gives on stdin. An error when it is not one, or
/// lacks a field ai needs.
pub fn event(input: &[u8]) -> Result<Event> {
    let i: Input = serde_json::from_slice(input)
        .context("Cannot read the hook's input as Claude Code's hook JSON.")?;
    let kind = match i.hook_event_name.as_str() {
        "SessionStart" => {
            let how = match i.source.as_deref() {
                Some("startup") => Began::New,
                Some("clear") => Began::Cleared,
                Some("resume") => Began::Resumed,
                Some("compact") => Began::Compacted,
                Some("fork") => Began::Forked,
                Some(other) => bail!("'{other}' is not a source of SessionStart ai knows."),
                None => bail!("The hook's SessionStart input has no source."),
            };
            let after = i.previous_session_id.filter(|s| !s.is_empty());
            Kind::Start { how, after }
        }
        "Stop" => Kind::TurnEnd,
        "SessionEnd" => Kind::End,
        "Fold" => Kind::Fold,
        other => bail!("'{other}' is not a hook event ai answers for Claude Code."),
    };
    if i.session_id.is_empty() {
        bail!("The hook's input names no session: its session_id is empty.");
    }
    Ok(Event {
        session: i.session_id,
        transcript: i
            .transcript_path
            .filter(|p| !p.is_empty())
            .map(PathBuf::from),
        kind,
    })
}

/// `answer` to `event` in the hook's output format, lines told to the user included; empty when it
/// has nothing to say.
pub fn output(event: &Event, answer: &Answer) -> Result<String> {
    let mut specific = Map::new();
    if let Some(context) = &answer.context {
        specific.insert("additionalContext".into(), json!(context));
    }
    if let Some(instructions) = &answer.instructions {
        specific.insert("instructions".into(), json!(instructions));
    }
    if let Some(thread) = &answer.thread {
        specific.insert("thread".into(), json!(thread));
    }
    if !answer.told.is_empty() {
        specific.insert("told".into(), json!(answer.told));
    }
    let mut out = Map::new();
    if let Some(failed) = &answer.failed {
        out.insert("systemMessage".into(), json!(failed));
    }
    if !specific.is_empty() {
        specific.insert("hookEventName".into(), json!(name(&event.kind)));
        out.insert("hookSpecificOutput".into(), Value::Object(specific));
    }
    if out.is_empty() {
        return Ok(String::new());
    }
    Ok(format!("{}\n", Value::Object(out)))
}

/// The name Claude Code's hooks, and the plugin's own `Fold`, give an event of `kind`.
fn name(kind: &Kind) -> &'static str {
    match kind {
        Kind::Start { .. } => "SessionStart",
        Kind::TurnEnd => "Stop",
        Kind::End => "SessionEnd",
        Kind::Fold => "Fold",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(input: &str) -> Result<Event> {
        super::event(input.as_bytes())
    }

    #[test]
    fn each_event_is_read_with_its_session_and_transcript() {
        let start = event(
            r#"{"hook_event_name":"SessionStart","session_id":"s-1","transcript_path":"/t/s-1.jsonl","source":"startup","cwd":"/r"}"#,
        )
        .unwrap();
        assert_eq!(
            start,
            Event {
                session: "s-1".into(),
                transcript: Some("/t/s-1.jsonl".into()),
                kind: Kind::Start {
                    how: Began::New,
                    after: None
                },
            }
        );
        for (source, how) in [
            ("clear", Began::Cleared),
            ("resume", Began::Resumed),
            ("compact", Began::Compacted),
            ("fork", Began::Forked),
        ] {
            let input = format!(
                r#"{{"hook_event_name":"SessionStart","session_id":"s-2","source":"{source}","previous_session_id":"s-1"}}"#
            );
            let after = Some("s-1".to_string());
            assert_eq!(event(&input).unwrap().kind, Kind::Start { how, after });
        }
        for (name, kind) in [
            ("Stop", Kind::TurnEnd),
            ("SessionEnd", Kind::End),
            ("Fold", Kind::Fold),
        ] {
            let input = format!(r#"{{"hook_event_name":"{name}","session_id":"s-1"}}"#);
            let read = event(&input).unwrap();
            assert_eq!((read.kind, read.transcript), (kind, None), "{name}");
        }
    }

    #[test]
    fn an_input_that_is_not_an_event_ai_knows_is_an_error() {
        for (input, err) in [
            (
                "",
                "Cannot read the hook's input as Claude Code's hook JSON.",
            ),
            (
                r#"{"session_id":"s-1"}"#,
                "Cannot read the hook's input as Claude Code's hook JSON.",
            ),
            (
                r#"{"hook_event_name":"Stop"}"#,
                "Cannot read the hook's input as Claude Code's hook JSON.",
            ),
            (
                r#"{"hook_event_name":"Stop","session_id":""}"#,
                "The hook's input names no session: its session_id is empty.",
            ),
            (
                r#"{"hook_event_name":"PreToolUse","session_id":"s-1"}"#,
                "'PreToolUse' is not a hook event ai answers for Claude Code.",
            ),
            (
                r#"{"hook_event_name":"SessionStart","session_id":"s-1"}"#,
                "The hook's SessionStart input has no source.",
            ),
            (
                r#"{"hook_event_name":"SessionStart","session_id":"s-1","source":"wake"}"#,
                "'wake' is not a source of SessionStart ai knows.",
            ),
        ] {
            assert_eq!(event(input).unwrap_err().to_string(), err, "{input}");
        }
    }

    #[test]
    fn the_answer_says_only_what_there_is_to_say() {
        let fold = event(r#"{"hook_event_name":"Fold","session_id":"s-1"}"#).unwrap();
        let answer = |a: Answer| {
            let text = output(&fold, &a).unwrap();
            assert!(text.is_empty() || text.ends_with("}\n"), "{text:?}");
            (!text.is_empty()).then(|| serde_json::from_str::<Value>(&text).unwrap())
        };
        assert_eq!(answer(Answer::none()), None);
        assert_eq!(
            answer(Answer::attached("dev".into())),
            Some(json!({"hookSpecificOutput": {"hookEventName": "Fold", "thread": "dev"}}))
        );
        let viewed = Answer {
            context: Some("<view>\n".into()),
            ..Answer::attached("dev".into())
        };
        assert_eq!(
            answer(viewed),
            Some(json!({"hookSpecificOutput": {
                "hookEventName": "Fold",
                "additionalContext": "<view>\n",
                "thread": "dev",
            }}))
        );
        let instructed = Answer {
            instructions: Some("Write the handoff.\n".into()),
            ..Answer::none()
        };
        assert_eq!(
            answer(instructed),
            Some(json!({"hookSpecificOutput": {
                "hookEventName": "Fold",
                "instructions": "Write the handoff.\n",
            }}))
        );
        assert_eq!(
            answer(Answer::failed(
                "ai could not build the thread's view: locked.".into()
            )),
            Some(json!({"systemMessage": "ai could not build the thread's view: locked."}))
        );
        let warned = |a: Answer| Answer {
            told: vec![
                "The last commit of ~/ai failed.".into(),
                "A file is gone.".into(),
            ],
            ..a
        };
        assert_eq!(
            answer(warned(Answer::none())),
            Some(json!({"hookSpecificOutput": {
                "hookEventName": "Fold",
                "told": ["The last commit of ~/ai failed.", "A file is gone."],
            }}))
        );
        assert_eq!(
            answer(warned(Answer::failed("locked.".into()))),
            Some(json!({
                "systemMessage": "locked.",
                "hookSpecificOutput": {
                    "hookEventName": "Fold",
                    "told": ["The last commit of ~/ai failed.", "A file is gone."],
                },
            }))
        );
    }

    #[test]
    fn a_folds_handoff_opens_with_fold_and_its_direction_then_asks_for_its_parts() {
        let (opening, rest) = INSTRUCTIONS.split_once("\n\n").unwrap();
        assert!(
            opening.starts_with("Salam. The user ran /fold."),
            "{opening}"
        );
        assert!(
            opening.contains("What\nfollows \"Next:\" in their message"),
            "{opening}"
        );
        assert!(rest.starts_with("Write state, not history."), "{rest}");
        assert!(rest.ends_with("where things\nstand.\n"), "{rest}");
    }
}
