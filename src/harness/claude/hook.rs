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
//!   the command's context, this harness's opening, [`OPENING`], before what every harness's
//!   fold asks for. For `Stop`, "fold now", opening with [`AUTOMATIC`]: ai gives none yet, and
//!   the plugin does not act on them;
//! - `hookSpecificOutput.thread`: ai's own: the thread the session is attached to after the
//!   event, absent when it is attached to none;
//! - `hookSpecificOutput.told`: ai's own: lines for the user beside what failed, such as a
//!   warning that an earlier commit of `~/ai` failed, absent when there are none. The plugin
//!   logs them.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::harness::{
    claude::Claude,
    hook::{Answer, Began, Event, Hook, Kind},
};

/// How `/fold` asks for the handoff, where the direction is, and that a new session goes on:
/// the opening of the instructions for its handoff ([`crate::harness::hook::instructions`]).
const OPENING: &str = include_str!("prompts/fold.txt");

/// That the context window is nearly full, so ai folds now, with no direction, and that a new
/// session goes on: the opening of the instructions for an automatic fold's handoff.
const AUTOMATIC: &str = include_str!("prompts/automatic-fold.txt");

/// Claude Code's hook input, as far as ai reads it.
#[derive(Deserialize)]
struct Input {
    hook_event_name: String,
    session_id: String,
    transcript_path: Option<String>,
    source: Option<String>,
    previous_session_id: Option<String>,
}

impl Hook for Claude {
    fn event(&self, input: &[u8]) -> Result<Event> {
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
            usage: None,
            kind,
        })
    }

    fn answer(&self, event: &Event, answer: &Answer) -> Result<String> {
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

    fn fold_opening(&self, automatic: bool) -> &'static str {
        if automatic { AUTOMATIC } else { OPENING }
    }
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
        Claude.event(input.as_bytes())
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
                usage: None,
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
            let text = Claude.answer(&fold, &a).unwrap();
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
    fn a_turns_end_answered_with_instructions_carries_them_as_a_fold_does() {
        let stop = event(r#"{"hook_event_name":"Stop","session_id":"s-1"}"#).unwrap();
        let fold_now = Answer {
            instructions: Some("Write the handoff.\n".into()),
            ..Answer::attached("dev".into())
        };
        let text = Claude.answer(&stop, &fold_now).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            json!({"hookSpecificOutput": {
                "hookEventName": "Stop",
                "instructions": "Write the handoff.\n",
                "thread": "dev",
            }})
        );
    }

    #[test]
    fn a_folds_handoff_opens_with_fold_and_its_direction_then_asks_what_every_harness_does() {
        let text = crate::harness::hook::instructions(&Claude, false);
        assert!(text.starts_with("Salam. The user ran /fold."), "{text}");
        let (opening, rest) = text.split_once("\n\n").unwrap();
        assert!(opening.contains("What\nfollows \"Next:\" in their message"));
        assert!(rest.starts_with("Write state, not history."), "{rest}");
        assert!(text.ends_with("where things\nstand.\n"), "{text}");
    }

    #[test]
    fn an_automatic_folds_handoff_opens_with_a_full_window_and_no_direction() {
        let text = crate::harness::hook::instructions(&Claude, true);
        assert!(
            text.starts_with("Salam. The context window is nearly full, so ai folds"),
            "{text}"
        );
        let (opening, rest) = text.split_once("\n\n").unwrap();
        assert!(
            !opening.contains("/fold") && !opening.contains("Next:"),
            "{opening}"
        );
        assert!(opening.contains("There is no direction"), "{opening}");
        assert!(rest.starts_with("Write state, not history."), "{rest}");
        assert_eq!(
            rest,
            crate::harness::hook::instructions(&Claude, false)
                .split_once("\n\n")
                .unwrap()
                .1
        );
    }
}
