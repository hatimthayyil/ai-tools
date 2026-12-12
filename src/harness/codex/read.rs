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
    harness::{Codex, Harness, capture_at, whole},
    thread::model::{Item, Kind, Marker, SourceId, Transcript},
};

/// The first version of Codex whose sessions ai reads, as `major.minor.patch`: the one ai's
/// reading of the records was written against.
const FLOOR: (u64, u64, u64) = (0, 177, 0);

/// What stands for content only the model's provider can read.
const ENCRYPTED: &str = "[encrypted]";

/// What stands for a message the assistant sent the user, of which Codex kept no text.
const UNAVAILABLE: &str = "[unavailable]";

/// What Codex's metadata says of an assistant message it wrote for a message the assistant
/// sent the user from a script, when it kept the whole of it: the record's text is the message.
const DELIVERED: &str = "codex:code-mode-delivery:v1:complete";

/// What begins the metadata of such a message when Codex did not keep the whole of it: what
/// it kept follows, and the record's own text is a note that the message is unavailable.
const DELIVERED_IN_PART: &str = "codex:code-mode-delivery:v1:incomplete:";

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

/// The field `key` of a `record` record at `at`, which Codex leaves out when it has no value;
/// `None` when it is absent. Codex writes no null there, so one is an error.
fn value<'v>(
    at: &At,
    record: &str,
    fields: &'v Map<String, Value>,
    key: &str,
) -> Result<Option<&'v Value>> {
    match fields.get(key) {
        Some(Value::Null) => bail!("{at}: the field '{key}' of a '{record}' record is null."),
        value => Ok(value),
    }
}

/// The field `key` of a `record` record at `at`, which Codex always writes.
fn required<'v>(
    at: &At,
    record: &str,
    fields: &'v Map<String, Value>,
    key: &str,
) -> Result<&'v Value> {
    fields
        .get(key)
        .ok_or_else(|| anyhow!("{at}: a '{record}' record has no '{key}'."))
}

/// An error unless a `record` record at `at` has each of `keys`, fields Codex always writes
/// and ai reads nothing from.
fn has(at: &At, record: &str, fields: &Map<String, Value>, keys: &[&str]) -> Result<()> {
    keys.iter()
        .try_for_each(|key| required(at, record, fields, key).map(drop))
}

/// `value`, the field `key` of a `record` record at `at`, as text.
fn as_text<'v>(at: &At, record: &str, key: &str, value: &'v Value) -> Result<&'v str> {
    value
        .as_str()
        .ok_or_else(|| anyhow!("{at}: the field '{key}' of a '{record}' record is no text."))
}

/// The text field `key` of a `record` record at `at`, which Codex leaves out when it has no
/// value; `None` when it is absent.
fn optional<'v>(
    at: &At,
    record: &str,
    fields: &'v Map<String, Value>,
    key: &str,
) -> Result<Option<&'v str>> {
    value(at, record, fields, key)?
        .map(|v| as_text(at, record, key, v))
        .transpose()
}

/// The text field `key` of a `record` record at `at`, which Codex always writes, as null when
/// it has no value; `None` when it is null.
fn nullable<'v>(
    at: &At,
    record: &str,
    fields: &'v Map<String, Value>,
    key: &str,
) -> Result<Option<&'v str>> {
    match required(at, record, fields, key)? {
        Value::Null => Ok(None),
        value => as_text(at, record, key, value).map(Some),
    }
}

/// The text field `key` of a `record` record at `at`.
fn text<'v>(at: &At, record: &str, fields: &'v Map<String, Value>, key: &str) -> Result<&'v str> {
    as_text(at, record, key, required(at, record, fields, key)?)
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

/// What the metadata of a `response_item` record says of a message the assistant sent the user
/// through a messaging tool, once the tool confirmed it sent.
#[derive(Clone, Copy, PartialEq)]
enum Delivery<'v> {
    /// Nothing: the record is of no such message.
    None,
    /// `delivered_assistant_message`, the text Codex wrote there.
    Marked(&'v str),
    /// `delivered_assistant_message_incomplete`: Codex did not keep the message.
    NotKept,
}

impl<'v> Delivery<'v> {
    /// What `metadata`, that of the `response_item` record at `at`, says.
    fn read(at: &At, metadata: Option<&'v Value>) -> Result<Delivery<'v>> {
        let not_kept = flag(at, metadata, "delivered_assistant_message_incomplete")?;
        match metadata.and_then(|m| m.get("delivered_assistant_message")) {
            Some(Value::String(mark)) => Ok(Delivery::Marked(mark)),
            Some(_) => bail!("{at}: the 'delivered_assistant_message' of the record is no text."),
            None if not_kept => Ok(Delivery::NotKept),
            None => Ok(Delivery::None),
        }
    }

    /// The error of a `record` record at `at` whose metadata says this of it, in a form Codex
    /// does not write. The metadata can hold the message, so the error does not print it.
    fn unknown(at: &At, record: &str) -> anyhow::Error {
        anyhow!(
            "{at}: the metadata of a '{record}' record marks a message delivered to the user, in \
             a form ai does not know."
        )
    }
}

/// Whether `metadata`, that of the `response_item` record at `at`, sets its flag `key`, which
/// Codex leaves out when it is not set.
fn flag(at: &At, metadata: Option<&Value>, key: &str) -> Result<bool> {
    match metadata.and_then(|m| m.get(key)) {
        None => Ok(false),
        Some(Value::Bool(set)) => Ok(*set),
        Some(_) => bail!("{at}: the '{key}' of the record is neither true nor false."),
    }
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
                let metadata = record.get("metadata");
                let summary = flag(&at, metadata, "compaction_output")?;
                let delivery = Delivery::read(&at, metadata)?;
                self.response(&at, ordinal, payload, summary, delivery)?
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
                has(&at, tag, payload, &["message"])?;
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
                has(&at, tag, payload, &["recipient", "trigger_turn"])?;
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
        // The version that made the file. Codex resumes a session without writing it again,
        // so a file an older Codex started is refused whichever Codex wrote its later lines.
        // It is checked before the history mode, so an old file is told as old.
        let version = text(at, tag, meta, "cli_version")?;
        if !version_of(version).is_some_and(|v| v >= (FLOOR, true)) {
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
        // A file without the field is of the mode Codex calls legacy: its records have no
        // ordinal, so its items would have no id.
        let mode = optional(at, tag, meta, "history_mode")?.unwrap_or("legacy");
        if mode != "paginated" {
            bail!(
                "Cannot read codex session {session}: its history mode is '{mode}', and ai reads \
                 only 'paginated' rollouts, whose lines are numbered: {path}."
            );
        }
        // A subagent's file begins with a copy of its parent's records, numbered anew.
        let spawned = meta.get("source").and_then(|s| s.get("subagent"));
        let parent = optional(at, tag, meta, "parent_thread_id")?.or_else(|| {
            spawned?
                .get("thread_spawn")?
                .get("parent_thread_id")?
                .as_str()
        });
        let set = |key: &str| meta.contains_key(key);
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
    /// output, and `delivery` what it says of a message delivered to the user.
    fn response(
        &mut self,
        at: &At,
        ordinal: u64,
        item: &Map<String, Value>,
        summary: bool,
        delivery: Delivery,
    ) -> Result<Option<(Kind, bool)>> {
        let tag = text(at, "response_item", item, "type")?;
        // Codex marks a delivered message on an assistant message and on the output of the
        // tool call that sent it, and on no other record.
        if delivery != Delivery::None && !matches!(tag, "message" | "function_call_output") {
            return Err(Delivery::unknown(at, tag));
        }
        let kind = match tag {
            "message" => return self.message(at, item, summary, delivery),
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
                has(at, tag, item, &["recipient"])?;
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
                has(at, tag, item, &["status"])?;
                let id = match nullable(at, tag, item, "call_id")? {
                    Some(id) => id,
                    None => optional(at, tag, item, "id")?.ok_or_else(|| {
                        anyhow!("{at}: a '{tag}' record has neither a 'call_id' nor an 'id'.")
                    })?,
                };
                let action = required(at, tag, item, "action")?;
                if !action.is_object() {
                    bail!("{at}: the field 'action' of a '{tag}' record is no JSON object.");
                }
                self.call(id.into(), "local_shell".into(), action.clone())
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
                has(at, tag, item, &["execution"])?;
                let id = match nullable(at, tag, item, "call_id")? {
                    Some(id) => id.to_string(),
                    None => self.entry(ordinal),
                };
                self.searches.push(id.clone());
                let arguments = required(at, tag, item, "arguments")?.clone();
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
                // A search has no action until the provider says what it does.
                let action = value(at, tag, item, "action")?.cloned().unwrap_or_default();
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
                has(at, tag, item, &["result"])?;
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
                    // Passed over with it: what the metadata says of a message this call
                    // sent the user, its text or that Codex did not keep it. The text is the
                    // call's own `text` argument, which the call's item holds.
                    Some(id) => self.result(at, id, said)?,
                    None if delivery != Delivery::None => {
                        return Err(Delivery::unknown(at, tag));
                    }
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
                has(at, tag, item, &["status", "execution"])?;
                let tools = Value::from(list(at, tag, item, "tools")?).to_string();
                let id = match nullable(at, tag, item, "call_id")? {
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
    /// Codex injected. `delivery` is what the record's metadata says of a message delivered
    /// to the user, which Codex says of an assistant message alone.
    fn message(
        &self,
        at: &At,
        message: &Map<String, Value>,
        summary: bool,
        delivery: Delivery,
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
        let role = text(at, TAG, message, "role")?;
        if delivery != Delivery::None && role != "assistant" {
            return Err(Delivery::unknown(at, TAG));
        }
        match role {
            // The assistant's words, whatever labels they carry: Codex labels none of them.
            "assistant" => {
                // The summary a compaction made on this machine: the model's words, and not
                // said to the user.
                if summary {
                    return Ok(Some((Kind::Marker(Marker::Summary), false)));
                }
                // A message the assistant sent the user from a script, which Codex writes
                // as an assistant message of its own once the send is confirmed. What it
                // kept of a message it did not keep whole is in the metadata, cut short,
                // and the record's text is then Codex's note that the message is
                // unavailable, which the assistant never said.
                let kept = match delivery {
                    Delivery::None | Delivery::Marked(DELIVERED) => None,
                    Delivery::Marked(mark) => match mark.strip_prefix(DELIVERED_IN_PART) {
                        Some("") => Some(UNAVAILABLE),
                        Some(kept) => Some(kept),
                        None => return Err(Delivery::unknown(at, TAG)),
                    },
                    Delivery::NotKept => return Err(Delivery::unknown(at, TAG)),
                };
                if let Some(kept) = kept {
                    return Ok(Some((Kind::Text(kept.into()), false)));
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
            has(at, tag, event, &["turn_id"])?;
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

/// `version` as `major.minor.patch` and whether it is that release itself: `false` for a
/// pre-release of it, such as `0.177.0-alpha.1`, which came before it, so that a pre-release
/// orders below its release. Build metadata, after a `+`, says nothing. `None` unless it is
/// three numbers, with nothing after them but a pre-release or build metadata.
fn version_of(version: &str) -> Option<((u64, u64, u64), bool)> {
    let mut parts = version.splitn(3, '.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?;
    let digits = patch.bytes().take_while(u8::is_ascii_digit).count();
    let release = match patch[digits..].bytes().next() {
        None | Some(b'+') => true,
        Some(b'-') => false,
        Some(_) => return None,
    };
    Some(((major, minor, patch[..digits].parse().ok()?), release))
}

#[cfg(test)]
mod tests;
