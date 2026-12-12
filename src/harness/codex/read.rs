//! Codex's rollout files read into the neutral model. A rollout file is one session's
//! transcript, one JSON record a line: `{timestamp, ordinal, type, payload}`, and on a
//! `response_item` line a `metadata` beside them. Codex numbers the records of a session from
//! 0, and only appends to the file.
//!
//! The conversation is read from the `response_item` records alone: they are what Codex
//! replays, and only they say where each part of a message came from. An `event_msg` record
//! tells the same things again for Codex's own screen, and makes no item but the marker of a
//! turn the user stopped.
//!
//! A record makes at most one item, from its own line and the lines before it, so the items of
//! a file's first lines stay the first items as the file grows. A record, a field of a record
//! that makes an item, or a label ai does not know stops the read: nothing Codex wrote is left
//! out unless the code here names it and says why.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fmt, fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, bail};
use jiff::Timestamp;
use serde_json::{Map, Value, json};

use crate::{
    harness::{Codex, Harness, capture_at},
    thread::model::{Item, Kind, Marker, SourceId, Transcript},
};

/// The first version of Codex whose sessions ai reads, as `major.minor.patch`: the one ai's
/// reading of the records was written against.
const FLOOR: (u64, u64, u64) = (0, 177, 0);

/// What stands for content only the model's provider can read.
const ENCRYPTED: &str = "[encrypted]";

/// The session's rollout file at `path`, read into items; empty while there is no file. A
/// session has the one file, so it has no subagents here, and none of its files is rewritten.
pub(super) fn read(session: &str, path: &Path) -> Result<Transcript> {
    let dir = path
        .parent()
        .context("A transcript needs a parent directory.")?;
    let mut files = BTreeMap::new();
    capture_at(path, dir, &mut files, false)?;
    let Some((main, bytes)) = files.first_key_value() else {
        return Ok(Transcript::default());
    };
    Ok(Transcript {
        items: parse(session, path, bytes)?,
        agents: Vec::new(),
        rewritten: BTreeSet::new(),
        dir: dir.to_path_buf(),
        main: main.clone(),
        files,
    })
}

/// The items of the rollout file at `path`; an error while there is no file.
pub(super) fn items(session: &str, path: &Path) -> Result<Vec<Item>> {
    let bytes = fs::read(path).with_context(|| format!("Cannot read {}.", path.display()))?;
    parse(session, path, &bytes)
}

/// The folder the session of the rollout file at `path` last ran in: the `cwd` of the last
/// `turn_context` record, as a session's folder can change from one turn to the next, else of
/// the first `session_meta` record, where the session began. It is how Codex itself tells
/// which folder a session belongs to. The file is not checked as [`parse`] checks it, so this
/// reads the file of any Codex, and of a subagent or a fork; a line that is no record is
/// skipped. `None` when no record names a folder.
pub(super) fn ran_in(path: &Path) -> Result<Option<PathBuf>> {
    const TURN: &str = r#""type":"turn_context""#;
    const META: &str = r#""type":"session_meta""#;
    let bytes = fs::read(path).with_context(|| format!("Cannot read {}.", path.display()))?;
    let (mut began, mut last) = (None, None);
    for line in whole(&bytes).split(|&b| b == b'\n') {
        // Only a line that holds one of the two tags is parsed: the others can be large.
        let find = |tag: &str| memchr::memmem::find(line, tag.as_bytes()).is_some();
        if !find(TURN) && !find(META) {
            continue;
        }
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            continue;
        };
        let cwd = record["payload"]["cwd"].as_str().filter(|d| !d.is_empty());
        match (record["type"].as_str(), cwd) {
            (Some("turn_context"), Some(cwd)) => last = Some(cwd.into()),
            (Some("session_meta"), Some(cwd)) if began.is_none() => began = Some(cwd.into()),
            _ => {}
        }
    }
    Ok(last.or(began))
}

/// The items of `bytes`, the rollout file of `session` at `path`, from its whole lines. A file
/// with no whole line yet holds none, and is not checked.
fn parse(session: &str, path: &Path, bytes: &[u8]) -> Result<Vec<Item>> {
    let mut rollout = Rollout {
        session,
        path,
        version: String::new(),
        expected: 0,
        items: Vec::new(),
        calls: HashSet::new(),
        searches: Vec::new(),
    };
    for (i, line) in whole(bytes).split_inclusive(|&b| b == b'\n').enumerate() {
        rollout.line(i + 1, &line[..line.len() - 1])?;
    }
    Ok(rollout.items)
}

/// `bytes` up to its last newline: a last line without one is still being written.
fn whole(bytes: &[u8]) -> &[u8] {
    &bytes[..memchr::memrchr(b'\n', bytes).map_or(0, |i| i + 1)]
}

/// Where a record is: its file, its line counted from 1, and its ordinal once that is read.
#[derive(Clone, Copy)]
struct At<'a> {
    path: &'a Path,
    line: usize,
    ordinal: Option<u64>,
}

impl fmt::Display for At<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}, line {}", self.path.display(), self.line)?;
        match self.ordinal {
            Some(k) => write!(f, " (ordinal {k})"),
            None => Ok(()),
        }
    }
}

/// The error of a record at `at` whose `what`, a tag ai reads the record by, is the `tag` it
/// does not know.
fn unknown(at: &At, what: &str, tag: &str) -> anyhow::Error {
    anyhow!("{at}: ai does not know the {what} '{tag}'.")
}

/// An error unless every field of `fields`, those of a `record` record at `at`, is one of
/// `known`: a field ai does not know could hold what the session said.
fn only(at: &At, record: &str, fields: &Map<String, Value>, known: &[&str]) -> Result<()> {
    match fields.keys().find(|k| !known.contains(&k.as_str())) {
        Some(field) => bail!("{at}: ai does not know the field '{field}' of a '{record}' record."),
        None => Ok(()),
    }
}

/// The text field `key` of a `record` record at `at`; `None` when it is absent or null.
fn optional<'v>(
    at: &At,
    record: &str,
    fields: &'v Map<String, Value>,
    key: &str,
) -> Result<Option<&'v str>> {
    match fields.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => bail!("{at}: the field '{key}' of a '{record}' record is no text."),
    }
}

/// The text field `key` of a `record` record at `at`.
fn text<'v>(at: &At, record: &str, fields: &'v Map<String, Value>, key: &str) -> Result<&'v str> {
    optional(at, record, fields, key)?
        .ok_or_else(|| anyhow!("{at}: a '{record}' record has no '{key}'."))
}

/// The list field `key` of a `record` record at `at`.
fn list<'v>(
    at: &At,
    record: &str,
    fields: &'v Map<String, Value>,
    key: &str,
) -> Result<&'v [Value]> {
    match fields.get(key) {
        Some(Value::Array(list)) => Ok(list),
        _ => bail!("{at}: a '{record}' record has no list '{key}'."),
    }
}

/// What one content part of a `record` record at `at` says: a text part its text, and an
/// image, a sound or an encrypted part a word in brackets. An error unless its type is one of
/// `types`, those the record's content holds.
fn part(at: &At, record: &str, part: &Value, types: &[&str]) -> Result<String> {
    let Some(fields) = part.as_object() else {
        bail!("{at}: a content part of a '{record}' record is no JSON object.");
    };
    let tag = text(at, record, fields, "type")?;
    let of = format!("{tag}' part of a '{record}");
    let other = |tag| unknown(at, &format!("content type of a '{record}' record"), tag);
    Ok(match tag {
        tag if !types.contains(&tag) => return Err(other(tag)),
        "input_text" => {
            only(at, &of, fields, &["type", "text"])?;
            text(at, &of, fields, "text")?.into()
        }
        "output_text" => {
            only(
                at,
                &of,
                fields,
                &["type", "text", "annotations", "logprobs"],
            )?;
            text(at, &of, fields, "text")?.into()
        }
        "input_image" => {
            only(at, &of, fields, &["type", "image_url", "file_id", "detail"])?;
            "[image]".into()
        }
        "input_audio" => {
            only(at, &of, fields, &["type", "audio_url", "file_id"])?;
            "[audio]".into()
        }
        "encrypted_content" => {
            only(at, &of, fields, &["type", "encrypted_content"])?;
            ENCRYPTED.into()
        }
        tag => return Err(other(tag)),
    })
}

/// Where Codex says one part of a message came from.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    /// The user typed or sent it.
    User,
    /// Codex or a tool put it there.
    Injected,
    /// Codex does not say.
    Unknown,
}

/// The source of each of the `parts` content parts of the message `message` at `at`, by the
/// labels Codex keeps beside them, `content_item_metadata` of the message's
/// `internal_chat_message_metadata_passthrough`, one for each part in order. Codex leaves the
/// labels out when it knows no part's source, and a label a part lacks says the same. Only a
/// label's `provenance.type` is read; a message's text never is.
fn sources(at: &At, message: &Map<String, Value>, parts: usize) -> Result<Vec<Source>> {
    let labels = message
        .get("internal_chat_message_metadata_passthrough")
        .and_then(|p| p.get("content_item_metadata"))
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    (0..parts)
        .map(|i| {
            let provenance = labels.get(i).and_then(|l| l.get("provenance"));
            let Some(tag) = provenance
                .and_then(|p| p.get("type"))
                .and_then(Value::as_str)
            else {
                return Ok(Source::Unknown);
            };
            Ok(match tag {
                "user" => Source::User,
                // AGENTS.md, skills, the configured developer instructions, and what a tool
                // adds to the context.
                "agents_md" | "skills" | "developer_instructions" | "tool" => Source::Injected,
                // What Codex itself adds, and what a hook prints, ai's thread view among it.
                // Passed over with it: three things the user does that Codex labels as its
                // own, a `!command`, an answer to a question the assistant asked through
                // its question tool, and a goal. The label is all that tells the user's words
                // from injected text, so they open no turn.
                "harness" => Source::Injected,
                "unknown" | "user_configured" => Source::Unknown,
                other => return Err(unknown(at, "provenance", other)),
            })
        })
        .collect()
}

/// A rollout file as it is read: what the lines so far told.
struct Rollout<'a> {
    session: &'a str,
    path: &'a Path,
    /// The version of Codex that started the session, from its first record.
    version: String,
    /// The ordinal the next record must have.
    expected: u64,
    items: Vec<Item>,
    /// The id of every tool call read so far.
    calls: HashSet<String>,
    /// The tool searches no output has answered yet, oldest first.
    searches: Vec<String>,
}

impl Rollout<'_> {
    /// Reads line `n` of the file, counted from 1.
    fn line(&mut self, n: usize, line: &[u8]) -> Result<()> {
        let mut at = At {
            path: self.path,
            line: n,
            ordinal: None,
        };
        let value: Value = match serde_json::from_slice(line) {
            Ok(value) => value,
            Err(e) if n == 1 => bail!("{at}: the first line of a rollout file is no JSON: {e}"),
            // Passed over: a line Codex was killed in the middle of. When it resumes the
            // session it ends the torn line with a newline and writes on, so the torn text
            // stays in the file for good, and Codex's own loader skips it. A torn line took
            // no ordinal, so the records around it still count up by one; a record that is
            // really missing leaves a gap, which the ordinal check below refuses. This is
            // the one thing passed over that the reader cannot name: failing here would
            // leave a session unreadable for good once Codex was killed in it.
            Err(_) => return Ok(()),
        };
        let Some(record) = value.as_object() else {
            bail!("{at}: the line is JSON, and no record.");
        };
        at.ordinal = record.get("ordinal").and_then(Value::as_u64);
        let Some(tag) = record.get("type").and_then(Value::as_str) else {
            bail!("{at}: the record has no type.");
        };
        if n == 1 {
            self.gate(&at, tag, record)?;
        }
        if let Some(field) = record.keys().find(|k| {
            !matches!(k.as_str(), "timestamp" | "ordinal" | "type" | "payload")
                && !(tag == "response_item" && *k == "metadata")
        }) {
            bail!("{at}: ai does not know the field '{field}' of a '{tag}' record.");
        }
        let Some(ordinal) = at.ordinal else {
            bail!("{at}: the record has no ordinal.");
        };
        if ordinal != self.expected {
            bail!(
                "{at}: ordinal {} comes next, so a record is missing, repeated or out of order.",
                self.expected
            );
        }
        self.expected += 1;
        let ts: Timestamp = text(&at, tag, record, "timestamp")?
            .parse()
            .map_err(|e| anyhow!("{at}: ai cannot read the record's timestamp: {e}"))?;
        let Some(payload) = record.get("payload").and_then(Value::as_object) else {
            bail!("{at}: a '{tag}' record has no payload.");
        };
        let made = match tag {
            // The gate read it.
            "session_meta" if n == 1 => None,
            "session_meta" => bail!(
                "{at}: a second 'session_meta' record, which only a file that copies another \
                 session's history holds."
            ),
            "response_item" => {
                let summary = record
                    .get("metadata")
                    .and_then(|m| m.get("compaction_output"))
                    == Some(&Value::Bool(true));
                self.response(&at, ordinal, payload, summary)?
            }
            "event_msg" => event(&at, payload)?.map(|kind| (kind, false)),
            // Codex compacted its context here. The record's `replacement_history` is what
            // the model sees from here on, copies of earlier messages and a summary only the
            // provider can read: it is no line of the file, and makes no item. Every record
            // before this one stays where it was.
            "compacted" => {
                const FIELDS: [&str; 13] = [
                    "message",
                    "replacement_history",
                    "replacement_history_metadata",
                    "guardian_history",
                    "retained_context",
                    "mcp_resource_origins",
                    "window_number",
                    "first_window_id",
                    "previous_window_id",
                    "window_id",
                    "compaction_response_id",
                    "latest_token_usage_record",
                    "resume_metadata",
                ];
                only(&at, tag, payload, &FIELDS)?;
                Some((Kind::Marker(Marker::Compaction), false))
            }
            // A message from one agent to another, in the form Codex 0.177 reads and no
            // longer writes; it writes `agent_message` response items.
            "inter_agent_communication" => {
                const FIELDS: [&str; 9] = [
                    "id",
                    "author",
                    "recipient",
                    "other_recipients",
                    "content",
                    "encrypted_content",
                    "trigger_turn",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(&at, tag, payload, &FIELDS)?;
                let said = text(&at, tag, payload, "content")?;
                let sealed = optional(&at, tag, payload, "encrypted_content")?.is_some();
                let work = Kind::Work {
                    from: text_of(&at, tag, payload, "author")?,
                    text: match said.is_empty() && sealed {
                        true => ENCRYPTED.into(),
                        false => said.into(),
                    },
                };
                Some((work, false))
            }
            // Passed over: a turn's settings, the model and the folder among them. They are
            // no conversation; `ran_in` and `model` read them on their own.
            "turn_context" => None,
            // Passed over: what a turn cost in tokens.
            "token_usage_record" => None,
            // Passed over: Codex's own state, the text of AGENTS.md, the tools and the
            // environment, which it renders into the injected messages.
            "world_state" => None,
            // Passed over: whether the `agent_message` that follows starts a turn in Codex.
            "inter_agent_communication_metadata" => None,
            // Passed over: the tools a client offers the session.
            "dynamic_tools_updated" => None,
            // Passed over: what Codex keeps across a compaction, copies of what other
            // records hold.
            "retained_context" => None,
            // Passed over: how risky Codex scored a tool call.
            "security_risk_score" => None,
            // Refused: a frame of a spoken conversation, which may hold what the user and
            // the assistant said, and which the neutral model has no kind for.
            "realtime_item" => bail!(
                "{at}: a 'realtime_item' record, of a spoken conversation, which ai cannot read."
            ),
            other => return Err(unknown(&at, "record type", other)),
        };
        if let Some((kind, ends_turn)) = made {
            let id = self.id(ordinal);
            let parent = self.items.last().map(|i| i.id.clone());
            self.items.push(Item {
                id,
                parent,
                ts,
                kind,
                ends_turn,
            });
        }
        Ok(())
    }

    /// The id of the item the record of `ordinal` makes.
    fn id(&self, ordinal: u64) -> SourceId {
        SourceId {
            harness: Codex.name().into(),
            session: self.session.into(),
            entry: self.entry(ordinal),
        }
    }

    /// The entry of the record of `ordinal`: the session's id and the ordinal.
    fn entry(&self, ordinal: u64) -> String {
        format!("{}.{ordinal}", self.session)
    }

    /// Checks the file's first record, of type `tag`, before anything else is read of it: it
    /// is the `session_meta` of this session, whose records are numbered, started by a Codex
    /// ai reads ([`FLOOR`]), and it continues no other session's history.
    fn gate(&mut self, at: &At, tag: &str, record: &Map<String, Value>) -> Result<()> {
        let (session, path) = (self.session, self.path.display());
        if tag != "session_meta" {
            bail!("{at}: the first record of a rollout file is a 'session_meta', not a '{tag}'.");
        }
        let Some(meta) = record.get("payload").and_then(Value::as_object) else {
            bail!("{at}: a 'session_meta' record has no payload.");
        };
        let id = text(at, tag, meta, "id")?;
        if id != session {
            bail!("{path} belongs to codex session {id}, not {session}.");
        }
        // A file without the field is of the mode Codex calls legacy: its records have no
        // ordinal, so its items would have no id.
        let mode = optional(at, tag, meta, "history_mode")?.unwrap_or("legacy");
        if mode != "paginated" {
            bail!(
                "Cannot read codex session {session}: its history mode is '{mode}', and ai reads \
                 only 'paginated' rollouts, whose lines are numbered: {path}."
            );
        }
        // The version that made the file. Codex resumes a session without writing it again,
        // so a file an older Codex started is refused whichever Codex wrote its later lines.
        let version = optional(at, tag, meta, "cli_version")?.unwrap_or_default();
        if version_of(version).is_none_or(|v| v < FLOOR) {
            bail!(
                "Cannot read codex session {session}: Codex {version} started it, and ai reads \
                 Codex sessions started by {}.{}.{} or later, which label where each part of a \
                 message came from: {path}.",
                FLOOR.0,
                FLOOR.1,
                FLOOR.2
            );
        }
        self.version = version.into();
        // A subagent's file begins with a copy of its parent's records, numbered anew.
        let spawned = meta.get("source").and_then(|s| s.get("subagent"));
        let parent = optional(at, tag, meta, "parent_thread_id")?.or_else(|| {
            spawned?
                .get("thread_spawn")?
                .get("parent_thread_id")?
                .as_str()
        });
        let set = |key: &str| meta.get(key).is_some_and(|v| !v.is_null());
        if parent.is_some() || spawned.is_some() || set("subagent_history_start_ordinal") {
            let whose = match parent {
                Some(parent) => format!("a subagent of session {parent}"),
                None => "a subagent's session".into(),
            };
            bail!(
                "Cannot read codex session {session}: it is {whose}, and ai does not read Codex \
                 subagent sessions yet: {path}."
            );
        }
        // A fork, and the file a session goes on in once it is taken back to an earlier
        // message, hold only what came after: the history before is in another file, and
        // their ordinals start where it was cut.
        let from = optional(at, tag, meta, "forked_from_id")?
            .or_else(|| meta.get("history_base")?.get("thread_id")?.as_str());
        if from.is_some() || set("history_base") || set("forked_from_ordinal_exclusive") {
            bail!(
                "Cannot read codex session {session}: it continues session {} (a fork, or a \
                 session taken back to an earlier message), and ai does not read those yet: \
                 {path}.",
                from.unwrap_or("another")
            );
        }
        Ok(())
    }

    /// What the `response_item` record of `ordinal` at `at` makes, with whether it ends the
    /// assistant's turn. `summary` says the record's metadata marks it as a compaction's
    /// output.
    fn response(
        &mut self,
        at: &At,
        ordinal: u64,
        item: &Map<String, Value>,
        summary: bool,
    ) -> Result<Option<(Kind, bool)>> {
        let tag = text(at, "response_item", item, "type")?;
        let kind = match tag {
            "message" => return self.message(at, item, summary),
            "agent_message" => {
                const FIELDS: [&str; 7] = [
                    "type",
                    "id",
                    "author",
                    "recipient",
                    "content",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(at, tag, item, &FIELDS)?;
                let parts = list(at, tag, item, "content")?
                    .iter()
                    .map(|p| part(at, tag, p, &["input_text", "encrypted_content"]))
                    .collect::<Result<Vec<_>>>()?;
                Kind::Work {
                    from: text_of(at, tag, item, "author")?,
                    text: parts.join("\n"),
                }
            }
            "function_call" => {
                const FIELDS: [&str; 11] = [
                    "type",
                    "id",
                    "status",
                    "name",
                    "namespace",
                    "arguments",
                    "call_id",
                    "encrypted_content",
                    "encrypted_function_args",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(at, tag, item, &FIELDS)?;
                let arguments = text(at, tag, item, "arguments")?;
                let input = serde_json::from_str(arguments)
                    .unwrap_or_else(|_| Value::String(arguments.into()));
                self.call(
                    text_of(at, tag, item, "call_id")?,
                    name(at, tag, item)?,
                    input,
                )
            }
            "custom_tool_call" => {
                const FIELDS: [&str; 10] = [
                    "type",
                    "id",
                    "status",
                    "call_id",
                    "name",
                    "namespace",
                    "input",
                    "encrypted_content",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(at, tag, item, &FIELDS)?;
                let input = Value::String(text_of(at, tag, item, "input")?);
                self.call(
                    text_of(at, tag, item, "call_id")?,
                    name(at, tag, item)?,
                    input,
                )
            }
            "local_shell_call" => {
                const FIELDS: [&str; 8] = [
                    "type",
                    "id",
                    "call_id",
                    "status",
                    "action",
                    "encrypted_content",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(at, tag, item, &FIELDS)?;
                let id = match optional(at, tag, item, "call_id")? {
                    Some(id) => id,
                    None => optional(at, tag, item, "id")?.ok_or_else(|| {
                        anyhow!("{at}: a '{tag}' record has neither 'call_id' nor 'id'.")
                    })?,
                };
                let action = item.get("action").cloned().unwrap_or_default();
                self.call(id.into(), "local_shell".into(), action)
            }
            "tool_search_call" => {
                const FIELDS: [&str; 9] = [
                    "type",
                    "id",
                    "call_id",
                    "status",
                    "execution",
                    "arguments",
                    "encrypted_content",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(at, tag, item, &FIELDS)?;
                let id = match optional(at, tag, item, "call_id")? {
                    Some(id) => id.to_string(),
                    None => self.entry(ordinal),
                };
                self.searches.push(id.clone());
                let arguments = item.get("arguments").cloned().unwrap_or_default();
                self.call(id, "tool_search".into(), arguments)
            }
            // The provider runs the search, so no record gives its result.
            "web_search_call" => {
                const FIELDS: [&str; 7] = [
                    "type",
                    "id",
                    "status",
                    "action",
                    "encrypted_content",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(at, tag, item, &FIELDS)?;
                let id = match optional(at, tag, item, "id")? {
                    Some(id) => id.to_string(),
                    None => self.entry(ordinal),
                };
                let action = item.get("action").cloned().unwrap_or_default();
                self.call(id, "web_search".into(), action)
            }
            // The image itself, `result`, is not carried.
            "image_generation_call" => {
                const FIELDS: [&str; 8] = [
                    "type",
                    "id",
                    "status",
                    "revised_prompt",
                    "result",
                    "encrypted_content",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(at, tag, item, &FIELDS)?;
                let id = match optional(at, tag, item, "id")? {
                    Some(id) => id.to_string(),
                    None => self.entry(ordinal),
                };
                let input = json!({
                    "status": text(at, tag, item, "status")?,
                    "revised_prompt": optional(at, tag, item, "revised_prompt")?,
                });
                self.call(id, "image_generation".into(), input)
            }
            "function_call_output" => {
                const FIELDS: [&str; 8] = [
                    "type",
                    "id",
                    "call_id",
                    "name",
                    "namespace",
                    "output",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(at, tag, item, &FIELDS)?;
                let said = output(at, tag, item)?;
                match optional(at, tag, item, "call_id")? {
                    Some(id) => self.result(at, id, said)?,
                    // Passed over: context Codex hands the model in the form of a tool's
                    // output, under a `name` and no call: a hook's output it encrypted, a
                    // note on the token budget, an approved plan. No call asked for it.
                    None => return Ok(None),
                }
            }
            "custom_tool_call_output" => {
                const FIELDS: [&str; 7] = [
                    "type",
                    "id",
                    "call_id",
                    "name",
                    "output",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(at, tag, item, &FIELDS)?;
                let said = output(at, tag, item)?;
                self.result(at, text(at, tag, item, "call_id")?, said)?
            }
            "tool_search_output" => {
                const FIELDS: [&str; 8] = [
                    "type",
                    "id",
                    "call_id",
                    "status",
                    "execution",
                    "tools",
                    "internal_chat_message_metadata_passthrough",
                    "id_allocation",
                ];
                only(at, tag, item, &FIELDS)?;
                let tools = Value::from(list(at, tag, item, "tools")?).to_string();
                let id = match optional(at, tag, item, "call_id")? {
                    Some(id) => id.to_string(),
                    // An output that names no call answers the newest search still open.
                    None => self.searches.last().cloned().ok_or_else(|| {
                        anyhow!("{at}: a '{tag}' record answers no tool search before it.")
                    })?,
                };
                let kind = self.result(at, &id, tools)?;
                self.searches.retain(|open| *open != id);
                kind
            }
            // Passed over: the model's reasoning, as a summary and as content only the
            // provider can read. The neutral model has no kind for it.
            "reasoning" => return Ok(None),
            // Passed over: the tools declared to the model.
            "additional_tools" => return Ok(None),
            // Passed over: the provider's summary of a compacted context, which only it
            // can read. The `compacted` record marks the compaction.
            "compaction" | "compaction_summary" | "context_compaction" => return Ok(None),
            // Passed over: a setting of the request, how much the model reasons.
            "configuration_update" => return Ok(None),
            other => return Err(unknown(at, "response item type", other)),
        };
        Ok(Some((kind, false)))
    }

    /// What the `message` response item `message` at `at` makes: the user's words, the
    /// assistant's words, the marker of a compaction's `summary`, or nothing for a message
    /// Codex injected.
    fn message(
        &self,
        at: &At,
        message: &Map<String, Value>,
        summary: bool,
    ) -> Result<Option<(Kind, bool)>> {
        const TAG: &str = "message";
        const FIELDS: [&str; 9] = [
            "type",
            "id",
            "role",
            "content",
            "phase",
            "status",
            "encrypted_content",
            "internal_chat_message_metadata_passthrough",
            "id_allocation",
        ];
        const PARTS: [&str; 4] = ["input_text", "input_image", "input_audio", "output_text"];
        only(at, TAG, message, &FIELDS)?;
        let parts = list(at, TAG, message, "content")?
            .iter()
            .map(|p| part(at, TAG, p, &PARTS))
            .collect::<Result<Vec<_>>>()?;
        let phase = optional(at, TAG, message, "phase")?;
        if let Some(other) =
            phase.filter(|p| !matches!(*p, "commentary" | "partial_answer" | "final_answer"))
        {
            return Err(unknown(at, "phase", other));
        }
        match text(at, TAG, message, "role")? {
            // The assistant's words, whatever labels they carry: Codex labels none of them.
            // A message Codex delivered to the user through a tool is written as one of
            // these too, and reads as one.
            "assistant" => {
                // The summary a compaction made on this machine: the model's words, and not
                // said to the user.
                if summary {
                    return Ok(Some((Kind::Marker(Marker::Summary), false)));
                }
                let mut said = parts.concat();
                if said.trim().is_empty() {
                    if optional(at, TAG, message, "encrypted_content")?.is_none() {
                        return Ok(None);
                    }
                    said = ENCRYPTED.into();
                }
                Ok(Some((Kind::Text(said), phase == Some("final_answer"))))
            }
            // Injected, whatever its labels: the developer role is never the user typing. It
            // holds the instructions, the permissions, notes on tools, and a hook's output.
            "developer" => {
                let sources = sources(at, message, parts.len())?;
                match sources.iter().position(|s| *s == Source::User) {
                    Some(i) => bail!(
                        "{at}: part {} of a developer message is labelled as the user's words, \
                         which Codex gives only a user message.",
                        i + 1
                    ),
                    None => Ok(None),
                }
            }
            // The user's words are the parts Codex labels as theirs; every other part of the
            // message is injected, and a message with none of theirs makes no item.
            "user" => {
                let sources = sources(at, message, parts.len())?;
                if let Some(i) = sources.iter().position(|s| *s == Source::Unknown) {
                    bail!(
                        "{at}: part {} of a user message has no source label, so ai cannot tell \
                         the user's words from injected text. Codex {} started this session.",
                        i + 1,
                        self.version
                    );
                }
                let words: Vec<String> = parts
                    .into_iter()
                    .zip(&sources)
                    .filter(|(_, s)| **s == Source::User)
                    .map(|(part, _)| part)
                    .collect();
                Ok((!words.is_empty()).then(|| (Kind::User(words.join("\n")), false)))
            }
            other => Err(unknown(at, "role", other)),
        }
    }

    /// The tool call `id`, kept so that its output can be told as its own.
    fn call(&mut self, id: String, name: String, input: Value) -> Kind {
        self.calls.insert(id.clone());
        Kind::ToolCall { id, name, input }
    }

    /// The output `output` of the tool call `id`; an error unless a record before it made the
    /// call, as records are then missing. Whether the tool failed is not in the file.
    fn result(&self, at: &At, id: &str, output: String) -> Result<Kind> {
        if !self.calls.contains(id) {
            bail!("{at}: the output of tool call '{id}', which no record before it made.");
        }
        Ok(Kind::ToolResult {
            id: id.into(),
            output,
            is_error: false,
        })
    }
}

/// The text field `key` of a `record` record at `at`, owned.
fn text_of(at: &At, record: &str, fields: &Map<String, Value>, key: &str) -> Result<String> {
    text(at, record, fields, key).map(String::from)
}

/// The name of the tool the call record `call` at `at` runs: its `name`, after its
/// `namespace` and a dot when it has one, as a tool of an MCP server or of Codex's
/// collaboration tools does.
fn name(at: &At, record: &str, call: &Map<String, Value>) -> Result<String> {
    let name = text(at, record, call, "name")?;
    Ok(match optional(at, record, call, "namespace")? {
        Some(namespace) => format!("{namespace}.{name}"),
        None => name.into(),
    })
}

/// What the `output` of the output record `item` at `at` says: its text, or its content
/// parts, a line each.
fn output(at: &At, record: &str, item: &Map<String, Value>) -> Result<String> {
    const PARTS: [&str; 4] = [
        "input_text",
        "input_image",
        "input_audio",
        "encrypted_content",
    ];
    match item.get("output") {
        Some(Value::String(text)) => Ok(text.clone()),
        Some(Value::Array(parts)) => Ok(parts
            .iter()
            .map(|p| part(at, record, p, &PARTS))
            .collect::<Result<Vec<_>>>()?
            .join("\n")),
        _ => bail!("{at}: a '{record}' record has no 'output' of text or of content parts."),
    }
}

/// What the `event_msg` record `event` at `at` makes: the marker of a turn the user stopped,
/// and nothing else. Codex writes an event for its own screen, and what one tells of the
/// conversation a `response_item` record tells too.
fn event(at: &At, event: &Map<String, Value>) -> Result<Option<Kind>> {
    let tag = text(at, "event_msg", event, "type")?;
    match tag {
        // Passed over: where a turn of Codex's starts and ends. A turn of the neutral model
        // opens at a message and ends at the assistant's final answer, which that message's
        // own record tells; this record comes after it, too late to change an item.
        "task_started" | "turn_started" | "task_complete" | "turn_complete" => Ok(None),
        "turn_aborted" => {
            const FIELDS: [&str; 9] = [
                "type",
                "turn_id",
                "root_turn_id",
                "client_turn_id",
                "reason",
                "error",
                "started_at",
                "completed_at",
                "duration_ms",
            ];
            only(at, tag, event, &FIELDS)?;
            match text(at, tag, event, "reason")? {
                "interrupted" => Ok(Some(Kind::Marker(Marker::Interrupt))),
                // Passed over: Codex ended the turn itself, for a task that replaced it, a
                // review that ended or a budget it reached. The user stopped nothing.
                "replaced" | "review_ended" | "budget_limited" => Ok(None),
                other => Err(unknown(at, "reason of a 'turn_aborted' event", other)),
            }
        }
        "item_completed" => {
            let item = event.get("item").and_then(Value::as_object);
            let Some(kind) = item.and_then(|i| i.get("type")).and_then(Value::as_str) else {
                bail!("{at}: an 'item_completed' event has no item with a type.");
            };
            match kind {
                // Passed over: what Codex's screen shows of something a `response_item`
                // record holds as the model saw it: a message, the reasoning, a tool call
                // and its output, a compaction.
                "UserMessage"
                | "AgentMessage"
                | "Plan"
                | "Reasoning"
                | "HookPrompt"
                | "FunctionCallOutput"
                | "CommandExecution"
                | "FileChange"
                | "McpToolCall"
                | "DynamicToolCall"
                | "CollabAgentToolCall"
                | "WebSearch"
                | "ImageView"
                | "ImageGeneration"
                | "Extension"
                | "ContextCompaction" => Ok(None),
                // Passed over: notes that a subagent started or finished, and that a review
                // began or ended. Neither is said by the user or the assistant.
                "SubAgentActivity" | "EnteredReviewMode" | "ExitedReviewMode" => Ok(None),
                other => Err(unknown(at, "turn item type", other)),
            }
        }
        // Passed over: token counts and rate limits.
        "token_count" | "raw_response_completed" => Ok(None),
        // Passed over: the settings a turn runs under.
        "thread_settings_applied" => Ok(None),
        // Passed over: the goal the user set the session, which the neutral model has no
        // kind for.
        "thread_goal_updated" => Ok(None),
        // Refused: the last turns were taken back. Read on, they would show as said.
        "thread_rolled_back" => bail!(
            "{at}: a 'thread_rolled_back' event, which takes back turns before it, and which \
             ai cannot read."
        ),
        other => Err(unknown(at, "event type", other)),
    }
}

/// `version` as `major.minor.patch`, whatever follows the patch's digits; `None` unless it is
/// three numbers.
fn version_of(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.splitn(3, '.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?;
    let digits = patch.bytes().take_while(u8::is_ascii_digit).count();
    Some((major, minor, patch[..digits].parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::model::{Tree, turns};

    const SESSION: &str = "0199c0de-0001-7000-8000-00000000c0de";

    /// The path the rollout files built in these tests are read as.
    const PATH: &str = "/codex/rollout.jsonl";

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/codex")
            .join(name)
    }

    fn load(name: &str) -> Vec<Item> {
        items(SESSION, &fixture(name)).unwrap()
    }

    /// The first record of a session of its own that Codex `version` started.
    fn meta(version: &str) -> Value {
        json!({"type": "session_meta", "payload": {
            "id": SESSION, "session_id": SESSION, "cwd": "/work/app", "cli_version": version,
            "source": "cli", "history_mode": "paginated",
        }})
    }

    /// `records` as a rollout file's text, each with the next ordinal and a timestamp unless
    /// it has its own.
    fn numbered(records: &[Value]) -> String {
        let line = |(i, record): (usize, &Value)| {
            let mut record = record.clone();
            let fields = record.as_object_mut().unwrap();
            fields.entry("ordinal").or_insert(i.into());
            let at = format!("2026-12-12T10:00:{:02}.000Z", i % 60);
            fields.entry("timestamp").or_insert(at.into());
            format!("{record}\n")
        };
        records.iter().enumerate().map(line).collect()
    }

    /// The text of a rollout file Codex 0.177.3 started, holding `records` after its first.
    fn rollout(records: &[Value]) -> String {
        numbered(&[&[meta("0.177.3")], records].concat())
    }

    fn read_text(text: &str) -> Result<Vec<Item>> {
        parse(SESSION, Path::new(PATH), text.as_bytes())
    }

    /// The items of a rollout file that holds `records` after its first.
    fn made(records: &[Value]) -> Vec<Item> {
        read_text(&rollout(records)).unwrap()
    }

    /// Why a rollout file that holds `records` after its first is not read.
    fn refused(records: &[Value]) -> String {
        read_text(&rollout(records)).unwrap_err().to_string()
    }

    fn item(payload: Value) -> Value {
        json!({"type": "response_item", "payload": payload})
    }

    fn event(payload: Value) -> Value {
        json!({"type": "event_msg", "payload": payload})
    }

    /// A message of `role` whose parts are each a text and the provenance Codex labels it
    /// with; a part with "" has no label.
    fn message(role: &str, parts: &[(&str, &str)]) -> Value {
        let content: Vec<Value> = parts
            .iter()
            .map(|(text, _)| json!({"type": "input_text", "text": text}))
            .collect();
        let labels: Vec<Value> = parts
            .iter()
            .map(|&(_, from)| match from {
                "" => json!({}),
                from => json!({"provenance": {"type": from}}),
            })
            .collect();
        item(json!({
            "type": "message", "role": role, "content": content,
            "internal_chat_message_metadata_passthrough": {"content_item_metadata": labels},
        }))
    }

    fn prompt(text: &str) -> Value {
        message("user", &[(text, "user")])
    }

    fn answer(text: &str, phase: Option<&str>) -> Value {
        let mut message = json!({
            "type": "message", "role": "assistant",
            "content": [{"type": "output_text", "text": text}],
        });
        if let Some(phase) = phase {
            message["phase"] = phase.into();
        }
        item(message)
    }

    fn call(id: &str) -> Value {
        item(
            json!({"type": "function_call", "name": "exec_command", "arguments": "{}",
                    "call_id": id}),
        )
    }

    fn output(id: &str) -> Value {
        item(json!({"type": "function_call_output", "call_id": id, "output": "done"}))
    }

    /// `ordinal kind` per item, `!` after one that ends the turn. Each item is of this session
    /// and hangs on the one before it.
    fn shape(items: &[Item]) -> Vec<String> {
        let mut before = None;
        items
            .iter()
            .map(|i| {
                assert_eq!(i.parent.as_ref(), before, "{}", i.id.entry);
                before = Some(&i.id);
                assert_eq!((&*i.id.harness, &*i.id.session), ("codex", SESSION));
                let ordinal = i.id.entry.strip_prefix(&format!("{SESSION}.")).unwrap();
                let kind = match &i.kind {
                    Kind::User(_) => "user".to_string(),
                    Kind::Work { .. } => "work".into(),
                    Kind::Text(_) => "text".into(),
                    Kind::ToolCall { .. } => "call".into(),
                    Kind::ToolResult { .. } => "result".into(),
                    Kind::Marker(m) => format!("{m:?}").to_lowercase(),
                };
                format!("{ordinal} {kind}{}", if i.ends_turn { "!" } else { "" })
            })
            .collect()
    }

    /// `text`, a rollout file's, without the records `drop` picks, the rest numbered anew.
    fn without(text: &str, drop: impl Fn(&Value) -> bool) -> String {
        let kept: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|v| !drop(v))
            .map(|mut v| {
                v.as_object_mut().unwrap().remove("ordinal");
                v
            })
            .collect();
        numbered(&kept)
    }

    #[test]
    fn a_plain_turn_reads_to_the_prompt_and_the_answer() {
        let items = load("plain.jsonl");
        assert_eq!(shape(&items), ["9 user", "12 text!"]);
        assert_eq!(
            items[0].kind,
            Kind::User("Which port does the server use?".into())
        );
        assert_eq!(items[1].kind, Kind::Text("It listens on port 8000.".into()));
        assert_eq!(
            items[0].id,
            SourceId {
                harness: "codex".into(),
                session: SESSION.into(),
                entry: format!("{SESSION}.9"),
            }
        );
        assert_eq!(items[0].parent, None);
        assert_eq!(
            items[1].ts,
            "2026-12-12T10:00:12Z".parse::<Timestamp>().unwrap()
        );
    }

    #[test]
    fn a_resumed_session_reads_on_in_the_same_file() {
        assert_eq!(
            shape(&load("resume.jsonl")),
            ["4 user", "6 text!", "11 user", "12 text", "13 text!"]
        );
    }

    #[test]
    fn records_that_are_no_conversation_make_no_item() {
        assert_eq!(load("passed-over.jsonl"), []);
    }

    #[test]
    fn a_record_ai_does_not_know_stops_the_read_and_is_named() {
        let at = format!("{PATH}, line 2 (ordinal 1)");
        let unknown = |record: Value, what: &str| {
            assert_eq!(
                refused(&[record]),
                format!("{at}: ai does not know the {what}.")
            );
        };
        unknown(
            json!({"type": "mystery", "payload": {}}),
            "record type 'mystery'",
        );
        unknown(
            item(json!({"type": "mystery"})),
            "response item type 'mystery'",
        );
        unknown(
            item(json!({"type": "compaction_trigger"})),
            "response item type 'compaction_trigger'",
        );
        unknown(event(json!({"type": "mystery"})), "event type 'mystery'");
        unknown(
            event(json!({"type": "user_message", "message": "hi"})),
            "event type 'user_message'",
        );
        unknown(
            event(json!({"type": "item_completed", "item": {"type": "Mystery"}})),
            "turn item type 'Mystery'",
        );
        unknown(message("system", &[("hi", "user")]), "role 'system'");
        unknown(
            item(json!({"type": "message", "role": "assistant", "phase": "aside", "content": []})),
            "phase 'aside'",
        );
        unknown(
            item(json!({"type": "message", "role": "assistant",
                        "content": [{"type": "refusal", "refusal": "no"}]})),
            "content type of a 'message' record 'refusal'",
        );
        assert_eq!(
            refused(&[json!({"type": "realtime_item", "payload": {}})]),
            format!(
                "{at}: a 'realtime_item' record, of a spoken conversation, which ai cannot read."
            )
        );
        assert_eq!(
            refused(&[event(json!({"type": "thread_rolled_back", "num_turns": 1}))]),
            format!(
                "{at}: a 'thread_rolled_back' event, which takes back turns before it, and which \
                 ai cannot read."
            )
        );
        let e = read_text(&format!("{}[1, 2]\n", rollout(&[]))).unwrap_err();
        assert_eq!(
            e.to_string(),
            format!("{PATH}, line 2: the line is JSON, and no record.")
        );
    }

    #[test]
    fn the_conversation_comes_from_response_items_alone() {
        let text = fs::read_to_string(fixture("plain.jsonl")).unwrap();
        let kinds = |text: &str| -> Vec<Kind> {
            let items = read_text(text).unwrap();
            items.into_iter().map(|i| i.kind).collect()
        };
        let all = kinds(&text);
        assert_eq!(all.len(), 2);
        let events = without(&text, |v| v["payload"]["type"] == "item_completed");
        assert_eq!(kinds(&events), all, "the events add nothing");
        let twins = without(&text, |v| {
            v["payload"]["type"] == "message" && v["payload"]["role"] != "developer"
        });
        assert_eq!(kinds(&twins), [], "and make nothing alone");
    }

    #[test]
    fn only_a_part_codex_labels_as_the_users_is_their_words() {
        assert_eq!(
            made(&[prompt("Go on.")])[0].kind,
            Kind::User("Go on.".into())
        );
        for from in [
            "agents_md",
            "skills",
            "developer_instructions",
            "harness",
            "tool",
        ] {
            assert_eq!(made(&[message("user", &[("Go on.", from)])]), [], "{from}");
        }
        let labelled = |provenance: Value| {
            item(json!({
                "type": "message", "role": "user",
                "content": [{"type": "input_text", "text": "Go on."}],
                "internal_chat_message_metadata_passthrough": {
                    "content_item_kinds": ["a.kind.of.the.future"],
                    "content_item_metadata": [{"provenance": provenance}],
                },
            }))
        };
        for provenance in [
            json!({"type": "harness", "hook": true}),
            json!({"type": "harness", "hook": false}),
            json!({"type": "tool", "namespace": "collaboration"}),
            json!({"type": "developer_instructions", "from_additional_requirements": true}),
        ] {
            assert_eq!(made(&[labelled(provenance.clone())]), [], "{provenance}");
        }
        assert_eq!(
            made(&[labelled(json!({"type": "user"}))])[0].kind,
            Kind::User("Go on.".into()),
            "a kind ai has not seen changes nothing"
        );
        assert_eq!(
            refused(&[labelled(json!({"type": "oracle"}))]),
            format!("{PATH}, line 2 (ordinal 1): ai does not know the provenance 'oracle'.")
        );
    }

    #[test]
    fn a_message_of_mixed_parts_gives_the_users_parts() {
        let mixed = message(
            "user",
            &[
                ("First.", "user"),
                ("[cut to fit]", "harness"),
                ("Last.", "user"),
            ],
        );
        assert_eq!(made(&[mixed])[0].kind, Kind::User("First.\nLast.".into()));
        let pictured = item(json!({
            "type": "message", "role": "user",
            "content": [
                {"type": "input_text", "text": "What is this?"},
                {"type": "input_image", "image_url": "data:image/png;base64,AAAA"},
                {"type": "input_audio", "file_id": "file_1"},
            ],
            "internal_chat_message_metadata_passthrough": {"content_item_metadata": [
                {"provenance": {"type": "user"}},
                {"provenance": {"type": "user"}},
                {"provenance": {"type": "user"}},
            ]},
        }));
        assert_eq!(
            made(&[pictured])[0].kind,
            Kind::User("What is this?\n[image]\n[audio]".into())
        );
    }

    #[test]
    fn the_label_tells_the_users_words_and_the_text_never_does() {
        let looks_injected = "<turn_aborted>I typed this myself.</turn_aborted>";
        assert_eq!(
            made(&[prompt(looks_injected)])[0].kind,
            Kind::User(looks_injected.into())
        );
        assert_eq!(made(&[message("user", &[("Fix the bug.", "harness")])]), []);
        assert_eq!(
            made(&[message("developer", &[("Fix the bug.", "harness")])]),
            []
        );
    }

    #[test]
    fn a_user_message_without_a_label_is_refused() {
        let at = format!("{PATH}, line 2 (ordinal 1)");
        let why = |part: usize| {
            format!(
                "{at}: part {part} of a user message has no source label, so ai cannot tell the \
                 user's words from injected text. Codex 0.177.3 started this session."
            )
        };
        let bare = item(json!({
            "type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "Go on."}],
        }));
        assert_eq!(refused(&[bare]), why(1));
        let short = item(json!({
            "type": "message", "role": "user",
            "content": [{"type": "input_text", "text": "One."}, {"type": "input_text", "text": "Two."}],
            "internal_chat_message_metadata_passthrough": {
                "content_item_metadata": [{"provenance": {"type": "user"}}],
            },
        }));
        assert_eq!(refused(&[short]), why(2));
        assert_eq!(
            refused(&[message("user", &[("One.", "user"), ("Two.", "unknown")])]),
            why(2)
        );
        assert_eq!(
            refused(&[message("user", &[("One.", "user_configured")])]),
            why(1)
        );
        assert_eq!(refused(&[message("user", &[("One.", "")])]), why(1));
        assert_eq!(
            refused(&[message("user", &[("One.", "harness"), ("Two.", "")])]),
            why(2),
            "a message that is otherwise injected"
        );
    }

    #[test]
    fn the_assistant_and_the_developer_need_no_label() {
        let developer = item(json!({
            "type": "message", "role": "developer",
            "content": [{"type": "input_text", "text": "Be brief."}],
        }));
        let items = made(&[
            developer,
            message("developer", &[("Be brief.", "unknown")]),
            answer("Fine.", None),
        ]);
        assert_eq!(shape(&items), ["3 text"]);
        assert_eq!(
            refused(&[message(
                "developer",
                &[("Be brief.", "harness"), ("Go on.", "user")]
            )]),
            format!(
                "{PATH}, line 2 (ordinal 1): part 2 of a developer message is labelled as the \
                 user's words, which Codex gives only a user message."
            )
        );
    }

    #[test]
    fn a_session_is_read_only_if_codex_0_177_or_later_started_it() {
        let started = |version: &str| {
            read_text(&numbered(&[meta(version), prompt("Go on.")]))
                .map(|items| items.len())
                .map_err(|e| e.to_string())
        };
        for version in [
            "0.177.0",
            "0.177.3",
            "0.178.0-alpha.1",
            "1.0.0",
            "0.200.12+build",
        ] {
            assert_eq!(started(version), Ok(1), "{version}");
        }
        for version in ["0.176.9", "0.165.0", "0.0.0", "nightly", "0.177", ""] {
            assert_eq!(
                started(version),
                Err(format!(
                    "Cannot read codex session {SESSION}: Codex {version} started it, and ai \
                     reads Codex sessions started by 0.177.0 or later, which label where each \
                     part of a message came from: {PATH}."
                )),
                "{version}"
            );
        }
        let resumed = read_text(&numbered(&[
            meta("0.150.0"),
            item(json!({"type": "message", "role": "user",
                        "content": [{"type": "input_text", "text": "An old prompt."}]})),
            prompt("A prompt the new Codex labelled."),
        ]));
        assert!(
            resumed
                .unwrap_err()
                .to_string()
                .contains("Codex 0.150.0 started it"),
            "an old session a new Codex resumed keeps the version that started it"
        );
    }

    #[test]
    fn the_first_record_is_checked_before_any_other() {
        let with = |change: &dyn Fn(&mut Map<String, Value>)| {
            let mut first = meta("0.177.3");
            change(first["payload"].as_object_mut().unwrap());
            let text = numbered(&[first, json!({"type": "mystery", "payload": {}})]);
            read_text(&text).unwrap_err().to_string()
        };
        let legacy = format!(
            "Cannot read codex session {SESSION}: its history mode is 'legacy', and ai reads \
             only 'paginated' rollouts, whose lines are numbered: {PATH}."
        );
        assert_eq!(with(&|m| m["history_mode"] = "legacy".into()), legacy);
        assert_eq!(with(&|m| drop(m.remove("history_mode"))), legacy);
        let other = "0199c0de-0000-7000-8000-00000000aaaa";
        assert_eq!(
            with(&|m| m["id"] = other.into()),
            format!("{PATH} belongs to codex session {other}, not {SESSION}.")
        );
        assert_eq!(
            read_text(&numbered(&[prompt("Go on.")]))
                .unwrap_err()
                .to_string(),
            format!(
                "{PATH}, line 1 (ordinal 0): the first record of a rollout file is a 'session_meta', \
                 not a 'response_item'."
            )
        );
        let e = read_text("not json\n").unwrap_err().to_string();
        assert!(
            e.starts_with(&format!(
                "{PATH}, line 1: the first line of a rollout file is no JSON: "
            )),
            "{e}"
        );
        let legacy_line = r#"{"timestamp":"2026-12-12T10:00:00.000Z","type":"session_meta","payload":{"id":"0199c0de-0001-7000-8000-00000000c0de","cli_version":"0.177.3"}}"#;
        assert_eq!(
            read_text(&format!("{legacy_line}\n"))
                .unwrap_err()
                .to_string(),
            legacy,
            "a file without ordinals is told as legacy"
        );
    }

    #[test]
    fn the_assistants_turn_ends_at_its_final_answer() {
        let items = made(&[
            event(json!({"type": "task_started", "turn_id": "t1"})),
            prompt("Go on."),
            answer("Looking.", Some("commentary")),
            answer("Half of it.", Some("partial_answer")),
            answer("No phase.", None),
            answer("", Some("final_answer")),
            answer("Done.", Some("final_answer")),
            event(json!({"type": "task_complete", "turn_id": "t1", "last_agent_message": "Done."})),
            event(json!({"type": "turn_started", "turn_id": "t2"})),
            event(json!({"type": "turn_complete", "turn_id": "t2"})),
        ]);
        assert_eq!(
            shape(&items),
            ["2 user", "3 text", "4 text", "5 text", "7 text!"],
            "an answer of no text makes no item"
        );
    }

    #[test]
    fn turns_open_at_a_prompt_and_at_another_agents_message() {
        let agent = item(json!({
            "type": "agent_message", "author": "/root/reviewer", "recipient": "/root",
            "content": [{"type": "input_text", "text": "Reviewed."}],
        }));
        let items = made(&[
            prompt("Run the tests."),
            call("c1"),
            output("c1"),
            answer("They pass.", Some("final_answer")),
            prompt("Now lint."),
            call("c2"),
            prompt("And format, while you are there."),
            output("c2"),
            answer("Linted and formatted.", Some("final_answer")),
            agent,
            answer("The reviewer is done.", Some("final_answer")),
        ]);
        let tree = Tree::new(items);
        assert_eq!(tree.tips(), [10], "one branch");
        let path = tree.path(10);
        let spans: Vec<_> = turns(&path)
            .iter()
            .map(|t| (t.span.clone(), t.closed, t.reply))
            .collect();
        assert_eq!(
            spans,
            [
                (0..4, true, Some(3)),
                (4..6, true, None),
                (6..9, true, Some(8)),
                (9..11, true, Some(10)),
            ],
            "a prompt typed while the assistant works opens a turn of its own"
        );
        assert!(!turns(&path[..3])[0].closed, "no final answer yet");
    }

    #[test]
    fn a_turn_the_user_stopped_is_marked_where_codex_says_so() {
        let items = load("interrupt.jsonl");
        assert_eq!(
            shape(&items),
            [
                "2 user",
                "3 call",
                "5 interrupt",
                "7 user",
                "8 text",
                "11 user",
                "12 text!"
            ],
            "the note Codex leaves the model makes no item, nor does a turn another replaced"
        );
        assert_eq!(items[2].kind, Kind::Marker(Marker::Interrupt));
        assert_eq!(
            refused(&[event(json!({"type": "turn_aborted", "reason": "bored"}))]),
            format!(
                "{PATH}, line 2 (ordinal 1): ai does not know the reason of a 'turn_aborted' \
                 event 'bored'."
            )
        );
    }

    #[test]
    fn tool_calls_and_their_outputs_read_in_file_order() {
        let items = load("tools.jsonl");
        assert_eq!(
            shape(&items),
            [
                "3 user",
                "5 call",
                "7 result",
                "8 call",
                "9 call",
                "10 result",
                "11 result",
                "13 call",
                "14 result",
                "15 call",
                "16 call",
                "17 result",
                "18 call",
                "19 call",
                "38 text!",
            ],
            "reasoning, an output no call asked for and Codex's own view of each make no item"
        );
        let call = |i: usize| match &items[i].kind {
            Kind::ToolCall { id, name, input } => (id.as_str(), name.as_str(), input.clone()),
            other => panic!("{other:?}"),
        };
        let result = |i: usize| match &items[i].kind {
            Kind::ToolResult {
                id,
                output,
                is_error: false,
            } => (id.as_str(), output.as_str()),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            call(1),
            ("call_1", "exec", json!("text(await sh(\"rg PORT\"))"))
        );
        assert_eq!(
            result(2),
            (
                "call_1",
                "src/config.rs:1:pub const PORT: u16 = 8000;\n[image]\n[audio]\n[encrypted]"
            )
        );
        assert_eq!(
            call(3),
            (
                "call_2",
                "exec_command",
                json!({"cmd": "cat src/config.rs"})
            )
        );
        assert_eq!(
            call(4),
            ("call_3", "mcp__docs.search", json!("port, in the docs")),
            "a namespace goes before the name, and arguments that are no JSON stay text"
        );
        assert_eq!(result(5), ("call_2", "pub const PORT: u16 = 8000;"));
        assert_eq!(result(6), ("call_3", "No results."));
        let (id, name, action) = call(7);
        assert_eq!((id, name), ("call_4", "local_shell"));
        assert_eq!(action["command"], json!(["ls"]));
        assert_eq!(result(8), ("call_4", "Cargo.toml\nsrc"));
        assert_eq!(
            call(9),
            (
                "ws_1",
                "web_search",
                json!({"type": "search", "query": "rust const port"})
            )
        );
        let search = format!("{SESSION}.16");
        assert_eq!(
            call(10),
            (
                search.as_str(),
                "tool_search",
                json!({"query": "apply a patch"})
            ),
            "a call without an id is named by its record"
        );
        assert_eq!(result(11), (search.as_str(), r#"[{"name":"apply_patch"}]"#));
        assert_eq!(
            call(12),
            (
                "ig_1",
                "image_generation",
                json!({"status": "completed", "revised_prompt": "A harbour at dawn."})
            )
        );
        assert_eq!(call(13).0, "call_5", "a call no output answers");
    }

    #[test]
    fn an_output_needs_the_call_it_answers() {
        let at = format!("{PATH}, line 2 (ordinal 1)");
        assert_eq!(
            refused(&[output("c9")]),
            format!("{at}: the output of tool call 'c9', which no record before it made.")
        );
        let found = item(json!({"type": "tool_search_output", "status": "completed",
                                "execution": "client", "tools": []}));
        assert_eq!(
            refused(std::slice::from_ref(&found)),
            format!("{at}: a 'tool_search_output' record answers no tool search before it.")
        );
        let search = |id: Value| {
            item(
                json!({"type": "tool_search_call", "call_id": id, "execution": "client",
                        "arguments": {}}),
            )
        };
        let named = item(json!({"type": "tool_search_output", "call_id": "s1",
                                "status": "completed", "execution": "client", "tools": []}));
        let items = made(&[
            search("s1".into()),
            search(Value::Null),
            named,
            found.clone(),
        ]);
        let ids: Vec<&str> = items
            .iter()
            .map(|i| match &i.kind {
                Kind::ToolCall { id, .. } | Kind::ToolResult { id, .. } => id.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        let second = format!("{SESSION}.2");
        assert_eq!(ids, ["s1", second.as_str(), "s1", second.as_str()]);
        assert!(
            refused(&[search("s1".into()), found.clone(), found])
                .contains("answers no tool search"),
            "an output answers one search"
        );
        let unnamed = item(json!({"type": "local_shell_call", "status": "completed",
                                  "action": {"type": "exec", "command": ["ls"]}}));
        assert_eq!(
            refused(&[unnamed]),
            format!("{at}: a 'local_shell_call' record has neither 'call_id' nor 'id'.")
        );
    }

    #[test]
    fn a_compaction_is_marked_and_the_conversation_reads_on() {
        let items = load("compaction.jsonl");
        assert_eq!(
            shape(&items),
            [
                "3 user",
                "4 text!",
                "7 summary",
                "8 compaction",
                "14 user",
                "15 text!"
            ],
            "the history a compaction keeps for the model makes no item"
        );
        assert_eq!(items[4].kind, Kind::User("And the risks?".into()));
    }

    #[test]
    fn a_subagents_file_and_a_forks_are_refused() {
        let parent = "0199c0de-0000-7000-8000-00000000aaaa";
        let why = |name: &str| items(SESSION, &fixture(name)).unwrap_err().to_string();
        assert_eq!(
            why("subagent.jsonl"),
            format!(
                "Cannot read codex session {SESSION}: it is a subagent of session {parent}, and \
                 ai does not read Codex subagent sessions yet: {}.",
                fixture("subagent.jsonl").display()
            )
        );
        assert_eq!(
            why("fork.jsonl"),
            format!(
                "Cannot read codex session {SESSION}: it continues session {parent} (a fork, or \
                 a session taken back to an earlier message), and ai does not read those yet: {}.",
                fixture("fork.jsonl").display()
            )
        );
        let with = |field: &str, value: Value| {
            let mut first = meta("0.177.3");
            first["payload"][field] = value;
            read_text(&numbered(&[first])).unwrap_err().to_string()
        };
        assert!(
            with("source", json!({"subagent": "review"})).contains("it is a subagent's session")
        );
        assert!(with("subagent_history_start_ordinal", 4.into()).contains("a subagent's session"));
        assert!(with("forked_from_id", parent.into()).contains("it continues session"));
        let base = json!({"thread_id": SESSION, "end_ordinal_exclusive": 9, "end_byte_offset": 9});
        assert!(
            with("history_base", base).contains(&format!("it continues session {SESSION} ")),
            "the file a session goes on in once it is taken back"
        );
        assert_eq!(
            refused(&[meta("0.177.3")]),
            format!(
                "{PATH}, line 2 (ordinal 1): a second 'session_meta' record, which only a file \
                 that copies another session's history holds."
            )
        );
    }

    #[test]
    fn messages_between_agents_open_turns_and_no_subagent_is_read() {
        let path = fixture("agents.jsonl");
        let transcript = read(SESSION, &path).unwrap();
        assert!(transcript.agents.is_empty());
        assert_eq!(
            shape(&transcript.items),
            [
                "2 user", "3 call", "4 result", "7 call", "8 result", "9 text!", "12 work",
                "14 text!", "17 work", "18 work", "19 work",
            ]
        );
        let work = |i: usize| match &transcript.items[i].kind {
            Kind::Work { from, text } => (from.as_str(), text.as_str()),
            other => panic!("{other:?}"),
        };
        assert!(matches!(
            &transcript.items[1].kind,
            Kind::ToolCall { name, .. } if name == "collaboration.spawn_agent"
        ));
        assert_eq!(
            work(6),
            ("/root/reviewer", "The parser drops a trailing comma.")
        );
        assert_eq!(
            work(8),
            (
                "/root/reviewer",
                "type: report\nfrom: /root/reviewer\n[encrypted]"
            ),
            "a part only the provider can read is told, not hidden"
        );
        assert_eq!(work(9), ("/root/reviewer", "All done."));
        assert_eq!(work(10), ("/root/reviewer", "[encrypted]"));
    }

    #[test]
    fn an_answer_only_the_provider_can_read_is_told() {
        let sealed = item(
            json!({"type": "message", "role": "assistant", "content": [],
                                 "encrypted_content": "gAAAAB", "phase": "final_answer"}),
        );
        let items = made(&[prompt("Go on."), sealed]);
        assert_eq!(shape(&items), ["1 user", "2 text!"]);
        assert_eq!(items[1].kind, Kind::Text("[encrypted]".into()));
    }

    #[test]
    fn a_field_ai_does_not_know_stops_the_read_where_it_could_hold_words() {
        let at = format!("{PATH}, line 2 (ordinal 1)");
        let mut top = prompt("Go on.");
        top["annotations"] = json!({});
        assert_eq!(
            refused(&[top]),
            format!("{at}: ai does not know the field 'annotations' of a 'response_item' record.")
        );
        let mut meta_on_event = event(json!({"type": "token_count"}));
        meta_on_event["metadata"] = json!({});
        assert_eq!(
            refused(&[meta_on_event]),
            format!("{at}: ai does not know the field 'metadata' of a 'event_msg' record.")
        );
        let mut extra = prompt("Go on.");
        extra["payload"]["attachments"] = json!([]);
        assert_eq!(
            refused(&[extra]),
            format!("{at}: ai does not know the field 'attachments' of a 'message' record.")
        );
        let mut part = prompt("Go on.");
        part["payload"]["content"][0]["hidden"] = "more".into();
        assert_eq!(
            refused(&[part]),
            format!(
                "{at}: ai does not know the field 'hidden' of a 'input_text' part of a 'message' \
                 record."
            )
        );
        let mut called = call("c1");
        called["payload"]["attachments"] = json!([]);
        assert!(refused(&[called]).contains("the field 'attachments' of a 'function_call' record"));
        let aborted = event(json!({"type": "turn_aborted", "reason": "interrupted", "by": "x"}));
        assert!(refused(&[aborted]).contains("the field 'by' of a 'turn_aborted' record"));
        let compacted = json!({"type": "compacted", "payload": {"message": "", "kept": []}});
        assert!(refused(&[compacted]).contains("the field 'kept' of a 'compacted' record"));
    }

    #[test]
    fn a_field_ai_does_not_know_is_passed_over_where_codex_keeps_its_books() {
        let mut first = meta("0.177.3");
        first["payload"]["a_new_account_field"] = true.into();
        let mut labelled = prompt("Go on.");
        labelled["metadata"] = json!({"a_new_counter": 3});
        labelled["payload"]["internal_chat_message_metadata_passthrough"]["a_new_flag"] =
            true.into();
        labelled["payload"]["internal_chat_message_metadata_passthrough"]["content_item_metadata"]
            [0]["provenance"]["a_new_detail"] = true.into();
        let text = numbered(&[
            first,
            json!({"type": "turn_context", "payload": {"cwd": "/work/app", "a_new_setting": 1}}),
            event(json!({"type": "item_completed", "a_new_time": 1,
                         "item": {"type": "AgentMessage", "a_new_part": []}})),
            event(json!({"type": "task_started", "a_new_field": 1})),
            labelled,
        ]);
        assert_eq!(shape(&read_text(&text).unwrap()), ["4 user"]);
    }

    #[test]
    fn records_count_up_by_one_from_0() {
        let two = |second: Value| {
            let mut record = prompt("Go on.");
            record["ordinal"] = second;
            read_text(&numbered(&[meta("0.177.3"), prompt("First."), record]))
                .unwrap_err()
                .to_string()
        };
        let next = "ordinal 2 comes next, so a record is missing, repeated or out of order.";
        assert_eq!(two(3.into()), format!("{PATH}, line 3 (ordinal 3): {next}"));
        assert_eq!(two(1.into()), format!("{PATH}, line 3 (ordinal 1): {next}"));
        assert_eq!(two(0.into()), format!("{PATH}, line 3 (ordinal 0): {next}"));
        let text = rollout(&[prompt("First.")]);
        let unnumbered =
            r#"{"timestamp":"2026-12-12T10:00:02.000Z","type":"world_state","payload":{}}"#;
        assert_eq!(
            read_text(&format!("{text}{unnumbered}\n"))
                .unwrap_err()
                .to_string(),
            format!("{PATH}, line 3: the record has no ordinal.")
        );
        let mut late = meta("0.177.3");
        late["ordinal"] = 5.into();
        assert_eq!(
            read_text(&numbered(&[late])).unwrap_err().to_string(),
            format!(
                "{PATH}, line 1 (ordinal 5): ordinal 0 comes next, so a record is missing, \
                 repeated or out of order."
            )
        );
        let mut undated = prompt("Go on.");
        undated["timestamp"] = "yesterday".into();
        let e = refused(&[undated]);
        assert!(
            e.starts_with(&format!(
                "{PATH}, line 2 (ordinal 1): ai cannot read the record's timestamp: "
            )),
            "{e}"
        );
    }

    /// `plain.jsonl` is cut at every byte, and each other file where each line ends and in each
    /// line's middle.
    #[test]
    fn a_file_cut_at_any_byte_reads_to_the_first_of_its_items() {
        for name in [
            "plain.jsonl",
            "resume.jsonl",
            "tools.jsonl",
            "interrupt.jsonl",
            "compaction.jsonl",
            "agents.jsonl",
            "passed-over.jsonl",
        ] {
            let path = fixture(name);
            let bytes = fs::read(&path).unwrap();
            let all = parse(SESSION, &path, &bytes).unwrap();
            let mut seen = 0;
            let mut cuts: Vec<usize> = (0..=bytes.len()).collect();
            if name != "plain.jsonl" {
                let ends: Vec<usize> = memchr::memchr_iter(b'\n', &bytes).map(|i| i + 1).collect();
                let middles = ends
                    .iter()
                    .zip([0].iter().chain(&ends))
                    .map(|(to, from)| (from + to) / 2);
                cuts = middles.chain(ends.iter().copied()).collect();
                cuts.sort_unstable();
            }
            for cut in cuts {
                let part = parse(SESSION, &path, &bytes[..cut])
                    .unwrap_or_else(|e| panic!("{name} cut at byte {cut}: {e}"));
                assert!(
                    part.len() >= seen,
                    "{name} cut at byte {cut}: items only come"
                );
                seen = part.len();
                assert_eq!(part[..], all[..seen], "{name} cut at byte {cut}");
            }
            assert_eq!(seen, all.len(), "{name}");
        }
    }

    #[test]
    fn a_line_codex_was_killed_in_is_passed_over_and_a_missing_record_is_not() {
        let text = rollout(&[prompt("First."), answer("Yes.", Some("final_answer"))]);
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let torn = &lines[2][..lines[2].len() / 2];
        let healed = [lines[0], lines[1], torn, "\n", lines[2]].concat();
        assert_eq!(
            shape(&read_text(&healed).unwrap()),
            ["1 user", "2 text!"],
            "the torn line took no ordinal"
        );
        let lost = [lines[0], torn, "\n", lines[2]].concat();
        assert_eq!(
            read_text(&lost).unwrap_err().to_string(),
            format!(
                "{PATH}, line 3 (ordinal 2): ordinal 1 comes next, so a record is missing, \
                 repeated or out of order."
            )
        );
        let mut inside = [lines[0], lines[1]].concat().into_bytes();
        inside.extend(br#"{"timestamp":"2026-12-12T10:00:02.000Z","ordinal":2,"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"caf"#);
        inside.extend([0xC3, b'\n']);
        inside.extend(lines[2].as_bytes());
        let items = parse(SESSION, Path::new(PATH), &inside).unwrap();
        assert_eq!(
            shape(&items),
            ["1 user", "2 text!"],
            "a line torn inside a character"
        );
        let first = [&lines[0][..lines[0].len() / 2], "\n", lines[1]].concat();
        let e = read_text(&first).unwrap_err().to_string();
        assert!(
            e.contains("line 1: the first line of a rollout file is no JSON"),
            "{e}"
        );
    }

    #[test]
    fn a_session_reads_as_its_one_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let none = read(SESSION, &path).unwrap();
        assert!(
            none.items.is_empty() && none.files.is_empty(),
            "no file yet"
        );
        let e = items(SESSION, &path).unwrap_err();
        let missing = e.downcast_ref::<std::io::Error>().map(std::io::Error::kind);
        assert_eq!(missing, Some(std::io::ErrorKind::NotFound));

        fs::write(&path, "").unwrap();
        let empty = read(SESSION, &path).unwrap();
        assert!(empty.items.is_empty(), "an empty file");
        assert_eq!(
            empty.files.keys().collect::<Vec<_>>(),
            [Path::new("rollout.jsonl")]
        );

        fs::write(
            &path,
            r#"{"timestamp":"2026-12-12T10:00:00.000Z","ordinal":0,"type":"mys"#,
        )
        .unwrap();
        let begun = read(SESSION, &path).unwrap();
        assert!(
            begun.items.is_empty(),
            "no whole line yet, so nothing is checked"
        );
        assert_eq!(begun.files.len(), 1);

        let text = fs::read(fixture("plain.jsonl")).unwrap();
        fs::write(&path, &text).unwrap();
        let whole = read(SESSION, &path).unwrap();
        assert_eq!(shape(&whole.items), ["9 user", "12 text!"]);
        assert_eq!(
            whole.files,
            BTreeMap::from([("rollout.jsonl".into(), text)])
        );
        assert_eq!(
            (whole.dir.as_path(), whole.main.as_path()),
            (dir.path(), Path::new("rollout.jsonl"))
        );
        assert!(whole.agents.is_empty() && whole.rewritten.is_empty());
        assert_eq!(items(SESSION, &path).unwrap(), whole.items);
    }

    #[test]
    fn a_session_ran_in_the_folder_of_its_last_turn() {
        let in_folder = |name: &str| ran_in(&fixture(name)).unwrap();
        assert_eq!(
            in_folder("resume.jsonl"),
            Some("/work/app/docs".into()),
            "the last turn's folder, not the first turn's nor the one the session began in"
        );
        assert_eq!(
            in_folder("interrupt.jsonl"),
            Some("/work/app".into()),
            "no turn names a folder, so the one the session began in"
        );
        assert_eq!(
            in_folder("fork.jsonl"),
            Some("/work/app".into()),
            "a file ai does not read as a session tells its folder too"
        );

        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let context = |cwd: &str| json!({"type": "turn_context", "payload": {"cwd": cwd}});
        let began = |cwd: &str| json!({"type": "session_meta", "payload": {"cwd": cwd}});
        let quoted = prompt(r#"{"type":"turn_context","payload":{"cwd":"/quoted"}}"#);
        let text = numbered(&[began("/child"), began("/parent"), quoted.clone()]);
        fs::write(&path, &text).unwrap();
        assert_eq!(
            ran_in(&path).unwrap(),
            Some("/child".into()),
            "the first record's folder, not that of a copied one nor one a message quotes"
        );
        let turns = numbered(&[context("/one"), quoted, context(""), context("/two")]);
        let torn = r#"{"type":"turn_context","payload":{"cwd":"/tor"#;
        fs::write(&path, format!("{text}{turns}not json\n{torn}")).unwrap();
        assert_eq!(ran_in(&path).unwrap(), Some("/two".into()));
        fs::write(&path, numbered(&[event(json!({"type": "token_count"}))])).unwrap();
        assert_eq!(ran_in(&path).unwrap(), None);
        fs::remove_file(&path).unwrap();
        let e = ran_in(&path).unwrap_err().to_string();
        assert_eq!(e, format!("Cannot read {}.", path.display()));
    }

    /// Reads every rollout file under the tester's own Codex home, and prints how many read,
    /// how many the first record refused, and the first error of the rest. It tells when a
    /// Codex update wrote a record ai does not know. It prints no content of a session.
    #[test]
    #[ignore = "reads the tester's own Codex sessions"]
    fn the_testers_own_sessions_read() {
        let home = super::super::home(|k| std::env::var(k).ok()).expect("a Codex home");
        let (mut read, mut refused, mut failed) = (0, 0, Vec::new());
        for path in super::super::below(&home.join("sessions"), 3) {
            let name = path.file_name().unwrap().to_str().unwrap();
            let Some(name) = super::super::Name::parse(name) else {
                continue;
            };
            match items(name.session, &path) {
                Ok(_) => read += 1,
                Err(e) if e.to_string().starts_with("Cannot read codex session") => refused += 1,
                Err(e) => failed.push(e.to_string()),
            }
        }
        println!(
            "{read} read, {refused} refused by their first record, {} failed",
            failed.len()
        );
        if let Some(first) = failed.first() {
            panic!("{first}");
        }
    }
}
