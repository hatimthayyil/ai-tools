//! Pi's session files read into the neutral model. A session file is one session's transcript,
//! one JSON entry a line: a header first, `{type: "session", version, id, timestamp, cwd}`, then
//! entries `{type, id, parentId, timestamp, …}`. Each entry names the one it follows as its
//! parent, so the entries form a tree: going back to an earlier entry (`/tree`) and writing on
//! starts a branch, and nothing is taken out. Pi only appends to the file.
//!
//! Every entry is read, on every branch. An item hangs on the nearest item at or above its
//! entry's parent, past the entries that make none. The thread follows its newest item, so
//! after a `/tree` the session's branch is the one Pi left until Pi writes on the branch it went
//! back to, as after a Claude Code rewind. The file of a fork or a clone begins with copies of
//! the entries it was made from, which read as its own.
//!
//! What ai does not know never stops the read, and the user is not told of it: a newer Pi may
//! write entries, fields and types ai has yet to learn. The reader takes what it understands and
//! passes over the rest, down to one content block of a message, and keeps the branch whole:
//! an entry whose parent is not in the file before it hangs where the entry before it does.
//! What it passed over it counts by name in [`Passed`], which the test
//! `the_testers_own_sessions_read` fails on, so that ai's developers hear of it.
//!
//! An entry makes items from its own line and those before it, so the items of a file's first
//! lines stay its first items as it grows. An item is named by its entry's id and time,
//! `<id>@<ms>`, and its place in the entry, counted over everything there, so an ai that knows
//! more names it the same. Each known entry that makes no item is named in the code with its
//! reason.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    sync::LazyLock,
};

use anyhow::{Context, Result, bail};
use jiff::Timestamp;
use regex::Regex;
use serde_json::{Map, Value};

use crate::{
    harness::{Harness, capture_at, whole},
    thread::model::{Item, Kind, Marker, SourceId, Transcript},
};

/// The version of the session file ai knows, the one Pi has written since its version 3 of
/// 26 December 2025. Pi rewrites an older file into it when it opens the session.
const VERSION: u64 = 3;

/// The fields of every entry but the header.
const BASE: [&str; 4] = ["type", "id", "parentId", "timestamp"];

/// What a user message of a skill holds: Pi writes the skill's text in place of the
/// `/skill:<name> <arguments>` the user typed, the arguments after it.
static SKILL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)\A<skill name="([^"]+)" location="([^"]+)">\n.*?\n</skill>(?:\n\n(.+))?\z"#)
        .unwrap()
});

/// The session's file at `path`, read into items; empty while there is no file. Pi keeps
/// nothing beside it, so the session has no subagents here.
pub(super) fn read(session: &str, path: &Path) -> Result<Transcript> {
    let dir = path
        .parent()
        .context("A transcript needs a parent directory.")?;
    let mut files = BTreeMap::new();
    capture_at(path, dir, &mut files, false, &mut |_| Ok(false))?;
    let Some((main, bytes)) = files.first_key_value() else {
        return Ok(Transcript::default());
    };
    let (items, _) = parse(session, path, bytes)?;
    Ok(Transcript {
        items,
        agents: Vec::new(),
        rewritten: BTreeSet::new(),
        dir: dir.to_path_buf(),
        main: main.clone(),
        files,
    })
}

/// The items of the session's file at `path`; an error while there is no file.
pub(super) fn items(session: &str, path: &Path) -> Result<Vec<Item>> {
    let bytes = fs::read(path).with_context(|| format!("Cannot read {}.", path.display()))?;
    Ok(parse(session, path, &bytes)?.0)
}

/// The folder the session of the file at `path` ran in: the `cwd` of its header, its first
/// line. Only that line is read, and not checked as [`parse`] checks it, so this reads the file
/// of any version. `None` while the first line is no whole header that names a folder.
pub(super) fn ran_in(path: &Path) -> Result<Option<PathBuf>> {
    let cannot = || format!("Cannot read {}.", path.display());
    let mut first = Vec::new();
    BufReader::new(fs::File::open(path).with_context(cannot)?)
        .read_until(b'\n', &mut first)
        .with_context(cannot)?;
    let Ok(header) = serde_json::from_slice::<Value>(whole(&first)) else {
        return Ok(None);
    };
    Ok(match (header["type"].as_str(), header["cwd"].as_str()) {
        (Some("session"), Some(cwd)) if !cwd.is_empty() => Some(cwd.into()),
        _ => None,
    })
}

/// The items of `bytes`, the file of `session` at `path`, from its whole lines, and what was
/// passed over. A file with no whole line yet holds none, and is not checked.
fn parse(session: &str, path: &Path, bytes: &[u8]) -> Result<(Vec<Item>, Passed)> {
    let mut lines = whole(bytes).split_inclusive(|&b| b == b'\n');
    let mut file = File {
        session,
        items: Vec::new(),
        entries: HashMap::new(),
        last: None,
        ts: Timestamp::UNIX_EPOCH,
        calls: HashSet::new(),
        passed: Passed::default(),
    };
    if let Some(first) = lines.next() {
        file.header(path, first)?;
    }
    for (n, line) in (2..).zip(lines) {
        file.line(n, line);
    }
    Ok((file.items, file.passed))
}

/// `tag` quoted after its article, as a note names what it is of: `a 'user'`, `an 'image'`.
fn a(tag: &str) -> String {
    match tag.starts_with(['a', 'e', 'i', 'o']) {
        true => format!("an '{tag}'"),
        false => format!("a '{tag}'"),
    }
}

/// What a read did not know, or did not find as Pi writes it, and how often: `unknown field
/// 'said' of a 'user' message`. It names fields, types and other tags, and never holds what was
/// said in the session.
#[derive(Debug, Default, PartialEq)]
struct Passed(BTreeMap<String, usize>);

impl Passed {
    fn note(&mut self, what: impl Into<String>) {
        *self.0.entry(what.into()).or_default() += 1;
    }

    /// Notes every field of `fields`, those of `of` (such as "a 'user' message"), that is in none
    /// of the lists `known`.
    fn only(&mut self, of: &str, fields: &Map<String, Value>, known: &[&[&str]]) {
        for field in fields.keys() {
            if !known.iter().any(|list| list.contains(&field.as_str())) {
                self.note(format!("unknown field '{field}' of {of}"));
            }
        }
    }

    /// The field `key` of `of`, which Pi always writes; notes one that is missing.
    fn field<'v>(
        &mut self,
        of: &str,
        fields: &'v Map<String, Value>,
        key: &str,
    ) -> Option<&'v Value> {
        let value = fields.get(key);
        if value.is_none() {
            self.note(format!("no field '{key}' in {of}"));
        }
        value
    }

    /// Notes each of `keys`, fields of `of` that Pi always writes and ai reads nothing from, that
    /// is missing.
    fn has(&mut self, of: &str, fields: &Map<String, Value>, keys: &[&str]) {
        for key in keys {
            self.field(of, fields, key);
        }
    }

    /// Notes that the field `key` of `of` holds a value of a type Pi does not write there.
    fn odd(&mut self, of: &str, key: &str, value: &Value) {
        let kind = match value {
            Value::Null => "null",
            Value::Bool(_) => "a boolean",
            Value::Number(_) => "a number",
            Value::String(_) => "a text",
            Value::Array(_) => "a list",
            Value::Object(_) => "an object",
        };
        self.note(format!("field '{key}' of {of} is {kind}"));
    }

    /// The text field `key` of `of`, which Pi leaves out when it has no value.
    fn optional<'v>(
        &mut self,
        of: &str,
        fields: &'v Map<String, Value>,
        key: &str,
    ) -> Option<&'v str> {
        let value = fields.get(key)?;
        if !value.is_string() {
            self.odd(of, key, value);
        }
        value.as_str()
    }

    /// The text field `key` of `of`, which Pi always writes.
    fn text<'v>(&mut self, of: &str, fields: &'v Map<String, Value>, key: &str) -> Option<&'v str> {
        self.field(of, fields, key)?;
        self.optional(of, fields, key)
    }

    /// Whether the field `key` of `of` is true.
    fn flag(&mut self, of: &str, fields: &Map<String, Value>, key: &str) -> bool {
        match fields.get(key) {
            None => false,
            Some(Value::Bool(set)) => *set,
            Some(value) => {
                self.odd(of, key, value);
                false
            }
        }
    }

    /// The time in the field `timestamp` of `of`.
    fn time(&mut self, of: &str, fields: &Map<String, Value>) -> Option<Timestamp> {
        let time = self.text(of, fields, "timestamp")?.parse().ok();
        if time.is_none() {
            self.note(format!("field 'timestamp' of {of} is no time"));
        }
        time
    }

    /// The content of `of`, by the place and type of each block: a text reads as one text block.
    /// None when it is absent or null, as Pi's loader reads it: a file an older Pi, a migration
    /// or a fork wrote can lack it.
    fn blocks<'v>(&mut self, of: &str, fields: &'v Map<String, Value>) -> Vec<Block<'v>> {
        let list = match fields.get("content") {
            None | Some(Value::Null) => return Vec::new(),
            Some(Value::String(text)) => {
                let fields = [("type", "text"), ("text", text.as_str())];
                let fields = fields.map(|(k, v)| (k.into(), v.into()));
                return vec![(0, "text", Cow::Owned(fields.into_iter().collect()))];
            }
            Some(Value::Array(list)) => list,
            Some(value) => {
                self.odd(of, "content", value);
                return Vec::new();
            }
        };
        let block_of = format!("a content block of {of}");
        let mut blocks = Vec::new();
        for (i, block) in list.iter().enumerate() {
            match block.as_object() {
                None => self.note(format!("{block_of} that is no object")),
                Some(fields) => {
                    if let Some(tag) = self.text(&block_of, fields, "type") {
                        blocks.push((i, tag, Cow::Borrowed(fields)));
                    }
                }
            }
        }
        blocks
    }

    /// What the text and image blocks of the content of `of` say, a text as it is and an image
    /// `[image]`, each with its type.
    fn said<'v>(&mut self, of: &str, fields: &'v Map<String, Value>) -> Vec<(&'v str, String)> {
        let mut said = Vec::new();
        for (_, tag, block) in self.blocks(of, fields) {
            let block_of = format!("{} block of {of}", a(tag));
            match tag {
                "text" => {
                    // `isDocument`: what the migration from version 1 left of a document
                    // attached to a prompt, whose text is the block's own.
                    let known = ["type", "text", "textSignature", "isDocument"];
                    self.only(&block_of, &block, &[&known]);
                    if let Some(text) = self.text(&block_of, &block, "text") {
                        said.push((tag, text.into()));
                    }
                }
                "image" => {
                    self.only(&block_of, &block, &[&["type", "data", "mimeType"]]);
                    self.has(&block_of, &block, &["data", "mimeType"]);
                    said.push((tag, "[image]".into()));
                }
                other => self.note(format!("unknown content type '{other}' of {of}")),
            }
        }
        said
    }
}

/// A content block: its place in the message, its type and its fields.
type Block<'v> = (usize, &'v str, Cow<'v, Map<String, Value>>);

/// The texts of `said`, a line each.
fn joined(said: Vec<(&str, String)>) -> String {
    let texts: Vec<String> = said.into_iter().map(|(_, text)| text).collect();
    texts.join("\n")
}

/// `text`, a user message's text, as the user typed it when Pi wrote a skill's text in its
/// place: `/skill:<name>`, then the arguments; `None` for any other text.
fn skill(text: &str) -> Option<String> {
    let found = SKILL.captures(text)?;
    let args = found.get(3).map_or("", |a| a.as_str().trim());
    Some(
        format!("/skill:{} {args}", &found[1])
            .trim_end()
            .to_string(),
    )
}

/// What an entry makes: an item's place in the entry, its kind, and whether it ends the
/// assistant's turn.
type Made = (usize, Kind, bool);

/// A session file as it is read: what the lines so far told.
struct File<'a> {
    session: &'a str,
    items: Vec<Item>,
    /// Every entry read so far, by its id, with the nearest item at or above it: its own last
    /// item, else that of its parent.
    entries: HashMap<String, Option<usize>>,
    /// The nearest item at or above the last entry.
    last: Option<usize>,
    /// The time of the last entry, or of the header.
    ts: Timestamp,
    /// The id of every tool call read so far.
    calls: HashSet<String>,
    passed: Passed,
}

impl File<'_> {
    /// Reads line `n` of the file, counted from 1, one after the header.
    fn line(&mut self, n: usize, line: &[u8]) {
        // Passed over: a line Pi was killed in the middle of. When it opens the session again it
        // ends the torn line with a newline and writes on, so the torn text stays in the file for
        // good, and Pi's own loader skips it, as it skips a blank line.
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let Some(entry) = value.as_object() else {
            return self.passed.note("a line that is no entry");
        };
        let tag = entry.get("type").and_then(Value::as_str);
        if tag == Some("session") {
            return self.passed.note("a header after the first line");
        }
        let of = tag.map_or("an entry of no type".into(), |t| format!("{} entry", a(t)));
        let id = self.passed.text(&of, entry, "id");
        let above = match self.passed.field(&of, entry, "parentId") {
            Some(Value::Null) => None,
            parent => {
                let known = parent
                    .and_then(Value::as_str)
                    .and_then(|p| self.entries.get(p));
                if parent.is_some() && known.is_none() {
                    self.passed
                        .note("a parent that is no entry before its child");
                }
                // Pi writes an entry where the one before it left off, unless the user went back
                // between the two.
                known.copied().unwrap_or(self.last)
            }
        };
        let time = self.passed.time(&of, entry);
        self.ts = time.unwrap_or(self.ts);
        let again = id.is_some_and(|id| self.entries.contains_key(id));
        if again {
            self.passed.note("an id an entry before it has");
        }
        // An entry's name is its items' in the thread, across sessions. Pi's ids are 8 random hex
        // digits, checked only within a file, so entries of two sessions can share one: the time
        // tells them apart, and a fork's copy of an entry has both. An entry that lacks either,
        // or whose id one before it has, is named by its session and line, which stay as they are.
        let name = match (id, time) {
            (Some(id), Some(time)) if !again => format!("{id}@{}", time.as_millisecond()),
            _ => format!("{}:{n}", self.session),
        };
        let mut here = above;
        for (place, kind, ends_turn) in self.made(&of, tag, entry) {
            self.items.push(Item {
                id: SourceId {
                    harness: Harness::Pi.name().into(),
                    session: self.session.into(),
                    entry: match place {
                        0 => name.clone(),
                        k => format!("{name}.{k}"),
                    },
                },
                parent: here.map(|p| self.items[p].id.clone()),
                ts: self.ts,
                kind,
                ends_turn,
            });
            here = Some(self.items.len() - 1);
        }
        if let Some(id) = id {
            self.entries.insert(id.into(), here);
        }
        self.last = here;
    }

    /// What the entry `entry`, `of`, of type `tag`, makes.
    fn made(&mut self, of: &str, tag: Option<&str>, entry: &Map<String, Value>) -> Vec<Made> {
        match tag {
            Some("message") => {
                self.passed.only(of, entry, &[&BASE, &["message"]]);
                match self.passed.field(of, entry, "message") {
                    Some(Value::Object(message)) => return self.message(message),
                    Some(other) => self.passed.odd(of, "message", other),
                    None => {}
                }
            }
            Some("custom_message") => return self.custom(of, entry, &BASE),
            Some("compaction") => {
                let known = [
                    "summary",
                    "firstKeptEntryId",
                    "tokensBefore",
                    "details",
                    "usage",
                    "fromHook",
                    "systemMessage",
                ];
                self.passed.only(of, entry, &[&BASE, &known]);
                // `firstKeptEntryId` is not asked for: a compaction the migration from version 1
                // rewrote can lack it. The summary Pi or an extension wrote is not carried: the
                // entries it sums up stay in the file, and are read.
                self.passed.has(of, entry, &["summary", "tokensBefore"]);
                return vec![
                    (0, Kind::Marker(Marker::Compaction), false),
                    (1, Kind::Marker(Marker::Summary), false),
                ];
            }
            // Passed over: Pi's own summary of a branch the user left, whose entries are read.
            Some("branch_summary") => {}
            // Passed over: a change to what the model is sent of an earlier entry from here
            // on, its own entry unchanged. What was said is read from that entry.
            Some("context_edit") => {}
            // Passed over: an extension's state, which no model is sent.
            Some("custom") => {}
            // Passed over: a bookmark the user put on an entry, and the session's name.
            Some("label" | "session_info") => {}
            // Passed over: the session's settings, the model and how much it thinks.
            Some("model_change" | "thinking_level_change") => {}
            // Passed over: what work outside the conversation cost in tokens.
            Some("usage") => {}
            Some(other) => self.passed.note(format!("unknown entry type '{other}'")),
            None => self.passed.note("an entry of no type"),
        }
        Vec::new()
    }

    /// Reads the file's header, `line`, the first line of the file at `path`. An error unless it
    /// is the header of this session, and of no version before the one ai knows ([`VERSION`]).
    fn header(&mut self, path: &Path, line: &[u8]) -> Result<()> {
        let (session, path) = (self.session, path.display());
        let header = serde_json::from_slice::<Map<String, Value>>(line).unwrap_or_default();
        let tag = |key: &str| header.get(key).and_then(Value::as_str);
        let (Some("session"), Some(id)) = (tag("type"), tag("id")) else {
            bail!("{path} is no Pi session file: its first line is no 'session' entry with an id.");
        };
        if id != session {
            bail!("{path} belongs to pi session {id}, not {session}.");
        }
        let of = "the header";
        match header.get("version").map(|v| (v, v.as_u64())) {
            Some((_, Some(VERSION))) => {}
            Some((_, Some(newer))) if newer > VERSION => {
                self.passed.note(format!("unknown file version {newer}"));
            }
            Some((odd, None)) => self.passed.odd(of, "version", odd),
            // Version 1 had no field.
            older => {
                let version = older.and_then(|(_, v)| v).unwrap_or(1);
                bail!(
                    "Cannot read pi session {session}: its file is of version {version}, which Pi \
                     rewrites into version {VERSION} when it opens the session, and ai reads no \
                     version before {VERSION}. Open the session in Pi once, then read it again: \
                     {path}."
                );
            }
        }
        self.passed.has(of, &header, &["cwd"]);
        self.ts = self.passed.time(of, &header).unwrap_or(self.ts);
        Ok(())
    }

    /// What the message `message` of a `message` entry makes.
    fn message(&mut self, message: &Map<String, Value>) -> Vec<Made> {
        let Some(role) = self.passed.text("a message", message, "role") else {
            return Vec::new();
        };
        let of = format!("{} message", a(role));
        let of = of.as_str();
        match role {
            "user" => {
                // `attachments`: what the migration from version 1 left of a prompt's
                // attachments, which its content holds.
                let known = ["role", "content", "timestamp", "attachments"];
                self.passed.only(of, message, &[&known]);
                self.passed.has(of, message, &["timestamp"]);
                let mut said = self.passed.said(of, message);
                // Pi writes the prompt's text first, its images after. An empty text says
                // nothing, as in a prompt of an image alone.
                if let Some(("text", first)) = said.first_mut()
                    && let Some(typed) = skill(first)
                {
                    *first = typed;
                }
                said.retain(|(_, text)| !text.trim().is_empty());
                match said.is_empty() {
                    true => Vec::new(),
                    false => vec![(0, Kind::User(joined(said)), false)],
                }
            }
            "assistant" => self.assistant(of, message),
            "toolResult" => {
                let known = [
                    "role",
                    "toolCallId",
                    "toolName",
                    "content",
                    "isError",
                    "timestamp",
                    "details",
                    "usage",
                    "nestedCalls",
                    "durationMs",
                    // The tools a result made available, which Pi v0.80.7 to v0.85.1 wrote.
                    "addedToolNames",
                ];
                self.passed.only(of, message, &[&known]);
                let always = ["toolName", "isError", "timestamp"];
                self.passed.has(of, message, &always);
                let id = self.passed.text(of, message, "toolCallId");
                if id.is_some_and(|id| !self.calls.contains(id)) {
                    self.passed.note("a result of no tool call before it");
                }
                let result = Kind::ToolResult {
                    id: id.unwrap_or_default().into(),
                    output: joined(self.passed.said(of, message)),
                    is_error: self.passed.flag(of, message, "isError"),
                };
                vec![(0, result, false)]
            }
            // A command the user ran with `!`, or with `!!` to keep its output from the model.
            // The words are the command as typed; its output is not carried.
            "bashExecution" => {
                let known = [
                    "role",
                    "command",
                    "output",
                    "exitCode",
                    "cancelled",
                    "truncated",
                    "timestamp",
                    "fullOutputPath",
                    "fullOutputError",
                    "excludeFromContext",
                ];
                self.passed.only(of, message, &[&known]);
                let always = ["output", "cancelled", "truncated", "timestamp"];
                self.passed.has(of, message, &always);
                let bang = match self.passed.flag(of, message, "excludeFromContext") {
                    true => "!!",
                    false => "!",
                };
                match self.passed.text(of, message, "command") {
                    Some(command) => vec![(0, Kind::User(format!("{bang}{command}")), false)],
                    None => Vec::new(),
                }
            }
            // Passed over: the system prompt and the tools, and a change to them.
            "system" => Vec::new(),
            // An extension's message, as Pi wrote one before version 3 named it `custom` and
            // before it was given an entry of its own.
            "custom" => self.custom(of, message, &["role", "timestamp"]),
            other => {
                self.passed.note(format!("unknown role '{other}'"));
                Vec::new()
            }
        }
    }

    /// What the assistant message `message`, `of`, makes: its words and its tool calls, in order,
    /// and the marker of a run the user stopped or that failed, with the error Pi recorded. Its
    /// last item ends the turn when the model stopped of itself.
    fn assistant(&mut self, of: &str, message: &Map<String, Value>) -> Vec<Made> {
        let always = [
            "role",
            "api",
            "provider",
            "model",
            "usage",
            "stopReason",
            "timestamp",
        ];
        let known = [
            "content",
            "responseModel",
            "responseId",
            "providerThinkingLevel",
            "thinkingLevel",
            "diagnostics",
            "deferred",
            "errorMessage",
            "rawStopReason",
            "endTurn",
            "durationMs",
        ];
        self.passed.only(of, message, &[&always, &known]);
        self.passed.has(of, message, &always);
        let mut made = Vec::new();
        for (place, tag, block) in self.passed.blocks(of, message) {
            let block_of = format!("{} block of {of}", a(tag));
            match tag {
                "text" => {
                    let known = ["type", "text", "textSignature"];
                    self.passed.only(&block_of, &block, &[&known]);
                    if let Some(said) = self.passed.text(&block_of, &block, "text")
                        && !said.trim().is_empty()
                    {
                        made.push((place, Kind::Text(said.into()), false));
                    }
                }
                // Passed over: the model's reasoning. The neutral model has no kind for it.
                "thinking" => {}
                "toolCall" => {
                    if let Some(call) = self.call(&block_of, &block) {
                        made.push((place, call, false));
                    }
                }
                other => {
                    let what = format!("unknown content type '{other}' of {of}");
                    self.passed.note(what);
                }
            }
        }
        // A marker's place is after every block.
        let after = match message.get("content") {
            Some(Value::Array(list)) => list.len(),
            _ => made.len(),
        };
        match message.get("stopReason").and_then(Value::as_str) {
            Some("stop") => {
                if let Some((_, _, ends_turn)) = made.last_mut() {
                    *ends_turn = true;
                }
            }
            Some("aborted") => made.push((after, Kind::Marker(Marker::Interrupt), false)),
            Some("error") => {
                let error = self.passed.optional(of, message, "errorMessage");
                let failed = Marker::Failed(error.unwrap_or_default().into());
                made.push((after, Kind::Marker(failed), false));
            }
            Some("length" | "toolUse" | "deferred" | "pending") => {}
            Some(other) => self.passed.note(format!("unknown stop reason '{other}'")),
            None => {
                self.passed.optional(of, message, "stopReason");
            }
        }
        made
    }

    /// The tool call of the block `block`, `of`; `None` when it names no tool.
    fn call(&mut self, of: &str, block: &Map<String, Value>) -> Option<Kind> {
        let known = [
            "type",
            "id",
            "name",
            "arguments",
            "thoughtSignature",
            "namespace",
            "argumentsError",
        ];
        self.passed.only(of, block, &[&known]);
        let id = self.passed.text(of, block, "id").unwrap_or_default();
        self.calls.insert(id.into());
        let arguments = self.passed.field(of, block, "arguments");
        // Pi sets the arguments to nothing when the model's were no JSON object, and keeps what
        // the model sent in the error.
        let input = match self.passed.optional(of, block, "argumentsError") {
            Some(error) => Value::String(error.into()),
            None => arguments.cloned().unwrap_or_default(),
        };
        let name = self.passed.text(of, block, "name")?;
        Some(Kind::ToolCall {
            id: id.into(),
            name: match self.passed.optional(of, block, "namespace") {
                Some(namespace) => format!("{namespace}.{name}"),
                None => name.into(),
            },
            input,
        })
    }

    /// What an extension's message makes, `of` with the fields `fields`, those in `base` beside
    /// its own. Its content is the extension's own, and is read only where the type says what it
    /// is.
    fn custom(&mut self, of: &str, fields: &Map<String, Value>, base: &[&str]) -> Vec<Made> {
        match self.passed.text(of, fields, "customType") {
            // The report of a subagent of the `pi-subagents` package, which the assistant answers.
            // The package says nothing of the subagent where Pi defines a field. A report of no
            // words makes no item, as a message of none does.
            Some("subagent-notify") => {
                let known = ["customType", "content", "display", "details"];
                self.passed.only(of, fields, &[base, &known]);
                let text = joined(self.passed.said(of, fields));
                if text.trim().is_empty() {
                    return Vec::new();
                }
                let from = "subagent".into();
                vec![(0, Kind::Work { from, text }, false)]
            }
            // Passed over: context an extension gave the model, ai's own thread view among it
            // (`ai.*`). The user did not say it.
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests;
