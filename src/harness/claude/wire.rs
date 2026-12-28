//! Conversing with Claude Code: print mode, with a stream of JSON lines each way, as its Agent SDK
//! runs it. Everything here was seen with Claude Code 2.1.358. The documentation names the events
//! `system`, `user`, `assistant`, `stream_event` and `result`. It promises neither the form of
//! `control_request` and `control_response` nor `--permission-prompt-tool stdio`, which the open
//! source of the Python SDK shows, nor `command_lifecycle` and `ui_log`. So an event or a field this
//! does not know is passed over.
//!
//! What a subagent says is passed over too: its events name the call that started it in
//! `parent_tool_use_id`.

use serde_json::{Value, json};
use uuid::Uuid;

use super::{CONFIG_DIR, read::text};
use crate::harness::wire::{Answer, Ask, News, Piece, TurnEnd, Wire};

/// The id of ai's request to be told that Claude Code listens, and how that of each request to stop
/// begins. A request is answered under its id.
const HELLO: &str = "ai-hello";
const STOP: &str = "ai-stop-";

/// The tool Claude asks the user questions with.
const QUESTION: &str = "AskUserQuestion";

/// The model of what Claude Code writes in the assistant's place, such as that a limit is reached.
const SYNTHETIC: &str = "<synthetic>";

/// The stream of one process.
#[derive(Default)]
pub struct Stream {
    /// The session its last event named.
    session: String,
}

impl Wire for Stream {
    fn args(&self) -> Vec<String> {
        [
            "-p",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            // Print mode gives a stream only with it.
            "--verbose",
            "--include-partial-messages",
            "--replay-user-messages",
            // Without it, a call that needs permission is denied at once.
            "--permission-prompt-tool",
            "stdio",
        ]
        .map(String::from)
        .into()
    }

    /// Everything named for it but its configuration folder, which is the user's to choose. Which
    /// variables Claude Code sets changes from version to version, and one left over can keep the new
    /// session's transcript from being written, or tie it to the session around it.
    fn sets(&self, name: &str) -> bool {
        (name.starts_with("CLAUDE") && name != CONFIG_DIR) || name == "AI_AGENT"
    }

    /// All of `ANTHROPIC_` but the choice of a model and `ANTHROPIC_BETAS`: keys, tokens, profiles,
    /// addresses, headers, and what other providers need. Of `CLAUDE_CODE_`, another login's token
    /// and the switches to another provider. One that comes later is more likely of this kind than not.
    fn diverts(&self, name: &str) -> bool {
        if let Some(rest) = name.strip_prefix("ANTHROPIC_") {
            return !rest.contains("MODEL") && rest != "BETAS";
        }
        let Some(rest) = name.strip_prefix("CLAUDE_CODE_") else {
            return false;
        };
        (rest.starts_with("USE_") && rest != "USE_POWERSHELL_TOOL")
            || (rest.starts_with("SKIP_") && rest.ends_with("_AUTH"))
            || rest.starts_with("OAUTH_")
            || rest == "PROVIDER_MANAGED_BY_HOST"
    }

    fn is_command(&self, text: &str) -> bool {
        text.trim_start().starts_with('/')
    }

    fn hello(&self) -> String {
        request(HELLO, json!({"subtype": "initialize", "hooks": null}))
    }

    fn message(&self, id: Uuid, text: &str) -> String {
        json!({
            "type": "user",
            "uuid": id.to_string(),
            "message": {"role": "user", "content": text},
            "parent_tool_use_id": null,
        })
        .to_string()
    }

    fn stop(&self) -> String {
        request(
            &format!("{STOP}{}", Uuid::new_v4()),
            json!({"subtype": "interrupt", "cancel_queued": true}),
        )
    }

    /// Never with `updatedPermissions`, which would allow more than this call, and could write it to
    /// a settings file.
    fn answer(&self, ask: &Ask, answer: &Answer) -> String {
        let response = match answer {
            Answer::AllowOnce => json!({"behavior": "allow", "updatedInput": ask.input}),
            Answer::Deny(why) => json!({"behavior": "deny", "message": why}),
        };
        json!({
            "type": "control_response",
            "response": {"subtype": "success", "request_id": ask.id, "response": response},
        })
        .to_string()
    }

    fn read(&mut self, line: &str) -> Vec<News> {
        if line.trim().is_empty() {
            return Vec::new();
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            let start: String = line.chars().take(200).collect();
            return vec![News::Trouble(format!(
                "Claude Code printed what ai cannot read: {start}"
            ))];
        };
        let mut news = Vec::new();
        if let Some(session) = v["session_id"].as_str().filter(|s| *s != self.session) {
            self.session = session.into();
            news.push(News::Session(session.into()));
        }
        if v["parent_tool_use_id"].is_null() {
            event(&v, &mut news);
        }
        news
    }
}

/// Adds what `v`, an event of the session's own, says to `news`.
fn event(v: &Value, news: &mut Vec<News>) {
    let string = |v: &Value| v.as_str().map(String::from);
    let uuid = |v: &Value| v.as_str().and_then(|s| Uuid::parse_str(s).ok());
    match v["type"].as_str().unwrap_or_default() {
        "system" => match v["subtype"].as_str().unwrap_or_default() {
            "init" => {
                news.extend(string(&v["permissionMode"]).map(News::Mode));
                news.push(News::Began);
            }
            "background_tasks_changed" => {
                // An ambient one is Claude Code's own, or a watcher, and no work of the session's.
                let tasks = v["tasks"].as_array().into_iter().flatten();
                let work = tasks.filter(|t| t["ambient"] != true);
                let work = work.map(|t| string(&t["description"]).unwrap_or_default());
                news.push(News::Background(work.collect()));
            }
            "ui_log" => news.extend(string(&v["text"]).map(|t| News::Piece(Piece::Notice(t)))),
            _ => {}
        },
        "command_lifecycle" => {
            let Some(id) = uuid(&v["command_uuid"]) else {
                return;
            };
            match v["state"].as_str().unwrap_or_default() {
                "started" => news.extend([News::Began, News::Taken(id)]),
                "completed" => news.push(News::Settled(id)),
                "cancelled" => news.push(News::Dropped(id)),
                _ => {}
            }
        }
        // `/clear`, which is not said again as another message is.
        "conversation_reset" => news.extend(uuid(&v["user_message_uuid"]).map(News::Taken)),
        "stream_event" => {
            let event = &v["event"];
            if event["type"] == "content_block_delta" && event["delta"]["type"] == "text_delta" {
                let text = string(&event["delta"]["text"]);
                news.extend(text.map(|t| News::Piece(Piece::Text(t))));
            }
        }
        "user" if v["isReplay"] == true => news.extend(uuid(&v["uuid"]).map(News::Taken)),
        "assistant" | "user" => news.extend(pieces(v).into_iter().map(News::Piece)),
        "control_request" => asks(v, news),
        "control_cancel_request" => news.extend(string(&v["request_id"]).map(News::Withdrawn)),
        "control_response" => {
            let response = &v["response"];
            let failed = (response["subtype"] == "error")
                .then(|| string(&response["error"]).unwrap_or_else(|| "no reason given".into()));
            match (response["request_id"].as_str(), failed) {
                (Some(HELLO), None) => {
                    let hello = &response["response"];
                    news.extend(string(&hello["claude_code_version"]).map(News::Version));
                    news.extend(string(&hello["current_permission_mode"]).map(News::Mode));
                    news.push(match other_payer(&hello["account"]) {
                        None => News::Ready,
                        Some(why) => News::NotReady(why),
                    });
                }
                (Some(HELLO), Some(why)) => news.push(News::NotReady(why)),
                (Some(id), Some(why)) if id.starts_with(STOP) => {
                    news.push(News::Trouble(format!("Claude Code did not stop: {why}")));
                }
                _ => {}
            }
        }
        "result" => news.push(News::Ended(ended(v))),
        _ => {}
    }
}

/// The pieces of `v`, an `assistant` or `user` event. An entry with more than one is told apart as
/// the transcript's reader does: the id, then `<id>.1`.
fn pieces(v: &Value) -> Vec<Piece> {
    let id = v["uuid"].as_str().unwrap_or_default();
    let mut pieces = Vec::new();
    for block in v["message"]["content"].as_array().into_iter().flatten() {
        let entry = match pieces.len() {
            0 => id.to_string(),
            k => format!("{id}.{k}"),
        };
        pieces.extend(piece(v, block, entry));
    }
    pieces
}

/// What `block` of `v` says, under `entry`. The user's own text is none: it comes again as a message
/// that was taken, or is Claude Code's note that the turn was stopped.
fn piece(v: &Value, block: &Value, entry: String) -> Option<Piece> {
    let string = |key: &str| block[key].as_str().map(String::from);
    Some(match block["type"].as_str()? {
        "text" if v["type"] == "assistant" => {
            let text = string("text").filter(|t| !t.trim().is_empty())?;
            match v["message"]["model"] == SYNTHETIC {
                true => Piece::Notice(text),
                false => Piece::Said { entry, text },
            }
        }
        "tool_use" => Piece::Called {
            entry,
            call: string("id")?,
            tool: string("name")?,
            input: block["input"].clone(),
        },
        "tool_result" => Piece::Returned {
            entry,
            call: string("tool_use_id")?,
            output: text(&block["content"]),
            is_error: block["is_error"] == true,
        },
        _ => return None,
    })
}

/// Why the session would not be paid for by the user's own login, unless `account`, how Claude Code
/// says it is signed in, tells that it would. A settings file can bring another payer too, and a
/// project's is one of those. With a login it names the provider, `firstParty`, and the subscription,
/// and neither a key nor a token. When it does not say that, nothing is known, and that is a reason too.
fn other_payer(account: &Value) -> Option<String> {
    let told = |key: &str| {
        account[key]
            .as_str()
            .filter(|s| !s.is_empty() && *s != "none")
    };
    let by = (told("apiProvider").filter(|p| *p != "firstParty"))
        .map(|provider| format!("the provider {provider}"))
        .or_else(|| told("apiKeySource").map(|key| format!("an API key from {key}")))
        .or_else(|| {
            let token = told("tokenSource").filter(|t| *t != "claude.ai")?;
            Some(format!("a token from {token}"))
        });
    let Some(by) = by else {
        let is_told = told("apiProvider").is_some() && told("subscriptionType").is_some();
        return (!is_told).then(|| {
            "Claude Code does not say that this session uses your own login, so ai cannot tell who \
             would pay for it, and nothing was sent. If you are not signed in: run claude in a \
             terminal, then /login. If you are, this version of Claude Code says it in another way \
             than ai knows."
                .into()
        });
    };
    Some(format!(
        "Claude Code would not use your own login for this session, but {by}, so nothing was sent. \
         Look for it under env and apiKeyHelper in Claude Code's settings files, yours and the \
         project's."
    ))
}

/// What `v`, a request of Claude Code's, asks for. Of the kinds the protocol has, only that for a
/// tool can come, as ai registers no hook and no server with it; another is refused, so that the turn
/// does not wait on it for ever, and told.
fn asks(v: &Value, news: &mut Vec<News>) {
    let (id, request) = (v["request_id"].as_str().unwrap_or_default(), &v["request"]);
    let string = |key: &str| request[key].as_str().map(String::from);
    if let Some(tool) = string("tool_name").filter(|_| request["subtype"] == "can_use_tool") {
        news.push(News::Asks(Ask {
            id: id.into(),
            call: string("tool_use_id"),
            is_question: tool == QUESTION,
            tool,
            input: request["input"].clone(),
            about: string("description"),
        }));
        return;
    }
    news.extend([
        News::Trouble(format!(
            "Claude Code asked for {}, which ai does not know, so it was refused.",
            request["subtype"]
        )),
        News::Reply(
            json!({
                "type": "control_response",
                "response": {
                    "subtype": "error",
                    "request_id": id,
                    "error": "ai does not answer this request.",
                },
            })
            .to_string(),
        ),
    ]);
}

/// How the turn that `v`, a `result`, closes ended.
fn ended(v: &Value) -> TurnEnd {
    if v["terminal_reason"]
        .as_str()
        .is_some_and(|r| r.starts_with("aborted"))
    {
        return TurnEnd::Stopped;
    }
    let subtype = v["subtype"].as_str().unwrap_or_default();
    if subtype == "success" && v["is_error"] != true {
        return TurnEnd::Done;
    }
    let errors: Vec<&str> = v["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let said = v["result"].as_str().filter(|r| !r.is_empty());
    TurnEnd::Failed(match (said, &errors[..]) {
        (Some(said), _) => said.into(),
        (None, []) => format!("Claude Code ended the turn with {subtype}."),
        (None, errors) => errors.join(" "),
    })
}

/// A request of ai's, answered under `id`.
fn request(id: &str, request: Value) -> String {
    json!({"type": "control_request", "request_id": id, "request": request}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a new stream reads from `lines`.
    fn read(lines: &[&str]) -> Vec<News> {
        let mut stream = Stream::default();
        lines.iter().flat_map(|l| stream.read(l)).collect()
    }

    #[test]
    fn a_request_that_ai_does_not_know_is_refused_and_not_left_to_wait() {
        let news = read(&[
            r#"{"type":"control_request","request_id":"r-1","request":{"subtype":"mcp_message"}}"#,
        ]);
        let [News::Trouble(_), News::Reply(line)] = &news[..] else {
            panic!("{news:?}");
        };
        let v: Value = serde_json::from_str(line).unwrap();
        assert_eq!(v["response"]["subtype"], "error");
        assert_eq!(v["response"]["request_id"], "r-1");
    }

    #[test]
    fn a_turn_that_failed_says_why_and_one_that_was_stopped_does_not_count_as_failed() {
        let limit = r#"{"type":"assistant","message":{"model":"<synthetic>","content":[{"type":"text","text":"You've hit your limit."}]},"parent_tool_use_id":null,"uuid":"e-1"}"#;
        let failed = r#"{"type":"result","subtype":"success","is_error":true,"result":"You've hit your limit."}"#;
        assert_eq!(
            read(&[limit, failed]),
            [
                // Not a text of the assistant's: the thread will never have it.
                News::Piece(Piece::Notice("You've hit your limit.".into())),
                News::Ended(TurnEnd::Failed("You've hit your limit.".into())),
            ]
        );
        let stopped = r#"{"type":"result","subtype":"error_during_execution","terminal_reason":"aborted_tools","is_error":true,"errors":["[ede_diagnostic] result_type=user"]}"#;
        assert_eq!(read(&[stopped]), [News::Ended(TurnEnd::Stopped)]);
        let budget =
            r#"{"type":"result","subtype":"error_max_budget_usd","is_error":true,"errors":[]}"#;
        assert_eq!(
            read(&[budget]),
            [News::Ended(TurnEnd::Failed(
                "Claude Code ended the turn with error_max_budget_usd.".into()
            ))]
        );
    }

    #[test]
    fn a_line_that_is_no_event_is_told_and_the_next_is_read() {
        let news = read(&[
            "Warning: something",
            r#"{"type":"system","subtype":"hook_started","session_id":"s-1"}"#,
            r#"{"type":"system","subtype":"hook_response","session_id":"s-1"}"#,
            r#"{"type":"conversation_reset","session_id":"s-2"}"#,
        ]);
        assert_eq!(
            news,
            [
                News::Trouble("Claude Code printed what ai cannot read: Warning: something".into()),
                News::Session("s-1".into()),
                News::Session("s-2".into()),
            ]
        );
    }

    /// A session started from inside another keeps the user's own configuration folder and no
    /// variable of the session around it.
    #[test]
    fn what_a_session_sets_is_told_from_what_the_user_does() {
        let stream = Stream::default();
        for name in ["CLAUDECODE", "CLAUDE_CODE_CHILD_SESSION", "AI_AGENT"] {
            assert!(stream.sets(name), "{name}");
        }
        for name in ["CLAUDE_CONFIG_DIR", "PATH"] {
            assert!(!stream.sets(name), "{name}");
        }
    }

    /// The names are those of the documentation of 2.1.358.
    #[test]
    fn what_another_would_pay_by_is_told_from_the_users_choices() {
        let stream = Stream::default();
        for name in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
            "ANTHROPIC_CUSTOM_HEADERS",
            "ANTHROPIC_PROFILE",
            "ANTHROPIC_FEDERATION_RULE_ID",
            "ANTHROPIC_FOUNDRY_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
            "CLAUDE_CODE_USE_ANTHROPIC_AWS",
            "CLAUDE_CODE_SKIP_VERTEX_AUTH",
        ] {
            assert!(stream.diverts(name), "{name}");
        }
        for name in [
            "ANTHROPIC_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "CLAUDE_CONFIG_DIR",
            "CLAUDE_CODE_TMPDIR",
            "HTTPS_PROXY",
        ] {
            assert!(!stream.diverts(name), "{name}");
        }
    }

    #[test]
    fn a_session_that_another_would_pay_for_is_not_ready() {
        let hello = |account: &str| {
            read(&[&format!(
                r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"ai-hello","response":{{"account":{account}}}}}}}"#
            )])
        };
        // As it was seen for a login.
        let own = r#"{"email":"a@b.c","subscriptionType":"Claude Max","apiProvider":"firstParty"}"#;
        assert_eq!(hello(own), [News::Ready]);
        // Another name for a field, or none: nothing is known, so it does not pass.
        for account in [
            "null",
            "{}",
            r#"{"provider":"firstParty","subscriptionType":"Claude Max"}"#,
            r#"{"apiProvider":"firstParty","plan":"Claude Max"}"#,
        ] {
            let news = hello(account);
            let [News::NotReady(why)] = &news[..] else {
                panic!("{account}: {news:?}");
            };
            assert!(why.contains("cannot tell who would pay"), "{why}");
        }
        for (account, by) in [
            (r#"{"apiProvider":"bedrock"}"#, "the provider bedrock"),
            (
                r#"{"apiProvider":"firstParty","apiKeySource":"apiKeyHelper"}"#,
                "an API key from apiKeyHelper",
            ),
            (
                r#"{"apiProvider":"firstParty","tokenSource":"ANTHROPIC_AUTH_TOKEN"}"#,
                "a token from ANTHROPIC_AUTH_TOKEN",
            ),
        ] {
            let news = hello(account);
            let [News::NotReady(why)] = &news[..] else {
                panic!("{news:?}");
            };
            assert!(why.contains(by), "{why}");
        }
    }
}
