//! Pi's session files read into the neutral model. A session file is one session's transcript,
//! one JSON entry a line: a header first, `{type: "session", version, id, timestamp, cwd}`, then
//! entries `{type, id, parentId, timestamp, …}`. Each entry names the one it follows as its
//! parent, so the entries form a tree: going back to an earlier entry (`/tree`) and writing on
//! starts a branch, and nothing is taken out. Pi only appends to the file.
//!
//! Every line is handed over ([`entries`]), on every branch: read, silent, which is known to hold
//! no conversation, or unknown. What is known is named here, one by one, so what a newer Pi writes
//! is unknown until it is named. The reader takes what it understands, down to one content block of
//! a message, and notes the rest by name ([`Notes`]). ai tells its user nothing of that: the test
//! `the_testers_own_sessions_read` fails on it, so that ai's developers hear of it.
//!
//! The file of a fork or a clone begins with copies of the entries it was made from, which keep
//! their ids and times and so are older than the file's header.
//!
//! A thread takes its items from the entries ([`placed`]). An item hangs on the nearest item at or
//! above its entry's parent, past the entries nothing is read of. An entry whose parent is not in
//! the file before it hangs where the entry before it does, so the branch stays whole. The thread
//! follows its newest item, so after a `/tree` the session's branch is the one Pi left until Pi
//! writes on the branch it went back to, as after a Claude Code rewind. The copies in a fork's file
//! read as its own. The items of a file's first lines stay its first items as it grows.
//!
//! An item is named by its entry's id and time, `<id>@<ms>`, and its place in the entry, counted
//! over everything there, so an ai that knows more names it the same. The text and image blocks of
//! a user's message, or of a subagent's report, are one item, at place 0. An unknown block has `b`
//! before its place.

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
    harness::{
        Harness, capture_at, first_line, lines,
        notes::{Notes, a},
        read_on, whole,
    },
    thread::model::{
        Belongs, Entry, EntryPart, Item, Kind, Marker, Parent, Reading, Says, SourceId, Transcript,
    },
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

/// The entries that hold no conversation, by their type.
const SILENT_ENTRIES: &[&str] = &[
    // Pi's own summary of a branch the user left, whose entries are read.
    "branch_summary",
    // A change to what the model is sent of an earlier entry from here on, its own entry unchanged.
    // What was said is read from that entry.
    "context_edit",
    // An extension's state, which no model is sent.
    "custom",
    // A bookmark the user put on an entry, and the session's name.
    "label",
    "session_info",
    // The session's settings: the model and how much it thinks.
    "model_change",
    "thinking_level_change",
    // What work outside the conversation cost in tokens.
    "usage",
];

/// The messages that hold no conversation, by their role: the system prompt and the tools, and a
/// change to them.
const SILENT_ROLES: &[&str] = &["system"];

/// The messages of extensions that hold no conversation, by their `customType`: context an
/// extension gave the model, which the user did not say. Those that begin with `ai.`, ai's own,
/// hold none either.
const SILENT_CUSTOM: &[&str] = &[
    "claude-hook-context",
    "plan-execution-context",
    "plan-mode-context",
];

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
    Ok(Transcript {
        items: items_in(session, path, bytes)?,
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
    items_in(session, path, &bytes)
}

/// The entries of the session file at `path` from byte `from` on.
pub(super) fn entries(path: &Path, from: u64) -> Result<Reading> {
    read_on(path, from, parse)
}

/// The folder the session of the file at `path` ran in: the `cwd` of its header, its first
/// line. Only that line is read, and not checked as [`checked`] checks it, so this reads the file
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

/// The items of `bytes`, the file of `session` at `path`, from its whole lines. A file with no
/// whole line yet holds none, and is not checked.
fn items_in(session: &str, path: &Path, bytes: &[u8]) -> Result<Vec<Item>> {
    let bytes = whole(bytes);
    let first = first_line(bytes);
    if !first.is_empty() {
        checked(session, path, first)?;
    }
    Ok(placed(session, &parse(first, bytes, 0)).0)
}

/// An error unless `line`, the first line of the file at `path`, is the header of `session`, and
/// of no version before the one ai knows ([`VERSION`]). This is for a thread: [`entries`] reads
/// any file.
pub(super) fn checked(session: &str, path: &Path, line: &[u8]) -> Result<()> {
    let path = path.display();
    let header = serde_json::from_slice::<Map<String, Value>>(line).unwrap_or_default();
    let tag = |key: &str| header.get(key).and_then(Value::as_str);
    let (Some("session"), Some(id)) = (tag("type"), tag("id")) else {
        bail!("{path} is no Pi session file: its first line is no 'session' entry with an id.");
    };
    if id != session {
        bail!("{path} belongs to pi session {id}, not {session}.");
    }
    // Version 1 had no field.
    let version = header.get("version").map_or(Some(1), Value::as_u64);
    if let Some(version @ ..VERSION) = version {
        bail!(
            "Cannot read pi session {session}: its file is of version {version}, which Pi \
             rewrites into version {VERSION} when it opens the session, and ai reads no \
             version before {VERSION}. Open the session in Pi once, then read it again: \
             {path}."
        );
    }
    Ok(())
}

/// The entries of `bytes`, whole lines of a session file from its byte `from` on. `first` is the
/// file's first line, its header.
pub(super) fn parse(first: &[u8], bytes: &[u8], from: u64) -> Vec<Entry> {
    let origin = Origin::of(first);
    lines(bytes, from)
        .map(|(offset, line)| entry(&origin, offset, line))
        .collect()
}

/// What a file's header says of where its entries come from.
#[derive(Default)]
struct Origin {
    /// The session the file was made from, when it was: by its id, as its file's name tells it.
    parent: Option<Option<String>>,
    /// When the file was made.
    made: Option<Timestamp>,
}

impl Origin {
    fn of(first: &[u8]) -> Origin {
        let header = serde_json::from_slice::<Map<String, Value>>(first).unwrap_or_default();
        let text = |key: &str| header.get(key).and_then(Value::as_str);
        if text("type") != Some("session") {
            return Origin::default();
        }
        let id = |path: &str| {
            let name = Path::new(path).file_name()?.to_str()?;
            super::session_of(name).map(String::from)
        };
        Origin {
            parent: text("parentSession").map(id),
            made: text("timestamp").and_then(|t| t.parse().ok()),
        }
    }

    /// Where an entry of the time `ts` belongs. A copy keeps its time, so it is older than the file.
    fn belongs(&self, ts: Option<Timestamp>) -> Belongs {
        match (&self.parent, ts, self.made) {
            (Some(parent), Some(ts), Some(made)) if ts < made => Belongs::Copy(parent.clone()),
            _ => Belongs::Main,
        }
    }
}

/// The entry of the line `line`, which starts at byte `offset`, of a file that `origin` tells of.
fn entry(origin: &Origin, offset: u64, line: &[u8]) -> Entry {
    let mut it = Line::default();
    let value = serde_json::from_slice::<Value>(line).ok();
    let mut entry = Entry {
        offset,
        line: line.into(),
        id: None,
        parent: Parent::Untold,
        ts: None,
        belongs: Belongs::Main,
        says: Says::Unknown,
        // Pi writes no record of a turn's end.
        turn_end: None,
        unknown: Vec::new(),
    };
    match value.as_ref().map(Value::as_object) {
        // Pi's own loader skips a blank line.
        None if line.trim_ascii().is_empty() => entry.says = Says::Nothing,
        // A line Pi was killed in the middle of. When it opens the session again it ends the torn
        // line with a newline and writes on, so the torn text stays in the file for good, and Pi's
        // own loader skips it.
        None => it.notes.note("a line that is no JSON"),
        Some(None) => it.notes.note("a line that is no entry"),
        Some(Some(fields)) => {
            let tag = fields.get("type").and_then(Value::as_str);
            let of = match tag {
                Some("session") => "the header".into(),
                Some(tag) => format!("{} entry", a(tag)),
                None => "an entry of no type".to_string(),
            };
            if tag == Some("session") && offset > 0 {
                // It is no entry of the session, so neither its id nor its time is one's.
                it.notes.note("a header after the first line");
            } else if tag == Some("session") {
                entry.id = it.notes.text(&of, fields, "id").map(String::from);
                entry.ts = it.notes.time(&of, fields);
                entry.says = it.header(&of, fields);
            } else {
                entry.id = it.notes.text(&of, fields, "id").map(String::from);
                entry.parent = match it.notes.field(&of, fields, "parentId") {
                    Some(Value::Null) => Parent::Root,
                    Some(Value::String(parent)) => Parent::Entry(parent.clone()),
                    Some(other) => {
                        it.notes.odd(&of, "parentId", other);
                        Parent::Untold
                    }
                    None => Parent::Untold,
                };
                entry.ts = it.notes.time(&of, fields);
                entry.belongs = origin.belongs(entry.ts);
                entry.says = it.says(&of, tag, fields);
            }
        }
    }
    entry.unknown = it.notes.0;
    entry
}

/// The items a thread holds of `entries`, every one of the file of `session`, and what of their ties
/// was not found.
fn placed(session: &str, entries: &[Entry]) -> (Vec<Item>, Notes) {
    let mut notes = Notes::default();
    let mut items: Vec<Item> = Vec::new();
    // Every entry so far, by its id, with the nearest item at or above it: its own last item, else
    // that of its parent.
    let mut nearest: HashMap<&str, Option<usize>> = HashMap::new();
    // The nearest item at or above the last entry, and that entry's time.
    let mut last = None;
    let mut ts = Timestamp::UNIX_EPOCH;
    let mut calls: HashSet<&str> = HashSet::new();
    for (n, entry) in (1..).zip(entries) {
        ts = entry.ts.unwrap_or(ts);
        // The header.
        if n == 1 {
            continue;
        }
        // Pi writes an entry where the one before it left off, unless the user went back between
        // the two.
        let mut here = match &entry.parent {
            Parent::Root => None,
            Parent::Untold => last,
            Parent::Entry(parent) => nearest.get(parent.as_str()).copied().unwrap_or_else(|| {
                notes.note("a parent that is no entry before its child");
                last
            }),
        };
        let id = entry.id.as_deref();
        let again = id.is_some_and(|id| nearest.contains_key(id));
        if again {
            notes.note("an id an entry before it has");
        }
        // An entry's name is its items' in the thread, across sessions. Pi's ids are 8 random hex
        // digits, checked only within a file, so entries of two sessions can share one: the time
        // tells them apart, and a fork's copy of an entry has both. An entry that lacks either, or
        // whose id one before it has, is named by its session and line, which stay as they are.
        let name = match (id, entry.ts) {
            (Some(id), Some(time)) if !again => format!("{id}@{}", time.as_millisecond()),
            _ => format!("{session}:{n}"),
        };
        for (part, kind, is_final) in entry.read() {
            match kind {
                Kind::ToolCall { id, .. } => {
                    calls.insert(id);
                }
                Kind::ToolResult { id, .. } if !id.is_empty() && !calls.contains(id.as_str()) => {
                    notes.note("a result of no tool call before it");
                }
                _ => {}
            }
            items.push(Item {
                id: SourceId {
                    harness: Harness::Pi.name().into(),
                    session: session.into(),
                    entry: match &part.mark {
                        None => name.clone(),
                        Some(mark) => format!("{name}.{mark}"),
                    },
                },
                parent: here.map(|p: usize| items[p].id.clone()),
                ts,
                kind: kind.clone(),
                ends_turn: is_final,
            });
            here = Some(items.len() - 1);
        }
        if let Some(id) = id {
            nearest.insert(id, here);
        }
        last = here;
    }
    (items, notes)
}

/// A content block's type and its fields.
type Block<'v> = (&'v str, Cow<'v, Map<String, Value>>);

/// What the content of a message says.
#[derive(Default)]
struct Said<'v> {
    /// Its texts and images, each with its type.
    words: Vec<(&'v str, String)>,
    /// The place of each block that cannot be read.
    unknown: Vec<usize>,
}

impl Said<'_> {
    /// An entry of this content: `kind`, which its words make, then a part for each block that is
    /// unknown.
    fn says(self, kind: Option<Kind>) -> Says {
        let read = kind.map(|kind| EntryPart::read(0, kind));
        let unknown = self.unknown.into_iter().map(EntryPart::unknown);
        Says::of(read.into_iter().chain(unknown).collect())
    }
}

/// The texts of `words`, a line each.
fn joined(words: &[(&str, String)]) -> String {
    let texts: Vec<&str> = words.iter().map(|(_, text)| text.as_str()).collect();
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

/// A line as it is read, with what of it ai does not know.
#[derive(Default)]
struct Line {
    notes: Notes,
}

impl Line {
    /// What the entry `entry`, `of`, of type `tag`, says.
    fn says(&mut self, of: &str, tag: Option<&str>, entry: &Map<String, Value>) -> Says {
        match tag {
            Some("message") => {
                self.notes.only(of, entry, &[&BASE, &["message"]]);
                match self.notes.field(of, entry, "message") {
                    Some(Value::Object(message)) => return self.message(message),
                    Some(other) => self.notes.odd(of, "message", other),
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
                self.notes.only(of, entry, &[&BASE, &known]);
                // `firstKeptEntryId` is not asked for: a compaction the migration from version 1
                // rewrote can lack it. The summary Pi or an extension wrote is not carried: the
                // entries it sums up stay in the file, and are read.
                self.notes.has(of, entry, &["summary", "tokensBefore"]);
                return Says::Parts(vec![
                    EntryPart::read(0, Kind::Marker(Marker::Compaction)),
                    EntryPart::read(1, Kind::Marker(Marker::Summary)),
                ]);
            }
            Some(silent) if SILENT_ENTRIES.contains(&silent) => return Says::Nothing,
            Some(other) => self.notes.note(format!("unknown entry type '{other}'")),
            None => self.notes.note("an entry of no type"),
        }
        Says::Unknown
    }

    /// What the header `header`, `of`, says.
    fn header(&mut self, of: &str, header: &Map<String, Value>) -> Says {
        match header.get("version").map(|v| (v, v.as_u64())) {
            Some((_, Some(newer))) if newer > VERSION => {
                self.notes.note(format!("unknown file version {newer}"));
            }
            Some((odd, None)) => self.notes.odd(of, "version", odd),
            // ai knows [`VERSION`], and that the versions before it were.
            _ => {}
        }
        self.notes.has(of, header, &["cwd"]);
        Says::Nothing
    }

    /// The blocks of the content of `of`: a text reads as one text block. There are none when it is
    /// absent or null, as Pi's loader reads it: a file an older Pi, a migration or a fork wrote can
    /// lack it. A block that is no object, or has no type, is `None` in its place. All of it is
    /// `None` when it is of a type Pi does not write there.
    fn blocks<'v>(
        &mut self,
        of: &str,
        fields: &'v Map<String, Value>,
    ) -> Option<Vec<Option<Block<'v>>>> {
        let list = match fields.get("content") {
            None | Some(Value::Null) => return Some(Vec::new()),
            Some(Value::String(text)) => {
                let fields = [("type", "text"), ("text", text.as_str())];
                let fields = fields.map(|(k, v)| (k.into(), v.into()));
                let block = ("text", Cow::Owned(fields.into_iter().collect()));
                return Some(vec![Some(block)]);
            }
            Some(Value::Array(list)) => list,
            Some(value) => {
                self.notes.odd(of, "content", value);
                return None;
            }
        };
        let block_of = format!("a content block of {of}");
        let block = |block: &'v Value| {
            let Some(fields) = block.as_object() else {
                self.notes.note(format!("{block_of} that is no object"));
                return None;
            };
            let tag = self.notes.text(&block_of, fields, "type")?;
            Some((tag, Cow::Borrowed(fields)))
        };
        Some(list.iter().map(block).collect())
    }

    /// What the content of `of` says; `None` when it is of a type Pi does not write there.
    fn said<'v>(&mut self, of: &str, fields: &'v Map<String, Value>) -> Option<Said<'v>> {
        let mut said = Said::default();
        for (place, block) in self.blocks(of, fields)?.into_iter().enumerate() {
            match block.and_then(|(tag, block)| Some((tag, self.word(of, tag, &block)?))) {
                Some(word) => said.words.push(word),
                None => said.unknown.push(place),
            }
        }
        Some(said)
    }

    /// What the block `block` of `of`, of type `tag`, says: a text as it is and an image `[image]`;
    /// `None` for any other.
    fn word(&mut self, of: &str, tag: &str, block: &Map<String, Value>) -> Option<String> {
        let block_of = format!("{} block of {of}", a(tag));
        match tag {
            "text" => {
                // `isDocument`: what the migration from version 1 left of a document attached to a
                // prompt, whose text is the block's own.
                let known = ["type", "text", "textSignature", "isDocument"];
                self.notes.only(&block_of, block, &[&known]);
                self.notes.text(&block_of, block, "text").map(String::from)
            }
            "image" => {
                self.notes
                    .only(&block_of, block, &[&["type", "data", "mimeType"]]);
                self.notes.has(&block_of, block, &["data", "mimeType"]);
                Some("[image]".into())
            }
            other => {
                self.notes
                    .note(format!("unknown content type '{other}' of {of}"));
                None
            }
        }
    }

    /// What the message `message` of a `message` entry says.
    fn message(&mut self, message: &Map<String, Value>) -> Says {
        let Some(role) = self.notes.text("a message", message, "role") else {
            return Says::Unknown;
        };
        let of = format!("{} message", a(role));
        let of = of.as_str();
        match role {
            "user" => {
                // `attachments`: what the migration from version 1 left of a prompt's
                // attachments, which its content holds.
                let known = ["role", "content", "timestamp", "attachments"];
                self.notes.only(of, message, &[&known]);
                self.notes.has(of, message, &["timestamp"]);
                let Some(mut said) = self.said(of, message) else {
                    return Says::Unknown;
                };
                // Pi writes the prompt's text first, its images after. An empty text says
                // nothing, as in a prompt of an image alone.
                if let Some(("text", first)) = said.words.first_mut()
                    && let Some(typed) = skill(first)
                {
                    *first = typed;
                }
                said.words.retain(|(_, text)| !text.trim().is_empty());
                let words = (!said.words.is_empty()).then(|| Kind::User(joined(&said.words)));
                said.says(words)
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
                self.notes.only(of, message, &[&known]);
                let always = ["toolName", "isError", "timestamp"];
                self.notes.has(of, message, &always);
                let id = self.notes.text(of, message, "toolCallId");
                // A block ai does not know is noted, and left out of the output.
                let said = self.said(of, message).unwrap_or_default();
                Says::one(Kind::ToolResult {
                    id: id.unwrap_or_default().into(),
                    output: joined(&said.words),
                    is_error: self.notes.flag(of, message, "isError"),
                })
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
                self.notes.only(of, message, &[&known]);
                let always = ["output", "cancelled", "truncated", "timestamp"];
                self.notes.has(of, message, &always);
                let bang = match self.notes.flag(of, message, "excludeFromContext") {
                    true => "!!",
                    false => "!",
                };
                match self.notes.text(of, message, "command") {
                    Some(command) => Says::one(Kind::User(format!("{bang}{command}"))),
                    None => Says::Unknown,
                }
            }
            // An extension's message, as Pi wrote one before version 3 named it `custom` and
            // before it was given an entry of its own.
            "custom" => self.custom(of, message, &["role", "timestamp"]),
            silent if SILENT_ROLES.contains(&silent) => Says::Nothing,
            other => {
                self.notes.note(format!("unknown role '{other}'"));
                Says::Unknown
            }
        }
    }

    /// What the assistant message `message`, `of`, says: its words, its tool calls and the blocks
    /// that are unknown, in order, and the marker of a run the user stopped or that failed, with
    /// the error Pi recorded. The last part that is read ends the model's last reply when it stopped of
    /// itself.
    fn assistant(&mut self, of: &str, message: &Map<String, Value>) -> Says {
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
        self.notes.only(of, message, &[&always, &known]);
        self.notes.has(of, message, &always);
        let blocks = self.blocks(of, message);
        let is_unknown = blocks.is_none();
        let mut parts = Vec::new();
        for (place, block) in blocks.into_iter().flatten().enumerate() {
            parts.extend(self.block(of, place, block));
        }
        // A marker's place is after every block.
        let after = match message.get("content") {
            Some(Value::Array(list)) => list.len(),
            _ => parts.len(),
        };
        match message.get("stopReason").and_then(Value::as_str) {
            Some("stop") => EntryPart::mark_final(&mut parts),
            Some("aborted") => parts.push(EntryPart::read(after, Kind::Marker(Marker::Interrupt))),
            Some("error") => {
                let error = self.notes.optional(of, message, "errorMessage");
                let failed = Marker::Failed(error.unwrap_or_default().into());
                parts.push(EntryPart::read(after, Kind::Marker(failed)));
            }
            Some("length" | "toolUse" | "deferred" | "pending") => {}
            Some(other) => self.notes.note(format!("unknown stop reason '{other}'")),
            None => {
                self.notes.optional(of, message, "stopReason");
            }
        }
        // Content of a type Pi does not write there makes the entry unknown, unless the run was
        // stopped or failed: that entry is read, as its marker alone, and the content is noted.
        match is_unknown && parts.is_empty() {
            true => Says::Unknown,
            false => Says::of(parts),
        }
    }

    /// The part made of the block `block` at `place` of the assistant message `of`. A blank text makes
    /// none, and neither does the model's reasoning: the neutral model has no kind for it.
    fn block(&mut self, of: &str, place: usize, block: Option<Block>) -> Option<EntryPart> {
        let Some((tag, block)) = block else {
            return Some(EntryPart::unknown(place));
        };
        let block_of = format!("{} block of {of}", a(tag));
        let kind = match tag {
            "text" => {
                let known = ["type", "text", "textSignature"];
                self.notes.only(&block_of, &block, &[&known]);
                match self.notes.text(&block_of, &block, "text") {
                    Some(said) if said.trim().is_empty() => return None,
                    said => said.map(|said| Kind::Text(said.into())),
                }
            }
            "thinking" => return None,
            "toolCall" => self.call(&block_of, &block),
            other => {
                self.notes
                    .note(format!("unknown content type '{other}' of {of}"));
                None
            }
        };
        Some(match kind {
            Some(kind) => EntryPart::read(place, kind),
            None => EntryPart::unknown(place),
        })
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
        self.notes.only(of, block, &[&known]);
        let id = self.notes.text(of, block, "id").unwrap_or_default();
        let arguments = self.notes.field(of, block, "arguments");
        // Pi sets the arguments to nothing when the model's were no JSON object, and keeps what
        // the model sent in the error.
        let input = match self.notes.optional(of, block, "argumentsError") {
            Some(error) => Value::String(error.into()),
            None => arguments.cloned().unwrap_or_default(),
        };
        let name = self.notes.text(of, block, "name")?;
        Some(Kind::ToolCall {
            id: id.into(),
            name: match self.notes.optional(of, block, "namespace") {
                Some(namespace) => format!("{namespace}.{name}"),
                None => name.into(),
            },
            input,
        })
    }

    /// What an extension's message says, `of` with the fields `fields`, those in `base` beside
    /// its own. Its content is the extension's own, and is read only where the type says what it
    /// is.
    fn custom(&mut self, of: &str, fields: &Map<String, Value>, base: &[&str]) -> Says {
        match self.notes.text(of, fields, "customType") {
            // The report of a subagent of the `pi-subagents` package, which the assistant answers.
            // The package says nothing of the subagent where Pi defines a field. A report of no
            // words is none, as a message of none is.
            Some("subagent-notify") => {
                let known = ["customType", "content", "display", "details"];
                self.notes.only(of, fields, &[base, &known]);
                let Some(said) = self.said(of, fields) else {
                    return Says::Unknown;
                };
                let text = joined(&said.words);
                let from = "subagent".into();
                said.says((!text.trim().is_empty()).then_some(Kind::Work { from, text }))
            }
            Some(silent) if silent.starts_with("ai.") || SILENT_CUSTOM.contains(&silent) => {
                Says::Nothing
            }
            Some(other) => {
                self.notes.note(format!("unknown customType '{other}'"));
                Says::Unknown
            }
            None => Says::Unknown,
        }
    }
}

#[cfg(test)]
mod tests;
