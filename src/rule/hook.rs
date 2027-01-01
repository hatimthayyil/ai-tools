//! `ai rule hook claude`: the rules on what a Bash call does, for the agent that makes it. The ai
//! plugin runs it with the JSON of Claude Code's `PreToolUse` hook on stdin, and reads the answer
//! in that hook's format:
//!
//! - `hookSpecificOutput.additionalContext`: the rules, for the model;
//! - `systemMessage`: why they cannot be shown, for the user.
//!
//! It gives no permission decision, and reads the book file alone.

use std::collections::BTreeSet;

use ai_core::rule::{Answer, Kind, acts_of, answer_to};
use anyhow::{Result, anyhow};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    error,
    rule::{
        book::{BookFile, hukm_name},
        matcher::matched,
    },
    settings_file::Homes,
    text::flat,
};

/// The hook event that is answered, and the tool whose calls are looked at.
const EVENT: &str = "PreToolUse";
const TOOL: &str = "Bash";

/// Claude Code's hook input, as far as ai reads it.
#[derive(Deserialize)]
struct Input {
    hook_event_name: String,
    #[serde(default)]
    tool_name: String,
    #[serde(default)]
    tool_input: Value,
}

/// What `ai rule hook <harness>` prints for `input`; empty when it has nothing to say.
pub fn answer(harness: &str, homes: Result<Homes>, input: &[u8]) -> String {
    let answer = match harness {
        "claude" => match rules_on_call(homes, input) {
            Ok(rules) if rules.is_empty() => return String::new(),
            Ok(rules) => json!({
                "hookSpecificOutput": {"hookEventName": EVENT, "additionalContext": rules}
            }),
            Err(e) => {
                let why = flat(&error::line(&e));
                json!({"systemMessage": format!("ai cannot show the rules on this call: {why}")})
            }
        },
        other => {
            let none = format!(
                "ai rule hook answers Claude Code's hook only, and none of {}.",
                flat(other)
            );
            json!({"systemMessage": none})
        }
    };
    format!("{answer}\n")
}

/// The text for the model on the call that `input` tells of; empty when no rule is shown for it.
fn rules_on_call(homes: Result<Homes>, input: &[u8]) -> Result<String> {
    let not_read = || anyhow!("the hook's input is not Claude Code's hook JSON.");
    let input: Input = serde_json::from_slice(input).map_err(|_| not_read())?;
    if input.hook_event_name != EVENT || input.tool_name != TOOL {
        return Ok(String::new());
    }
    let command = input.tool_input["command"].as_str().ok_or_else(not_read)?;
    let book = BookFile::of(&homes?).read()?;
    let call = matched(&book.acts, command);
    let answer = answer_to(&book.rules, &book.acts, &call);
    Ok(text(&acts_of(&book.acts, &call), &answer))
}

/// The text for the model; empty when `answer` holds no rule.
fn text(acts: &BTreeSet<String>, answer: &Answer) -> String {
    if answer.is_empty() {
        return String::new();
    }
    let acts: Vec<String> = acts.iter().map(|act| flat(act)).collect();
    let mut lines = vec![format!(
        "The user's rule book (ai rule) has rules on what this call does: {}.",
        acts.join(", ")
    )];
    let mut rules: Vec<_> = answer.iter().collect();
    rules.sort_by_key(|(_, rule)| rule.kind);
    for (name, rule) in rules {
        let kind = match rule.kind {
            Kind::Warning => "Warning",
            Kind::Reminder => "Reminder",
            Kind::Note => "Note",
        };
        let rule = &rule.shown;
        let (hukm, name, says) = (hukm_name(rule.hukm), flat(name), flat(&rule.says));
        lines.push(format!("- {kind} ({hukm}), {name}: {says}"));
        for (label, text) in [
            ("shart (the condition)", &rule.shart),
            ("mani' (what stops the rule)", &rule.mani),
            ("hikma (the reason)", &rule.hikma),
        ] {
            if !text.is_empty() {
                lines.push(format!("  {label}: {}", flat(text)));
            }
        }
    }
    lines.push("The call has run. Showing them did not change or stop it.".into());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ai_core::rule::ToolCall;

    use super::*;
    use crate::rule::book::parse;

    #[test]
    fn the_text_names_the_acts_and_each_rule() {
        let book = parse(
            Path::new("book.toml"),
            r#"
[acts]
commit = ["but commit"]
push = ["git push"]

[rules.half-done]
act = "push"
hukm = "makruh"
says = "Avoid pushing half-done work."
shart = "Others read the branch."

[rules.name-the-files]
act = "commit"
hukm = "wajib"
says = """Name the files
to commit."""
hikma = "Other files may be someone else's."

[rules.no-push-over]
act = "push"
hukm = "haram"
says = "Do not push over another's commits."
mani = "The branch is yours alone."
"#,
        )
        .unwrap();
        let call = ToolCall::from(["but commit".into(), "git push".into()]);
        let answer = answer_to(&book.rules, &book.acts, &call);
        assert_eq!(
            text(&acts_of(&book.acts, &call), &answer),
            "\
The user's rule book (ai rule) has rules on what this call does: commit, push.
- Warning (haram), no-push-over: Do not push over another's commits.
  mani' (what stops the rule): The branch is yours alone.
- Reminder (wajib), name-the-files: Name the files to commit.
  hikma (the reason): Other files may be someone else's.
- Note (makruh), half-done: Avoid pushing half-done work.
  shart (the condition): Others read the branch.
The call has run. Showing them did not change or stop it."
        );
    }
}
