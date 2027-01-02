//! Claude Code's transcripts read into the neutral model: a session's transcript, the files of
//! its companion folder, the transcript's path without its extension, and its subagents'
//! transcripts there, `subagents/agent-<agent>.jsonl`.
//!
//! A session moved to the background goes on in another, whose folder links to the subagents'
//! files in the first one's. A subagent that still runs goes on there and writes on through the
//! link, so its transcript is one file, in the first session's folder. It is read from either
//! session, as the first one's: the first may never run again, and a thread knows an entry by its
//! id, whichever session it met it in. It is a file of the first session alone.
//!
//! Every line is handed over ([`entries`]): read, silent, which is known to hold no conversation,
//! or unknown. What is read and what is silent is named here, one by one, so what a newer Claude
//! Code writes is unknown until it is named. A line of the conversation has an id, its `uuid`; the
//! others are Claude Code's own books and are never read. A thread takes its items from the
//! entries ([`Chain`]).
//!
//! A session begun as a copy of another, by a fork or a move to the background, holds the other's
//! entries under their own ids. Nothing in the line or the file says where the copy ends, so they
//! read as the session's: what tells one is that another session holds an entry of the same id.

use std::{
    collections::{BTreeMap, HashMap},
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use serde_json::Value;

use crate::{
    harness::{Harness, Onward, capture_at, first_line, lines, notes::Notes, read_on, tail, whole},
    thread::model::{
        Belongs, Entry, EntryPart, Item, Kind, Marker, Parent, Reading, Says, SourceId, Subagent,
        Transcript, TurnEnd,
    },
};

const INTERRUPT: &str = "[Request interrupted by user";

/// The session's transcript at `path` and its companion folder's files, read into items; empty
/// while neither is there.
pub(super) fn read(session: &str, path: &Path) -> Result<Transcript> {
    let (files, links) = capture(path)?;
    if files.is_empty() {
        return Ok(Transcript::default());
    }
    let name = Path::new(
        path.file_name()
            .context("A transcript needs a file name.")?,
    );
    let dir = path
        .parent()
        .context("A transcript needs a parent directory.")?;
    let items = files
        .get(name)
        .map_or_else(Vec::new, |bytes| parse_bytes(session, bytes));
    let agents = subagents_from(dir, &files, &links, &name.with_extension(""), session)?;
    let rewritten = files.keys().filter(|f| rewrites(f)).cloned().collect();
    Ok(Transcript {
        items,
        agents,
        files,
        rewritten,
        dir: dir.to_path_buf(),
        main: name.to_path_buf(),
    })
}

/// The items of the transcript at `path` alone, whatever sits beside it; an error while there is
/// no file.
pub(super) fn items(session: &str, path: &Path) -> Result<Vec<Item>> {
    let bytes = fs::read(path).with_context(|| format!("Cannot read {}.", path.display()))?;
    Ok(parse_bytes(session, &bytes))
}

/// The entries of the transcript at `path`, a session's or a subagent's, from byte `from` on.
pub(super) fn entries(path: &Path, from: u64) -> Result<Reading> {
    read_on(path, from, parse)
}

/// The files of a session, by their path in the transcript's directory.
type Files = BTreeMap<PathBuf, Vec<u8>>;

/// The files of other sessions' subagents a session's `subagents` folder links to, by name: the
/// session whose folder holds each, and its bytes.
type Links = BTreeMap<String, (String, Vec<u8>)>;

/// The files of the session whose transcript is at `path`: the transcript, and every file under
/// its companion folder, the transcript's path without its extension. Beside them, the subagents'
/// files of other sessions that folder links to ([`linked`]); any other link is an error.
fn capture(path: &Path) -> Result<(Files, Links)> {
    let parent = path
        .parent()
        .context("A transcript needs a parent directory.")?;
    let (mut files, mut links) = (Files::new(), Links::new());
    capture_at(path, parent, &mut files, false, &mut |_| Ok(false))?;
    let companion = path.with_extension("");
    if companion != path {
        let agents = companion.join("subagents");
        capture_at(&companion, parent, &mut files, true, &mut |link| {
            if link.parent() != Some(&agents) {
                return Ok(false);
            }
            let Some(l) = linked(link, parent)? else {
                return Ok(false);
            };
            if let Some(bytes) = l.bytes {
                links.insert(l.name, (l.session, bytes));
            }
            Ok(true)
        })?;
    }
    Ok((files, links))
}

/// A subagent's file that another session's folder links to: its name, the session whose folder
/// holds it, and its bytes, none when it is gone, as when Claude Code deleted that session or the
/// folder of them all was moved.
struct Linked {
    name: String,
    session: String,
    bytes: Option<Vec<u8>>,
}

/// The file `link` leads to, when it is a subagent's file of the same name of another session of
/// the project folder `dir`: `<session>/subagents/agent-<agent>.jsonl` or its `.meta.json`. Of a
/// file that is gone, only its path is asked to end so. `None` for a link to anything else.
fn linked(link: &Path, dir: &Path) -> Result<Option<Linked>> {
    let cannot = || format!("Cannot read {}.", link.display());
    let (file, is_gone) = match fs::canonicalize(link) {
        Ok(file) => (file, false),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            (fs::read_link(link).with_context(cannot)?, true)
        }
        Err(e) => return Err(e).with_context(cannot),
    };
    let session = file.parent().and_then(Path::parent);
    let project = session.and_then(Path::parent);
    let dir = fs::canonicalize(dir).with_context(cannot)?;
    let is_here = is_gone || project == Some(dir.as_path());
    let names = session
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .zip(link.file_name().and_then(|n| n.to_str()));
    let Some((session, name)) = names else {
        return Ok(None);
    };
    if !is_here || !is_agents(&file) || file.file_name() != link.file_name() {
        return Ok(None);
    }
    let bytes = match is_gone {
        true => None,
        false if !file.is_file() => return Ok(None),
        false => Some(fs::read(&file).with_context(cannot)?),
    };
    Ok(Some(Linked {
        name: name.into(),
        session: session.into(),
        bytes,
    }))
}

fn parse_bytes(session: &str, bytes: &[u8]) -> Vec<Item> {
    let mut chain = Chain::default();
    chain.read(session, bytes);
    chain.items
}

/// The entries of `bytes`, whole lines of a transcript from its byte `from` on.
pub(super) fn parse(_first: &[u8], bytes: &[u8], from: u64) -> Vec<Entry> {
    lines(bytes, from)
        .map(|(offset, line)| entry(offset, line))
        .collect()
}

/// The entry of the line `line`, which starts at byte `offset`.
fn entry(offset: u64, line: &[u8]) -> Entry {
    let mut notes = Notes::default();
    let text = String::from_utf8_lossy(line);
    let v = serde_json::from_str::<Value>(&text).ok();
    let says = match &v {
        None if text.trim().is_empty() => Says::Nothing,
        None => {
            notes.note("a line that is no JSON");
            Says::Unknown
        }
        Some(v) if v["uuid"].is_string() => says(v, &mut notes),
        Some(v) => book(v, &mut notes),
    };
    let v = v.unwrap_or_default();
    let ts = v["timestamp"].as_str().and_then(|t| t.parse().ok());
    if ts.is_none() && v["uuid"].is_string() {
        notes.note("an entry of no time that can be read");
    }
    let agent = v["agentId"].as_str().map(String::from);
    Entry {
        offset,
        line: line.into(),
        id: v["uuid"].as_str().map(String::from),
        parent: match v["parentUuid"].as_str().or(v["logicalParentUuid"].as_str()) {
            Some(parent) => Parent::Entry(parent.into()),
            None if v.get("parentUuid").is_some() => Parent::Root,
            None => Parent::Untold,
        },
        ts,
        belongs: match is_of_subagent(&v) {
            true => Belongs::Subagent(agent),
            false => Belongs::Main,
        },
        says,
        turn_end: turn_end(&v),
        unknown: notes.0,
    }
}

/// Whether the line `v` is of a subagent, as it tells itself.
fn is_of_subagent(v: &Value) -> bool {
    v["agentId"].is_string() || v["isSidechain"] == true
}

/// How a turn ended, when the line `v` is Claude Code's own record of its end.
fn turn_end(v: &Value) -> Option<TurnEnd> {
    // Written once the turn is over, after its Stop hooks: in a session in the terminal, and
    // neither in a subagent's transcript nor by `claude -p`.
    let is_over = v["type"] == "system" && v["subtype"] == "turn_duration";
    if is_over || is_last_output(v) {
        return Some(TurnEnd::Over);
    }
    // Where the model had made a tool call before the error, the tool still runs and the turn goes on.
    let goes_on = v["message"]["stop_reason"] == "tool_use";
    (is_failed_run(v) && !goes_on).then_some(TurnEnd::Stopped)
}

/// Whether the line `v` is the output of a tool that ends the turn, such as the one a subagent hands
/// its report back with. Claude Code passes over the mark on an error, and the turn goes on.
fn is_last_output(v: &Value) -> bool {
    let blocks = v["message"]["content"].as_array().into_iter().flatten();
    let mut outputs = blocks.filter(|b| b["type"] == "tool_result").peekable();
    v["type"] == "user"
        && v["toolEndsTurn"] == true
        && outputs.peek().is_some()
        && outputs.all(|output| output["is_error"] != true)
}

/// Whether the line `v` is the error that Claude Code wrote in place of a reply when the run failed.
fn is_failed_run(v: &Value) -> bool {
    v["type"] == "assistant"
        && v["message"]["model"] == "<synthetic>"
        && v["isApiErrorMessage"] == true
}

/// The sessions the last 64 KB of the transcript at `path` say its session went on in, each with
/// its transcript beside this one. A session starts just after the one before it says so, which
/// is then near the end. It is not found once the one before, resumed, has written more than
/// that: a session moved on from one no thread met is then on no thread.
pub(super) fn went_on_in(path: &Path) -> Vec<Onward> {
    let is_id = |s: &str| s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    values(&tail(path).unwrap_or_default())
        .filter(|v| v["type"] == "continued-in")
        .filter_map(|v| {
            let session = v["continuedInSessionId"].as_str()?;
            (!session.is_empty() && is_id(session)).then(|| Onward {
                session: session.into(),
                transcript: path.with_file_name(format!("{session}.jsonl")),
                at: v["timestamp"].as_str().and_then(|t| t.parse().ok()),
            })
        })
        .collect()
}

/// Whether `path` is named as a file of a subagent: `subagents/agent-<agent>.jsonl`, or its
/// `.meta.json`.
fn is_agents(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str());
    path.parent().and_then(Path::file_name) == Some("subagents".as_ref())
        && name.is_some_and(|n| {
            n.starts_with("agent-") && (n.ends_with(".jsonl") || n.ends_with(".meta.json"))
        })
}

/// Whether Claude Code rewrites the session file at `path`, relative to the transcript's
/// directory or absolute, in place by design rather than only appending to it: a subagent's
/// `<session>/subagents/agent-<agent>.meta.json`, rewritten as the subagent's state changes.
pub(super) fn rewrites(path: &Path) -> bool {
    is_agents(path) && path.extension() == Some("json".as_ref())
}

/// The subagents in `files`, the session's files by their path in `dir`, under `companion`, the
/// transcript's name without its extension, and those in `links`, each as of the session whose
/// folder holds it. A subagent that ran on through a `/clear` wrote its entries before it under
/// another session; it is read whole, [`earlier`] parts first.
fn subagents_from(
    dir: &Path,
    files: &Files,
    links: &Links,
    companion: &Path,
    session: &str,
) -> Result<Vec<Subagent>> {
    let agents = companion.join("subagents");
    let own = files
        .iter()
        .filter(|(file, _)| file.parent() == Some(agents.as_path()))
        .filter_map(|(file, bytes)| Some((file.file_name()?.to_str()?, session, companion, bytes)));
    let others = links
        .iter()
        .map(|(name, (s, bytes))| (name.as_str(), s.as_str(), Path::new(s), bytes));
    let mut out = Vec::new();
    for (name, session, companion, bytes) in own.chain(others) {
        let Some(agent) = name
            .strip_prefix("agent-")
            .and_then(|n| n.strip_suffix(".jsonl"))
        else {
            continue;
        };
        let meta = format!("agent-{agent}.meta.json");
        let meta: Value = files
            .get(&agents.join(&meta))
            .or(links.get(&meta).map(|(_, bytes)| bytes))
            .and_then(|b| serde_json::from_slice(b).ok())
            .unwrap_or_default();
        let field = |k: &str| meta[k].as_str().unwrap_or_default().to_string();
        let before = match first_parent(bytes) {
            Some(parent) => earlier(dir, companion, name, parent)?,
            None => Vec::new(),
        };
        let mut chain = Chain::default();
        for (session, bytes) in &before {
            chain.read(session, bytes);
        }
        chain.read(session, bytes);
        out.push(Subagent {
            agent: agent.into(),
            agent_type: field("agentType"),
            description: field("description"),
            call: meta["toolUseId"].as_str().map(String::from),
            items: chain.items,
        });
    }
    out.sort_by(|a, b| a.agent.cmp(&b.agent));
    Ok(out)
}

/// Each of a transcript's whole lines as JSON; a line that is none is skipped.
fn values(bytes: &[u8]) -> impl Iterator<Item = Value> {
    whole(bytes)
        .split(|&b| b == b'\n')
        .filter_map(|l| serde_json::from_slice(l).ok())
}

/// The entry a transcript's first entry names as its parent: none where the transcript begins
/// its conversation, the last entry written before a `/clear` where a subagent ran on through
/// it.
fn first_parent(bytes: &[u8]) -> Option<String> {
    let first = values(bytes).find(|v| v["uuid"].is_string())?;
    first["parentUuid"]
        .as_str()
        .or(first["logicalParentUuid"].as_str())
        .map(String::from)
}

/// What the subagent whose transcript is named `file` wrote before the entry that hangs on
/// `parent`, oldest first, each part with its session. A `/clear` moves a running subagent's
/// transcript to the new session's folder: each part sits under another session of `dir`,
/// beside `companion`, and the first entry of one names the last of the part before it. A link to
/// a part ([`linked`]) is passed over: the part is in another folder of `dir`, read there.
fn earlier(
    dir: &Path,
    companion: &Path,
    file: &str,
    parent: String,
) -> Result<Vec<(String, Vec<u8>)>> {
    let cannot = |p: &Path| format!("Cannot read {}.", p.display());
    let mut parts = Vec::new();
    for e in fs::read_dir(dir).with_context(|| cannot(dir))? {
        let e = e.with_context(|| cannot(dir))?;
        let name = e.file_name();
        let Some(session) = name.to_str().filter(|s| Path::new(s) != companion) else {
            continue;
        };
        let part = e.path().join("subagents").join(file);
        if part.is_symlink() {
            continue;
        }
        match fs::read(&part) {
            Ok(bytes) => parts.push((session.to_string(), bytes)),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) => {}
            Err(e) => return Err(e).with_context(|| cannot(&part)),
        }
    }
    let mut out = Vec::new();
    let mut parent = Some(parent);
    while let Some(p) = parent {
        let holds = |bytes: &[u8]| {
            memchr::memmem::find(bytes, p.as_bytes()).is_some()
                && values(bytes).any(|v| v["uuid"] == p.as_str())
        };
        let Some(at) = parts.iter().position(|(_, bytes)| holds(bytes)) else {
            break;
        };
        let part = parts.swap_remove(at);
        parent = first_parent(&part.1);
        out.push(part);
    }
    out.reverse();
    Ok(out)
}

/// The items a thread holds of a transcript, as far as it is read: every entry with an id, by it,
/// and the items made of what is read of them.
#[derive(Default)]
struct Chain {
    /// The session that wrote the part being read.
    session: String,
    entries: HashMap<String, Link>,
    /// The last chain entry read: the parent of an entry whose parent was never written.
    previous: Option<String>,
    items: Vec<Item>,
    children: Vec<Vec<usize>>,
    calls: HashMap<String, usize>,
}

/// `e` as a thread takes it. A thread leaves out a command the user ran with `!` and the error of a
/// failed run, and has an agent's notice that asks no reply of the model ([`is_for_the_record`]).
fn for_thread(mut e: Entry) -> Entry {
    let is_bang = |kind: &Kind| matches!(kind, Kind::User(s) if s.starts_with('!'));
    let is_failed = |kind: &Kind| matches!(kind, Kind::Marker(Marker::Failed(_)));
    let first = e.read().next().map(|(_, kind, _)| kind);
    if first.is_some_and(is_failed) {
        e.says = Says::Nothing;
        return e;
    }
    let is_kept = e.says == Says::Nothing
        && memchr::memmem::find(&e.line, FOR_THE_RECORD.as_bytes()).is_some();
    if !is_kept && !first.is_some_and(is_bang) {
        return e;
    }
    let line = String::from_utf8_lossy(&e.line);
    let v = serde_json::from_str::<Value>(&line).unwrap_or_default();
    let content = &v["message"]["content"];
    if is_kept {
        let is_user = v["type"] == "user" && is_for_the_record(&v);
        if let Some(work) = work(&v["origin"], content).filter(|_| is_user) {
            e.says = message(work, content, &mut Notes::default());
        }
    } else if shell(&text(content)).is_some() {
        e.says = Says::Nothing;
    }
    e
}

/// An entry's place among the others.
struct Link {
    parent: Option<String>,
    /// The last item made from it; none for an entry nothing is read of.
    item: Option<usize>,
}

impl Chain {
    /// Reads the whole lines of `bytes`, a part of the transcript that `session` wrote, after
    /// the parts read before it.
    fn read(&mut self, session: &str, bytes: &[u8]) {
        self.session = session.into();
        let bytes = whole(bytes);
        for entry in parse(first_line(bytes), bytes, 0) {
            self.push(&for_thread(entry));
        }
    }

    /// Makes an item of each part of `e` that is read. An entry without an id makes none, nor does
    /// one whose id an entry before it has, nor one without a time.
    fn push(&mut self, e: &Entry) {
        let Some(uuid) = &e.id else {
            return;
        };
        if self.entries.contains_key(uuid) {
            return;
        }
        let parent = match &e.parent {
            Parent::Entry(p) if self.entries.contains_key(p) => Some(p.clone()),
            Parent::Entry(_) => self.previous.clone(),
            Parent::Root | Parent::Untold => None,
        };
        let mut last = None;
        for (part, kind, is_final) in e.read().filter(|_| e.ts.is_some()) {
            let up = match (last, kind) {
                (Some(prev), _) => Some(prev),
                (None, Kind::ToolResult { id, .. }) if self.calls.contains_key(id) => {
                    Some(self.tip(self.calls[id]))
                }
                _ => self.anchor(parent.as_deref()).map(|a| self.settle(a)),
            };
            let i = self.items.len();
            if let Kind::ToolCall { id, .. } = kind {
                self.calls.insert(id.clone(), i);
            }
            let entry = match &part.mark {
                None => uuid.clone(),
                Some(mark) => format!("{uuid}.{mark}"),
            };
            self.items.push(Item {
                id: self.id(entry),
                parent: up.map(|p| self.items[p].id.clone()),
                ts: e.ts.unwrap_or_default(),
                kind: kind.clone(),
                ends_turn: is_final,
            });
            self.children.push(Vec::new());
            if let Some(p) = up {
                self.children[p].push(i);
            }
            last = Some(i);
        }
        self.entries
            .insert(uuid.clone(), Link { parent, item: last });
        self.previous = Some(uuid.clone());
    }

    fn id(&self, entry: String) -> SourceId {
        SourceId {
            harness: Harness::Claude.name().into(),
            session: self.session.clone(),
            entry,
        }
    }

    /// The nearest item at or above the entry `uuid`, past those nothing is read of.
    fn anchor<'a>(&'a self, mut uuid: Option<&'a str>) -> Option<usize> {
        for _ in 0..=self.entries.len() {
            let e = self.entries.get(uuid?)?;
            if e.item.is_some() {
                return e.item;
            }
            uuid = e.parent.as_deref();
        }
        None
    }

    /// The newest item under `i`: where a tool result lands, after its parallel calls and
    /// the results before it.
    fn tip(&self, mut i: usize) -> usize {
        while let Some(&c) = self.children[i].last() {
            i = c;
        }
        i
    }

    /// `i`, or the last tool result chained after it: a message hung on a call or an
    /// earlier result continues after the results.
    fn settle(&self, mut i: usize) -> usize {
        while let Some(&c) = self.children[i]
            .iter()
            .rev()
            .find(|&&c| matches!(self.items[c].kind, Kind::ToolResult { .. }))
        {
            i = c;
        }
        i
    }
}

/// The attachments that hold no conversation, by their type: what Claude Code tells the model of
/// its settings, tools and surroundings, of files the user named and files that changed, and what
/// hooks printed.
const SILENT_ATTACHMENTS: &[&str] = &[
    "agent_listing_delta",
    "auto_mode",
    "auto_mode_exit",
    "batching_reminder_sent",
    "command_permissions",
    "credential_org",
    "critical_system_reminder",
    "date",
    "date_change",
    "deferred_tools_delta",
    "deferred_tools_record",
    "edited_text_file",
    "environment",
    "file",
    "hook_additional_context",
    "hook_blocking_error",
    "hook_cancelled",
    "hook_non_blocking_error",
    "hook_success",
    "hook_system_message",
    "instructions",
    "invoked_skills",
    "mcp_instructions_delta",
    "model",
    "nested_memory",
    "output_style",
    "output_style_instructions",
    "peer_mention",
    "plan_mode",
    "plan_mode_exit",
    "plan_mode_reentry",
    "plugin_note",
    "prompt_snapshot",
    "read_truncation_notice",
    "remote_session_change",
    "session_context",
    "session_cron_carry",
    "silent_turn_reminder",
    "skill_listing",
    "skill_mention",
    "task_reminder",
    "task_status",
    "thinking_drop",
    "total_tokens_reminder",
    "unknown_command_fallback",
    "workflow_size_guideline_change",
];

/// The `system` entries that hold no conversation, by their `subtype`.
const SILENT_SYSTEM: &[&str] = &[
    "agents_killed",
    "away_summary",
    "bridge_status",
    // What Claude Code shows the user.
    "informational",
    "local_command",
    "stop_hook_summary",
    "turn_duration",
];

/// How the user entries marked `isMeta` begin that name no origin and hold no conversation.
const SILENT_META: &[&str] = &[
    "<system-reminder>",
    "Base directory for this skill:",
    "<local-command-caveat>",
    // ai's own requests.
    "Salam. The user ran /",
    "Salam. The user has been away",
    "## Context Usage",
    "[Image: ",
    "[handback-send-enforce] ",
    "Your response above was ",
    "Continue from where you left off.",
    "Stop hook feedback:",
    "[Cross-session idle notice] ",
    "The previous response failed to produce a valid tool call.",
    "The user declined to install the Claude in Chrome extension",
];

/// How the other user entries begin that name no origin and hold no conversation.
const SILENT_USER: &[&str] = &[
    "<command-name>",
    "<local-command-stdout>",
    "<local-command-stderr>",
    "<bash-stdout>",
    "<bash-stderr>",
    // ai's own view, before Claude Code marked what a plugin added.
    "# Memory\n",
    "# Thread `",
    "You've inherited the conversation context above from a parent agent working in ",
];

/// The lines without an id that hold no conversation, by their type. Some repeat what an entry
/// says, as it was queued, shown in a list or sent to the model.
const SILENT_BOOKS: &[&str] = &[
    "agent-name",
    "agent-setting",
    "ai-title",
    "api-request",
    "api-request-blob",
    "api-request-route",
    "api-request-shape",
    "atis-latch",
    "bridge-session",
    "call-started",
    "continued-in",
    "cost-state",
    "custom-title",
    "data-flow-incomplete",
    "data-flow-records",
    "derived-from",
    "file-history-delta",
    "file-history-snapshot",
    "fork-context-ref",
    "last-prompt",
    "mode",
    "permission-mode",
    "pr-link",
    // A message put in the queue or taken out. One the assistant got is an entry of its own.
    "queue-operation",
    "session-owner",
    "tools-used",
];

/// What the line `v`, which has no id, says: nothing of it is ever read.
fn book(v: &Value, notes: &mut Notes) -> Says {
    match v["type"].as_str() {
        Some(kind) if SILENT_BOOKS.contains(&kind) => Says::Nothing,
        Some(kind) => unknown(notes, format!("unknown line type '{kind}'")),
        None => unknown(notes, "a line of no type"),
    }
}

/// An entry that is unknown as a whole, for `what`.
fn unknown(notes: &mut Notes, what: impl Into<String>) -> Says {
    notes.note(what);
    Says::Unknown
}

/// The tag `v` as a note names it.
fn named(v: &Value) -> String {
    match v.as_str() {
        Some(tag) => format!("'{tag}'"),
        None => "none".into(),
    }
}

/// What the entry of the line `v` says.
fn says(v: &Value, notes: &mut Notes) -> Says {
    match v["type"].as_str() {
        Some("assistant") => reply(v, notes),
        Some("user") => user(v, notes),
        Some("attachment") => attachment(v, notes),
        Some("system") => match v["subtype"].as_str() {
            Some("compact_boundary") => Says::one(Kind::Marker(Marker::Compaction)),
            Some(kind) if SILENT_SYSTEM.contains(&kind) => Says::Nothing,
            _ => unknown(
                notes,
                format!("unknown system subtype {}", named(&v["subtype"])),
            ),
        },
        _ => unknown(notes, format!("unknown entry type {}", named(&v["type"]))),
    }
}

/// The part made of the block `block` at `place` of its entry's, which this reader cannot tell.
fn unknown_part(place: usize, block: &Value, notes: &mut Notes) -> EntryPart {
    let tag = &block["type"];
    notes.note(match tag.as_str() {
        Some("text" | "tool_use" | "tool_result") => {
            format!("a {} block that cannot be read", named(tag))
        }
        _ => format!("unknown block type {}", named(tag)),
    });
    EntryPart::unknown(place)
}

/// Whether a block is the model's thinking, which is never a part.
fn is_thinking(block: &Value) -> bool {
    matches!(
        block["type"].as_str(),
        Some("thinking" | "redacted_thinking")
    )
}

/// What a reply says, in the order of its blocks. A blank text is never a part, and neither is a
/// text of Claude Code's own, whose model is `<synthetic>`. The error of a failed run is one, and marks
/// where the run failed.
fn reply(v: &Value, notes: &mut Notes) -> Says {
    let content = &v["message"]["content"];
    if is_failed_run(v) {
        let failed = Marker::Failed(text(content));
        return message(Kind::Marker(failed), content, notes);
    }
    let is_synthetic = v["message"]["model"] == "<synthetic>";
    let Some(blocks) = content.as_array() else {
        return unknown(notes, "a reply whose content is no list");
    };
    let is_never = |b: &Value| {
        let is_blank = || b["text"].as_str().is_some_and(|t| t.trim().is_empty());
        is_thinking(b) || b["type"] == "text" && (is_synthetic || is_blank())
    };
    let (mut parts, mut n) = (Vec::new(), 0);
    for (place, block) in blocks.iter().enumerate().filter(|(_, b)| !is_never(b)) {
        match assistant(block) {
            // A call Claude Code made in the model's place, which ai doesn't read yet.
            Some(_) if is_synthetic => {
                notes.note("a tool call Claude Code made itself");
                parts.push(EntryPart::unknown(place));
            }
            Some(kind) => {
                parts.push(EntryPart::read(n, kind));
                n += 1;
            }
            None => parts.push(unknown_part(place, block, notes)),
        }
    }
    if v["message"]["stop_reason"] == "end_turn" {
        EntryPart::mark_final(&mut parts);
    }
    Says::of(parts)
}

/// What a block of a reply says; `None` for one this reader cannot tell.
fn assistant(block: &Value) -> Option<Kind> {
    match block["type"].as_str()? {
        "text" => Some(Kind::Text(block["text"].as_str()?.into())),
        "tool_use" => Some(Kind::ToolCall {
            id: block["id"].as_str()?.into(),
            name: block["name"].as_str()?.into(),
            input: block["input"].clone(),
        }),
        _ => None,
    }
}

/// What a user entry says: the results of tools, then the words, then the blocks this reader cannot
/// tell. The words come before those, since they open the turn. Silent: context, a command of Claude
/// Code's own such as `/model`, and the output of a command, whether the user ran it with `/` or `!`.
fn user(v: &Value, notes: &mut Notes) -> Says {
    let content = &v["message"]["content"];
    if v["isCompactSummary"] == true {
        return message(Kind::Marker(Marker::Summary), content, notes);
    }
    if let Some(work) = work(&v["origin"], content) {
        return match is_for_the_record(v) {
            true => Says::Nothing,
            false => message(work, content, notes),
        };
    }
    let origin = v["origin"]["kind"].as_str();
    let words = text(content);
    let begins = |known: &[&str]| known.iter().any(|b| words.starts_with(b));
    if v["isMeta"] == true {
        return match origin {
            Some("plugin" | "task-notification" | "auto-continuation") => Says::Nothing,
            None if begins(SILENT_META) || is_empty(content) => Says::Nothing,
            _ => unknown(notes, format!("a meta entry of origin {}", origin_of(v))),
        };
    }
    // As Claude Code writes a command the user ran with `!`. Words that came from somewhere are read
    // by where they came from, also when they hold its tag.
    let is_unsigned = origin.is_none() && v["promptSource"].is_null();
    let blocks = content.as_array().into_iter().flatten();
    let mut kinds: Vec<Kind> = blocks.filter_map(|b| result(b, notes)).collect();
    if !kinds.is_empty() {
        if !words.trim().is_empty() {
            kinds.push(Kind::User(words));
        }
    } else if prompt(v, &words) {
        kinds.push(Kind::User(command(&words).unwrap_or(words)));
    } else if let Some(command) = shell(&words).filter(|_| is_unsigned) {
        kinds.push(Kind::User(command));
    } else if words.starts_with(INTERRUPT) {
        kinds.push(Kind::Marker(Marker::Interrupt));
    } else {
        let is_silent = match origin {
            Some("plugin" | "auto-continuation") => true,
            Some("task-notification") => is_notification(&words),
            // The command `/compact` is also written as the user typed it.
            None => begins(SILENT_USER) || words == "/compact" || is_empty(content),
            _ => false,
        };
        return match is_silent {
            true => Says::Nothing,
            false => unknown(notes, format!("a user entry of origin {}", origin_of(v))),
        };
    }
    let read = kinds.into_iter().enumerate();
    let mut parts: Vec<EntryPart> = read.map(|(n, kind)| EntryPart::read(n, kind)).collect();
    let is_result = |b: &Value| b["type"] == "tool_result" && b["tool_use_id"].is_string();
    parts.extend(others(content, |b| is_word(b) || is_result(b), notes));
    Says::Parts(parts)
}

/// The field of a user entry that asks no reply of the model.
const FOR_THE_RECORD: &str = "queueTranscriptOnly";

/// Whether the user entry `v` is a notice that asks no reply of the model. One of an agent is then
/// Claude Code's own: that the agent failed, or has not reported yet.
fn is_for_the_record(v: &Value) -> bool {
    v[FOR_THE_RECORD] == true && v["origin"]["kind"] == "task-notification"
}

/// The origin of a user entry or a queued command `v`, as a note names it.
fn origin_of(v: &Value) -> String {
    named(&v["origin"]["kind"])
}

/// Whether `content` is a text or a list of blocks that holds no words and nothing else.
fn is_empty(content: &Value) -> bool {
    match content {
        Value::String(s) => s.trim().is_empty(),
        Value::Array(blocks) => {
            text(content).trim().is_empty() && blocks.iter().all(|b| is_word(b) || is_thinking(b))
        }
        _ => false,
    }
}

/// The output of a tool that `block` holds.
fn result(block: &Value, notes: &mut Notes) -> Option<Kind> {
    if block["type"] != "tool_result" {
        return None;
    }
    let id = block["tool_use_id"].as_str()?;
    for inner in block["content"].as_array().into_iter().flatten() {
        // Passed over: a `tool_reference`, a tool that a search for tools found.
        if !is_word(inner) && inner["type"] != "tool_reference" {
            notes.note(format!(
                "unknown block type {} of a tool's output",
                named(&inner["type"])
            ));
        }
    }
    Some(Kind::ToolResult {
        id: id.into(),
        output: text(&block["content"]),
        is_error: block["is_error"] == true,
    })
}

/// An entry that says `kind`, made of the words of `content`, then the blocks of `content` that are
/// none.
fn message(kind: Kind, content: &Value, notes: &mut Notes) -> Says {
    let mut parts = vec![EntryPart::read(0, kind)];
    parts.extend(others(content, is_word, notes));
    Says::Parts(parts)
}

/// Whether [`text`] takes in a block: the words of a message are all of these together.
fn is_word(block: &Value) -> bool {
    match block["type"].as_str() {
        Some("text") => block["text"].is_string(),
        Some("image") => true,
        _ => false,
    }
}

/// A part of its own for each block of `content` that is not among those `known`, and is no
/// thinking.
fn others(content: &Value, known: impl Fn(&Value) -> bool, notes: &mut Notes) -> Vec<EntryPart> {
    let blocks = content.as_array().into_iter().flatten().enumerate();
    blocks
        .filter(|(_, b)| !known(b) && !is_thinking(b))
        .map(|(place, b)| unknown_part(place, b, notes))
        .collect()
}

/// A message from another agent: a peer's report or hand-back (its body, from its name), a
/// fork's report, or the coordinator's message to a subagent. `content` is what the entry
/// says: a user entry's message, or a queued message's prompt.
fn work(origin: &Value, content: &Value) -> Option<Kind> {
    let from = match origin["kind"].as_str()? {
        "peer" => origin["name"].as_str().or(origin["from"].as_str())?,
        "coordinator" => "coordinator",
        "task-notification" => return report(content.as_str()?),
        _ => return None,
    };
    let text = match origin["body"].as_str() {
        Some(body) => body.to_string(),
        None => text(content),
    };
    Some(Kind::Work {
        from: from.into(),
        text,
    })
}

/// A user entry the user typed or sent, or a subagent's task; never injected context.
fn prompt(v: &Value, words: &str) -> bool {
    v["origin"]["kind"] == "human"
        || as_user(&v["origin"])
        || v["promptSource"] == "sdk"
        || words.starts_with("<command-message>")
        || task(v)
}

/// Whether a user entry is the task a subagent was given. Copies of the user's messages can
/// come before it, so Claude Code since 2.1.339 marks it: no other entry has a `brief`. In an
/// older transcript it is the entry that follows none.
fn task(v: &Value) -> bool {
    v["isSidechain"] == true && (v["brief"].is_string() || v["parentUuid"].is_null())
}

/// A plugin's prompt sent as the user's own words (`asUser`), as `/fold` sends its request for
/// a handoff and the user's direction; any other prompt of a plugin is context.
fn as_user(origin: &Value) -> bool {
    origin["kind"] == "plugin" && origin["asUser"] == true
}

/// What the attachment of the line `v` says.
fn attachment(v: &Value, notes: &mut Notes) -> Says {
    let a = &v["attachment"];
    match a["type"].as_str() {
        Some("queued_command") => {}
        Some(kind) if SILENT_ATTACHMENTS.contains(&kind) => return Says::Nothing,
        _ => {
            let what = format!("unknown attachment type {}", named(&a["type"]));
            return unknown(notes, what);
        }
    }
    if let Some(kind) = queued(a) {
        return message(kind, &a["prompt"], notes);
    }
    match a["commandMode"].as_str() {
        // A plugin's prompt that is not the user's own words: context.
        Some("prompt") if a["origin"]["kind"] == "plugin" => Says::Nothing,
        Some("task-notification") if is_notification(&text(&a["prompt"])) => Says::Nothing,
        // What the session was told, such as a message of the user's, forwarded to a subagent as
        // background. It is not addressed to the subagent. Elsewhere it may be the user's words.
        None if is_of_subagent(v) && a["origin"]["kind"] == "unclassified" => Says::Nothing,
        _ => {
            let (mode, origin) = (named(&a["commandMode"]), origin_of(a));
            unknown(
                notes,
                format!("a queued command of mode {mode} and origin {origin}"),
            )
        }
    }
}

/// A message that arrived while the agent ran: one the user sent, another agent's message
/// as it reads when the agent is idle, or a fork's report. The coordinator's message to a
/// subagent has no `commandMode`.
fn queued(a: &Value) -> Option<Kind> {
    let origin = &a["origin"];
    if let Some(work) = work(origin, &a["prompt"]) {
        return Some(work);
    }
    match a["commandMode"].as_str()? {
        "prompt" if matches!(origin["kind"].as_str(), None | Some("human")) || as_user(origin) => {
            Some(Kind::User(text(&a["prompt"])))
        }
        "task-notification" => report(a["prompt"].as_str()?),
        _ => None,
    }
}

/// A fork's report from a task notification, `Agent "<description>" <outcome>`: its result,
/// after the outcome unless it finished. Other tasks' notifications make none, and so does
/// one whose report came as a hand-back.
fn report(s: &str) -> Option<Kind> {
    let summary = unescape(tag(s, "summary")?);
    let rest = summary.strip_prefix("Agent \"")?;
    let end = ["\" finished", "\" failed", "\" was ", "\" is "]
        .iter()
        .filter_map(|m| rest.find(m))
        .min()?;
    let result = tag(s, "result").map(unescape).unwrap_or_default();
    if result.contains("(its SubagentHandback call)") {
        return None;
    }
    let text = match &rest[end + 2..] {
        "finished" => result,
        outcome => format!("{outcome}\n\n{result}").trim_end().to_string(),
    };
    Some(Kind::Work {
        from: rest[..end].into(),
        text,
    })
}

/// Whether `s` is the notice of a task that holds no agent's report ([`report`]). Claude Code writes
/// a notice as a text, and a report in a list of blocks is not read.
fn is_notification(s: &str) -> bool {
    tag(s, "summary").is_some() && report(s).is_none()
}

/// A prompt command as the user typed it: `/name args`.
fn command(s: &str) -> Option<String> {
    if !s.starts_with("<command-message>") {
        return None;
    }
    let name = tag(s, "command-name")?;
    let args = tag(s, "command-args").unwrap_or_default();
    Some(format!("{name} {args}").trim_end().to_string())
}

/// A shell command the user ran with `!`, as Pi's reader gives one: `!command`. Claude Code
/// writes the command as typed, nothing escaped, and its output in the entry after it. `None` unless
/// `s` is one pair of its tags, with no other of them inside.
fn shell(s: &str) -> Option<String> {
    const TAGS: (&str, &str) = ("<bash-input>", "</bash-input>");
    let typed = s.strip_prefix(TAGS.0)?.strip_suffix(TAGS.1)?;
    let is_one = !typed.contains(TAGS.0) && !typed.contains(TAGS.1);
    is_one.then(|| format!("!{}", typed.trim()))
}

/// The text of the first `<t>` element in `s`.
fn tag<'a>(s: &'a str, t: &str) -> Option<&'a str> {
    let open = format!("<{t}>");
    let from = s.find(&open)? + open.len();
    Some(&s[from..from + s[from..].find(&format!("</{t}>"))?])
}

/// Text a task notification escaped.
fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The text of a string or of content blocks; an image is `[image]`.
fn text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter_map(|b| match b["type"].as_str()? {
                "text" => Some(b["text"].as_str()?.to_string()),
                "image" => Some("[image]".into()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use jiff::Timestamp;
    use serde_json::json;

    use super::*;
    use crate::harness::reads_on;
    use crate::thread::{
        model::{Tree, What, turns},
        record::Key,
        rollup,
    };

    const SESSION: &str = "s-1";

    /// The items of the transcript at `path`, as [`super::read`] reads them.
    fn read(path: &Path, session: &str) -> Result<Vec<Item>> {
        Ok(super::read(session, path)?.items)
    }

    /// The subagents of the session whose transcript is at `path`, as [`super::read`] reads
    /// them.
    fn subagents(path: &Path, session: &str) -> Result<Vec<Subagent>> {
        Ok(super::read(session, path)?.agents)
    }

    /// The items of a transcript's text, in file order.
    fn items_in(session: &str, text: &str) -> Vec<Item> {
        parse_bytes(session, text.as_bytes())
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/claude")
            .join(name)
    }

    fn load(name: &str) -> Vec<Item> {
        read(&fixture(name), SESSION).unwrap()
    }

    /// `entry<-parent kind` per item.
    fn shape(items: &[Item]) -> Vec<String> {
        items
            .iter()
            .map(|i| {
                let kind = match &i.kind {
                    Kind::User(_) => "user".to_string(),
                    Kind::Work { .. } => "work".into(),
                    Kind::Text(_) => "text".into(),
                    Kind::ToolCall { .. } => "call".into(),
                    Kind::ToolResult { .. } => "result".into(),
                    Kind::Marker(m) => format!("{m:?}").to_lowercase(),
                };
                let parent = i.parent.as_ref().map_or("", |p| p.entry.as_str());
                format!("{}<-{parent} {kind}", i.id.entry)
            })
            .collect()
    }

    /// Per turn on the newest branch: its first item, then the entries of each step.
    fn steps(items: Vec<Item>) -> Vec<Vec<Vec<String>>> {
        let tree = Tree::new(items);
        let path = tree.path(*tree.tips().last().unwrap());
        let entries = |r: std::ops::Range<usize>| -> Vec<String> {
            path[r].iter().map(|i| i.id.entry.clone()).collect()
        };
        turns(&path)
            .iter()
            .map(|x| {
                let first = x.span.start..x.span.start + 1;
                [entries(first)]
                    .into_iter()
                    .chain(x.steps.iter().map(|s| entries(s.clone())))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_plain_turn_keeps_only_words() {
        let items = load("plain.jsonl");
        assert_eq!(
            shape(&items),
            ["u1<- user", "a2<-u1 text", "u2<-a2 user", "a3<-u2 text"]
        );
        assert_eq!(items[2].kind, Kind::User("/deslop README.md".into()));
        let first = &items[0];
        assert_eq!(
            first.id,
            SourceId {
                harness: "claude".into(),
                session: SESSION.into(),
                entry: "u1".into()
            }
        );
        assert_eq!(
            first.ts,
            "2026-10-14T10:00:00Z".parse::<Timestamp>().unwrap()
        );
    }

    #[test]
    fn a_shell_command_the_user_ran_is_their_message_and_its_output_is_passed_over() {
        let text = fs::read_to_string(fixture("shell.jsonl")).unwrap();
        let entries = found(&text);
        let ids = |is: fn(&Entry) -> bool| -> Vec<&str> {
            let entries = entries.iter().filter(|e| is(e));
            entries.filter_map(|e| e.id.as_deref()).collect()
        };
        assert_eq!(
            ids(Entry::opens),
            ["u1", "b1", "b2", "u2"],
            "each begins a turn"
        );
        let silent = ids(|e| e.says == Says::Nothing);
        assert_eq!(
            silent,
            ["d1", "o1", "m1", "c1", "c2", "o2"],
            "/model and every output"
        );
        let said: Vec<&Kind> = entries
            .iter()
            .filter(|e| e.opens())
            .flat_map(|e| e.read().map(|(_, kind, _)| kind))
            .collect();
        let user = |words: &str| Kind::User(words.into());
        assert_eq!(
            said,
            [
                &user("Add a changelog entry."),
                &user("!git status --short"),
                &user("!make 2>&1 && echo \"<ok>\""),
                &user("What does <bash-input> mean in a transcript?"),
            ]
        );
        assert!(entries.iter().all(|e| e.unknown.is_empty()));

        let thread = [
            "u1<- user",
            "a1<-u1 text",
            "a2<-a1 text",
            "u2<-a2 user",
            "a3<-u2 call",
            "r1<-a3 result",
            "a4<-r1 text",
        ];
        assert_eq!(
            shape(&items_in(SESSION, &text)),
            thread,
            "a thread leaves the commands out"
        );
    }

    #[test]
    fn words_that_name_an_origin_are_no_shell_command() {
        const TAGGED: &str = "<bash-input>ls</bash-input>";
        let says = |key: &str, value: Value, words: &str| {
            let mut v = user_of(words.into());
            v[key] = value;
            super::says(&v, &mut Notes::default())
        };
        let user = |words: &str| Says::one(Kind::User(words.into()));
        let of = |kind: &str| says("origin", json!({"kind": kind}), TAGGED);
        assert_eq!(of("plugin"), Says::Nothing);
        assert_eq!(of("brand-new"), Says::Unknown);
        assert_eq!(of("human"), user(TAGGED), "typed");
        assert_eq!(says("promptSource", "sdk".into(), TAGGED), user(TAGGED));
        assert_eq!(
            says("isSidechain", true.into(), TAGGED),
            user(TAGGED),
            "a subagent's task"
        );
        assert_eq!(says("origin", Value::Null, TAGGED), user("!ls"));
        for more in [
            "<bash-input>a</bash-input> b</bash-input>",
            "<bash-input>a<bash-input></bash-input>",
        ] {
            assert_eq!(says("origin", Value::Null, more), Says::Unknown, "{more}");
        }
    }

    #[test]
    fn a_tool_run_is_cut_into_steps_at_each_text() {
        let items = load("tools.jsonl");
        assert_eq!(
            items[3].kind,
            Kind::ToolResult {
                id: "toolu_01read".into(),
                output: "1\tpub const PORT: u16 = 8000;".into(),
                is_error: false
            }
        );
        assert!(matches!(
            &items[10].kind,
            Kind::ToolResult { is_error: true, .. }
        ));
        assert_eq!(
            steps(items),
            [[
                vec!["u1"],
                vec!["a2", "a3", "r1", "a4", "r2"],
                vec!["a5", "a6", "r3", "a7", "r4", "a8", "r5"],
                vec!["a9"]
            ]]
        );
    }

    #[test]
    fn parallel_results_follow_their_calls_in_one_chain() {
        let want = [
            "u1<- user",
            "a1<-u1 text",
            "a2<-a1 call",
            "a3<-a2 call",
            "a4<-a3 call",
            "r1<-a4 result",
            "r2<-r1 result",
            "r3<-r2 result",
            "a5<-r3 text",
        ];
        assert_eq!(shape(&load("parallel.jsonl")), want);
        let text = fs::read_to_string(fixture("parallel.jsonl")).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        lines.swap(5, 6);
        let items = items_in(SESSION, &(lines.join("\n") + "\n"));
        assert_eq!(Tree::new(items.clone()).tips(), [8], "results out of order");
        assert_eq!(
            shape(&items)[5..8],
            ["r2<-a4 result", "r1<-r2 result", "r3<-r1 result"]
        );
    }

    #[test]
    fn a_rewind_branches_and_keeps_the_old_branch() {
        let items = load("rewind.jsonl");
        assert_eq!(shape(&items)[6], "u3<-a1 user");
        let tree = Tree::new(items);
        let entry = |i: &Item| i.id.entry.clone();
        let ends: Vec<_> = tree
            .tips()
            .iter()
            .map(|&t| entry(&tree.items()[t]))
            .collect();
        assert_eq!(ends, ["a3", "a5"]);
        let path: Vec<_> = tree.path(9).into_iter().map(entry).collect();
        assert_eq!(path, ["u1", "a1", "u3", "a4", "r2", "a5"]);
    }

    #[test]
    fn compaction_is_a_marker_and_the_chain_goes_on() {
        let items = load("compact.jsonl");
        assert_eq!(
            shape(&items),
            [
                "u1<- user",
                "a1<-u1 text",
                "b1<-a1 compaction",
                "s1<-b1 summary",
                "u2<-s1 user",
                "a2<-u2 text"
            ]
        );
        assert_eq!(
            steps(items),
            [
                vec![vec!["u1"], vec!["a1", "b1", "s1"]],
                vec![vec!["u2"], vec!["a2"]]
            ]
        );
    }

    #[test]
    fn a_turn_ends_where_claude_ends_it_and_keeps_its_line_through_a_compaction() {
        let items = load("compact.jsonl");
        let ends: Vec<&str> = items
            .iter()
            .filter(|i| i.ends_turn)
            .map(|i| i.id.entry.as_str())
            .collect();
        assert_eq!(ends, ["a1", "a2"]);
        let lines = |n: usize| {
            let tree = Tree::new(items[..n].to_vec());
            let tip = *tree.tips().last().unwrap();
            rollup::branch(&tree, tip).lines()
        };
        let key = |last| Key { level: 1, last };
        assert_eq!(lines(1), [], "the turn is open");
        assert_eq!(lines(2), [key(1)], "the reply ends it");
        assert_eq!(lines(4), [key(1)], "the compaction after it moves no key");
        assert_eq!(lines(6), [key(1), key(5)]);
    }

    #[test]
    fn a_mid_run_message_opens_a_turn() {
        let items = load("interject.jsonl");
        assert_eq!(
            shape(&items),
            [
                "u1<- user",
                "a1<-u1 text",
                "a2<-a1 call",
                "r1<-a2 result",
                "q1<-r1 user",
                "a3<-q1 text",
                "a4<-a3 call",
                "r2<-a4 result",
                "a5<-r2 call",
                "r3<-a5 result",
                "i1<-r3 interrupt",
                "u2<-i1 user",
                "a6<-u2 call",
                "r4<-a6 result",
                "u3<-r4 user",
                "a7<-u3 text",
            ]
        );
        assert_eq!(items[4].kind, Kind::User("Skip the network tests.".into()));
        assert_eq!(
            steps(items),
            [
                vec![vec!["u1"], vec!["a1", "a2", "r1"]],
                vec![vec!["q1"], vec!["a3", "a4", "r2", "a5", "r3", "i1"]],
                vec![vec!["u2"], vec!["a6", "r4"]],
                vec![vec!["u3"], vec!["a7"]],
            ]
        );
        let items = load("interject-inline.jsonl");
        assert_eq!(
            shape(&items),
            [
                "u1<- user",
                "a1<-u1 call",
                "r1<-a1 result",
                "r1.1<-r1 user",
                "a2<-r1.1 text"
            ]
        );
        assert_eq!(
            items[3].kind,
            Kind::User("The licence is CC0-1.0, not MIT.".into())
        );
        let roll = rollup::Rollup::new(&Tree::new(items));
        let key = |level, last| Key { level, last };
        assert_eq!(
            roll.source(key(0, 2)),
            Some(&rollup::Source::Chunk {
                message: Some(0),
                items: vec![1, 2],
                whole: true,
            }),
            "the run the message cut short is work, with no final reply"
        );
        assert_eq!(
            roll.source(key(1, 4)),
            Some(&rollup::Source::Turn {
                message: Some(3),
                work: vec![],
                reply: Some(4),
            })
        );
        for name in ["interject.jsonl", "interject-inline.jsonl"] {
            let items = load(name);
            let roll = rollup::Rollup::new(&Tree::new(items.clone()));
            let opens = |seq: &u64| items[*seq as usize].kind.opens();
            for s in roll.lines().values() {
                match s {
                    rollup::Source::Chunk { items: work, .. } => {
                        assert!(!work.iter().any(opens), "{name}: no message is work")
                    }
                    rollup::Source::Turn { message, .. } => {
                        assert!(message.as_ref().is_some_and(opens), "{name}")
                    }
                    rollup::Source::Node(_) => {}
                }
            }
        }
    }

    #[test]
    fn a_mid_run_message_from_another_agent_opens_a_turn() {
        let items = load("interject-peer.jsonl");
        assert_eq!(
            shape(&items),
            [
                "u1<- user",
                "a1<-u1 call",
                "r1<-a1 result",
                "q1<-r1 work",
                "a2<-q1 text"
            ],
            "a peer's message queued mid-run is placed as a user's would be"
        );
        assert_eq!(
            items[3].kind,
            Kind::Work {
                from: "project.review".into(),
                text: "Also sort the entries by date.".into()
            }
        );
        assert_eq!(
            steps(items),
            [
                vec![vec!["u1"], vec!["a1", "r1"]],
                vec![vec!["q1"], vec!["a2"]]
            ]
        );

        // The coordinator's message queued for a subagent: no commandMode.
        let at = r#""isSidechain":true,"timestamp":"2026-12-01T10:00:00.000Z","sessionId":"s-1""#;
        let text = [
            format!(
                r#"{{"parentUuid":null,"uuid":"s1",{at},"type":"user","message":{{"role":"user","content":"Survey the logs."}}}}"#
            ),
            format!(
                r#"{{"parentUuid":"s1","uuid":"sa1",{at},"type":"assistant","message":{{"role":"assistant","model":"m","content":[{{"type":"text","text":"Reading."}}]}}}}"#
            ),
            format!(
                r#"{{"parentUuid":"sa1","uuid":"c1",{at},"type":"attachment","attachment":{{"type":"queued_command","prompt":"Only the last week.","source_uuid":"q-src-2","origin":{{"kind":"coordinator"}},"isMeta":true,"reminderId":"rm-2"}}}}"#
            ),
        ]
        .map(|l| l + "\n")
        .concat();
        let items = items_in(SESSION, &text);
        assert_eq!(shape(&items), ["s1<- user", "sa1<-s1 text", "c1<-sa1 work"]);
        assert_eq!(
            items[2].kind,
            Kind::Work {
                from: "coordinator".into(),
                text: "Only the last week.".into()
            }
        );
    }

    #[test]
    fn a_growing_file_only_adds_items() {
        for name in [
            "plain.jsonl",
            "shell.jsonl",
            "tools.jsonl",
            "parallel.jsonl",
            "rewind.jsonl",
            "compact.jsonl",
            "interject.jsonl",
            "interject-inline.jsonl",
            "interject-peer.jsonl",
            "subagent.jsonl",
            "subagent-task.jsonl",
            "report.jsonl",
        ] {
            let text = fs::read_to_string(fixture(name)).unwrap();
            let all = items_in(SESSION, &text);
            let mut at = 0;
            for line in text.split_inclusive('\n') {
                let before = items_in(SESSION, &text[..at]);
                let part = items_in(SESSION, &text[..at + line.len() / 2]);
                assert_eq!(part, before, "{name}: a partial line");
                at += line.len();
                let whole = items_in(SESSION, &text[..at]);
                assert_eq!(all[..whole.len()], whole[..], "{name}");
            }
        }
    }

    #[test]
    fn subagents_link_to_their_agent_call() {
        let path = fixture("subagent.jsonl");
        let items = read(&path, SESSION).unwrap();
        assert!(
            matches!(&items[1].kind, Kind::ToolCall { id, name, .. } if id == "toolu_50" && name == "Agent")
        );
        assert_eq!(
            shape(&items)[3..],
            ["a2<-r1 text", "w1<-a2 work", "a3<-w1 text"],
            "a hand-back opens a turn; its notification is dropped"
        );
        assert_eq!(
            items[4].kind,
            Kind::Work {
                from: "researcher".into(),
                text: "Three of four tools keep one JSONL file per session; one uses SQLite."
                    .into()
            }
        );
        assert_eq!(
            steps(items),
            [
                vec![vec!["u1"], vec!["a1", "r1"], vec!["a2"]],
                vec![vec!["w1"], vec!["a3"]]
            ]
        );
        let subs = subagents(&path, SESSION).unwrap();
        assert_eq!(subs.len(), 1);
        let s = &subs[0];
        assert_eq!(
            (
                &*s.agent,
                &*s.agent_type,
                &*s.description,
                s.call.as_deref()
            ),
            (
                "a1b2c3d4e5f6a7b8c",
                "general-purpose",
                "Survey thread storage",
                Some("toolu_50")
            )
        );
        assert_eq!(
            shape(&s.items),
            [
                "s1<- user",
                "sa1<-s1 call",
                "sr1<-sa1 result",
                "sa2<-sr1 text",
                "c1<-sa2 work",
                "sa3<-c1 text"
            ]
        );
        assert_eq!(s.items[0].id.session, SESSION);
        assert_eq!(
            s.items[4].kind,
            Kind::Work {
                from: "coordinator".into(),
                text: "Also check how pi stores sessions.".into()
            }
        );
        assert!(
            subagents(&fixture("plain.jsonl"), SESSION)
                .unwrap()
                .is_empty()
        );
    }

    /// `subagent-task.jsonl` is a subagent's transcript as Claude Code 2.1.357 writes it: copies
    /// of the user's messages come before the task and after it.
    #[test]
    fn a_subagents_task_is_read_when_messages_come_before_it() {
        let items = load("subagent-task.jsonl");
        assert_eq!(
            shape(&items),
            [
                "s1<- user",
                "sa1<-s1 call",
                "sr1<-sa1 result",
                "sa2<-sr1 text"
            ],
            "the task alone is a message, and the first item"
        );
        assert_eq!(
            items[0].kind,
            Kind::User("Find every caller of load_config.".into())
        );
    }

    /// A project folder whose sessions each hold the given lines of the subagent fixture's
    /// transcript, as a `/clear` leaves a subagent that ran on through it.
    fn split(parts: &[(&str, std::ops::Range<usize>)]) -> tempfile::TempDir {
        const AGENT: &str = "agent-a1b2c3d4e5f6a7b8c";
        let dir = tempfile::TempDir::new().unwrap();
        let from = fixture("subagent/subagents");
        let text = fs::read_to_string(from.join(format!("{AGENT}.jsonl"))).unwrap();
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        for (session, range) in parts {
            let agents = dir.path().join(session).join("subagents");
            fs::create_dir_all(&agents).unwrap();
            let part = lines[range.clone()].concat();
            fs::write(agents.join(format!("{AGENT}.jsonl")), part).unwrap();
            let meta = format!("{AGENT}.meta.json");
            fs::copy(from.join(&meta), agents.join(&meta)).unwrap();
            fs::write(dir.path().join(format!("{session}.jsonl")), "").unwrap();
        }
        dir
    }

    #[test]
    fn a_subagent_that_ran_on_through_a_clear_reads_as_one() {
        let whole = subagents(&fixture("subagent.jsonl"), SESSION).unwrap();
        let sessions = |s: &Subagent| -> Vec<String> {
            s.items.iter().map(|i| i.id.session.clone()).collect()
        };

        let dir = split(&[("old", 0..4), ("new", 4..7)]);
        let subs = subagents(&dir.path().join("new.jsonl"), "new").unwrap();
        assert_eq!(subs.len(), 1);
        assert_eq!(shape(&subs[0].items), shape(&whole[0].items));
        assert_eq!(subs[0].call.as_deref(), Some("toolu_50"));
        assert_eq!(
            sessions(&subs[0]),
            ["old", "old", "old", "new", "new", "new"]
        );
        let before = subagents(&dir.path().join("old.jsonl"), "old").unwrap();
        assert_eq!(
            before[0].items,
            subs[0].items[..3],
            "the session before reads its own part, the same items"
        );

        let dir = split(&[("a", 0..2), ("b", 2..4), ("c", 4..7)]);
        let subs = subagents(&dir.path().join("c.jsonl"), "c").unwrap();
        assert_eq!(shape(&subs[0].items), shape(&whole[0].items), "through two");
        assert_eq!(sessions(&subs[0]), ["a", "b", "b", "c", "c", "c"]);

        let dir = split(&[("new", 4..7)]);
        let subs = subagents(&dir.path().join("new.jsonl"), "new").unwrap();
        assert_eq!(
            shape(&subs[0].items),
            ["sa2<- text", "c1<-sa2 work", "sa3<-c1 text"],
            "without the part before, what is left starts the agent"
        );
    }

    #[test]
    fn a_row_a_plugin_appended_is_context_not_a_message() {
        let view =
            r#""message":{"role":"user","content":[{"type":"text","text":"You are awake."}]}"#;
        let at = r#""timestamp":"2026-11-11T08:00:00.000Z","sessionId":"s-1""#;
        let plugin = r#""type":"user","origin":{"kind":"plugin","name":"ai"}"#;
        let text = [
            format!(r#"{{"parentUuid":null,"uuid":"v1",{at},{plugin},"isMeta":true,{view}}}"#),
            format!(r#"{{"parentUuid":"v1","uuid":"v2",{at},{plugin},{view}}}"#),
            format!(
                r#"{{"parentUuid":"v2","uuid":"u1",{at},"type":"user","origin":{{"kind":"human"}},"message":{{"role":"user","content":"Go on."}}}}"#
            ),
        ]
        .map(|l| l + "\n")
        .concat();
        assert_eq!(shape(&items_in(SESSION, &text)), ["u1<- user"]);
    }

    #[test]
    fn a_prompt_a_plugin_sent_as_the_users_words_is_their_message() {
        let at = r#""timestamp":"2026-11-17T08:00:00.000Z","sessionId":"s-1""#;
        let user = |uuid: &str, parent: &str, origin: &str, said: &str| {
            format!(
                r#"{{"parentUuid":{parent},"uuid":"{uuid}",{at},"type":"user","origin":{origin},"promptSource":"system","message":{{"role":"user","content":"{said}"}}}}"#
            )
        };
        let answer = |uuid: &str, parent: &str| {
            format!(
                r#"{{"parentUuid":"{parent}","uuid":"{uuid}",{at},"type":"assistant","message":{{"role":"assistant","model":"m","content":[{{"type":"text","text":"Done."}}]}}}}"#
            )
        };
        let queued = r#"{"parentUuid":"a2","uuid":"q1","timestamp":"2026-11-17T08:00:00.000Z","sessionId":"s-1","type":"attachment","attachment":{"type":"queued_command","commandMode":"prompt","prompt":"Queued.","origin":{"kind":"plugin","name":"ai","asUser":true}}}"#;
        let text = [
            user(
                "u1",
                "null",
                r#"{"kind":"plugin","name":"ai","asUser":true}"#,
                "Fold this session.",
            ),
            answer("a1", "u1"),
            user(
                "p1",
                r#""a1""#,
                r#"{"kind":"plugin","name":"ai"}"#,
                "The ai plugin sent a message: hi",
            ),
            answer("a2", "p1"),
            queued.to_string(),
        ]
        .map(|l| l + "\n")
        .concat();
        let items = items_in(SESSION, &text);
        assert_eq!(
            shape(&items),
            ["u1<- user", "a1<-u1 text", "a2<-a1 text", "q1<-a2 user"],
            "a framed plugin prompt is context, so its answer goes on the turn before"
        );
        assert_eq!(items[0].kind, Kind::User("Fold this session.".into()));
        assert_eq!(items[3].kind, Kind::User("Queued.".into()));
    }

    #[test]
    fn a_fork_report_opens_a_turn_from_its_description() {
        let items = load("report.jsonl");
        assert_eq!(
            shape(&items),
            [
                "u1<- user",
                "a1<-u1 call",
                "r1<-a1 result",
                "a2<-r1 text",
                "t1<-a2 work",
                "a3<-t1 text",
                "u2<-a3 user",
                "a4<-u2 call",
                "q1<-a4 work",
                "r2<-q1 result",
                "a5<-r2 text",
            ],
            "a hand-back's notification and other tasks' make no item"
        );
        assert_eq!(
            items[4].kind,
            Kind::Work {
                from: "Fix the parser".into(),
                text: "Fixed `parse(<id>)` & added a test.".into()
            }
        );
        assert_eq!(
            items[8].kind,
            Kind::Work {
                from: "Write the docs".into(),
                text: "failed: Agent terminated early due to an API error: rate limit\n\n\
                       Halfway through README."
                    .into()
            }
        );
        assert_eq!(
            steps(items),
            [
                vec![vec!["u1"], vec!["a1", "r1"], vec!["a2"]],
                vec![vec!["t1"], vec!["a3"]],
                vec![vec!["u2"], vec!["a4"]],
                vec![vec!["q1"], vec!["r2"], vec!["a5"]],
            ]
        );
    }

    /// The text of a transcript of `entries`, each its id, its parent's, empty for none, and the
    /// rest of its line. Each is written a second after the one before.
    fn transcript(entries: &[(&str, &str, Value)]) -> String {
        let line = |(n, (id, parent, v)): (usize, &(&str, &str, Value))| {
            let mut v = v.clone();
            v["uuid"] = (*id).into();
            v["parentUuid"] = Some(*parent).filter(|p| !p.is_empty()).into();
            v["timestamp"] = format!("2026-12-01T10:00:{n:02}Z").into();
            format!("{v}\n")
        };
        entries.iter().enumerate().map(line).collect()
    }

    /// A reply of the blocks `blocks`.
    fn reply_of(blocks: Value) -> Value {
        json!({"type": "assistant", "message": {"model": "m", "content": blocks}})
    }

    /// A user entry of no origin that says `content`.
    fn user_of(content: Value) -> Value {
        json!({"type": "user", "message": {"role": "user", "content": content}})
    }

    fn call(id: &str) -> Value {
        json!({"type": "tool_use", "id": id, "name": "Bash", "input": {}})
    }

    fn output(id: &str) -> Value {
        json!({"type": "tool_result", "tool_use_id": id, "content": "Done."})
    }

    fn words(text: &str) -> Value {
        json!({"type": "text", "text": text})
    }

    /// What the entry `entry` says: `silent`, `unknown`, or its parts, each `read` or `unknown` after
    /// its mark, with a `!` where it ends the
    /// model's last reply, or that the turn is over.
    fn told(entry: &Entry) -> String {
        let part = |p: &EntryPart| {
            let what = match p.what {
                What::Read { is_final, .. } => ["read", "read!"][usize::from(is_final)],
                What::Unknown => "unknown",
            };
            let mark = p.mark.as_ref().map(|m| format!("{m} "));
            format!("{}{what}", mark.unwrap_or_default())
        };
        match &entry.says {
            Says::Nothing => "silent".into(),
            Says::Unknown => "unknown".into(),
            Says::Parts(parts) => parts.iter().map(part).collect::<Vec<_>>().join(", "),
        }
    }

    /// The entries of the transcript `text`.
    fn found(text: &str) -> Vec<Entry> {
        super::parse(b"", text.as_bytes(), 0)
    }

    /// What the line `v` says, as [`told`] writes it. What is unknown is named, and nothing else is.
    fn is(v: Value) -> String {
        let entry = entry(0, v.to_string().as_bytes());
        let told = told(&entry);
        assert_eq!(told.contains("unknown"), !entry.unknown.is_empty(), "{v}");
        told
    }

    #[test]
    fn a_part_is_named_by_its_line_alone() {
        let text = transcript(&[
            (
                "a1",
                "",
                reply_of(json!([
                    {"type": "brand_new"},
                    {"type": "redacted_thinking", "data": "x"},
                    words("First."),
                    words(" \n"),
                    {"type": "brand_new"},
                    call("1"),
                    {"type": "tool_use", "id": "2"},
                    words("Second."),
                ])),
            ),
            (
                "u1",
                "a1",
                user_of(json!([words("And the tests."), {"type": "document"}, output("1")])),
            ),
            (
                "u2",
                "u1",
                user_of(json!([{"type": "tool_result"}, output("2")])),
            ),
            (
                "a2",
                "u2",
                reply_of(json!([{"type": "thinking", "thinking": "Hm."}])),
            ),
            ("a3", "a2", reply_of(json!("Done."))),
            ("p1", "a3", {
                let mut v = user_of(json!([{"type": "document"}, words("Done.")]));
                v["origin"] = json!({"kind": "peer", "name": "project.review"});
                v
            }),
            (
                "q1",
                "p1",
                json!({"type": "attachment", "attachment": {"type": "queued_command",
                    "commandMode": "prompt", "prompt": [words("Go."), {"type": "document"}]}}),
            ),
            ("s1", "q1", {
                let mut v = user_of(json!([words("So far."), {"type": "document"}]));
                v["isCompactSummary"] = true.into();
                v
            }),
        ]);
        assert_eq!(
            found(&text).iter().map(told).collect::<Vec<_>>(),
            [
                "b0 unknown, read, b4 unknown, 1 read, b6 unknown, 2 read",
                "read, 1 read, b1 unknown",
                "read, b0 unknown",
                "silent",
                "unknown",
                "read, b0 unknown",
                "read, b1 unknown",
                "read, b1 unknown",
            ],
            "of a user's entry the output, the words, then what is unknown"
        );
        assert_eq!(
            shape(&items_in(SESSION, &text)),
            [
                "a1<- text",
                "a1.1<-a1 call",
                "a1.2<-a1.1 text",
                "u1<-a1.2 result",
                "u1.1<-u1 user",
                "u2<-u1.1 result",
                "p1<-u2 work",
                "q1<-p1 user",
                "s1<-q1 summary",
            ],
            "a thread holds what is read"
        );
    }

    #[test]
    fn the_last_part_that_is_read_ends_the_models_last_reply() {
        let reply = |blocks: Value| {
            let mut v = reply_of(blocks);
            v["message"]["stop_reason"] = "end_turn".into();
            v
        };
        let text = transcript(&[
            (
                "a1",
                "",
                reply(json!([words("One."), words("Two."), {"type": "brand_new"}])),
            ),
            ("a2", "a1", reply(json!([{"type": "brand_new"}]))),
        ]);
        let entries = found(&text);
        assert_eq!(told(&entries[0]), "read, 1 read!, b2 unknown");
        assert_eq!(told(&entries[1]), "b0 unknown");
        assert!(entries[0].is_final_reply() && !entries[1].is_final_reply());
    }

    #[test]
    fn an_entry_without_a_time_is_handed_over_and_makes_no_item() {
        let text = transcript(&[
            ("u1", "", user_of(json!([output("1")]))),
            ("a1", "u1", reply_of(json!([words("Done.")]))),
            ("a2", "a1", reply_of(json!([words("And checked.")]))),
        ]);
        let text = text.replace("2026-12-01T10:00:01Z", "soon");
        let entries = found(&text);
        assert_eq!((told(&entries[1]).as_str(), entries[1].ts), ("read", None));
        assert_eq!(entries[1].unknown, ["an entry of no time that can be read"]);
        assert_eq!(
            shape(&items_in(SESSION, &text)),
            ["u1<- result", "a2<-u1 text"]
        );
    }

    /// The attachments that are unknown on purpose, by their type: what the user pointed at.
    const UNKNOWN_ATTACHMENTS: &[&str] = &[
        "already_read_file",
        "at_mention_reference",
        "compact_file_reference",
        "directory",
        "opened_file_in_ide",
        "selected_lines_in_ide",
    ];

    /// The `system` entries that are unknown on purpose, by their `subtype`.
    const UNKNOWN_SYSTEM: &[&str] = &["permission_retry"];

    /// Which entries are read, silent and unknown, each kind by its name.
    #[test]
    fn what_holds_no_conversation_is_told_from_what_is_unknown() {
        let is = |mut v: Value| {
            v["uuid"] = "e1".into();
            v["timestamp"] = "2026-12-01T10:00:00Z".into();
            super::tests::is(v)
        };
        let queued = |mode: Value, origin: Value, prompt: &str| {
            is(
                json!({"type": "attachment", "attachment": {"type": "queued_command",
                "commandMode": mode, "origin": origin, "prompt": prompt}}),
            )
        };
        let plugin = json!({"kind": "plugin", "name": "ai"});
        let as_user = json!({"kind": "plugin", "name": "ai", "asUser": true});
        let done = "<summary>Command \"make\" finished</summary>";
        assert_eq!(queued(json!("prompt"), Value::Null, "Go."), "read");
        assert_eq!(
            queued(json!("prompt"), json!({"kind": "human"}), "Go."),
            "read"
        );
        assert_eq!(queued(json!("prompt"), as_user, "Go."), "read");
        assert_eq!(queued(json!("prompt"), plugin.clone(), "Go."), "silent");
        assert_eq!(
            queued(json!("prompt"), json!({"kind": "new"}), "Go."),
            "unknown"
        );
        assert_eq!(
            queued(json!("task-notification"), Value::Null, done),
            "silent"
        );
        assert_eq!(
            queued(json!("task-notification"), Value::Null, "Go."),
            "unknown"
        );
        assert_eq!(queued(json!("new"), Value::Null, "Go."), "unknown");
        assert_eq!(
            queued(Value::Null, json!({"kind": "unclassified"}), "Go."),
            "unknown",
            "in a session's own file"
        );
        assert_eq!(
            queued(Value::Null, json!({"kind": "human"}), "Go."),
            "unknown"
        );
        assert_eq!(
            queued(json!("prompt"), json!({}), "Go."),
            "read",
            "an origin of no kind counts as none"
        );
        assert_eq!(
            is(
                json!({"type": "attachment", "attachment": {"type": "queued_command",
                "commandMode": "task-notification", "prompt": [words(done)]}})
            ),
            "silent",
            "the prompt a list of blocks"
        );

        let user = |is_meta: bool, origin: Value, words: &str| {
            let mut v = user_of(words.into());
            v["isMeta"] = is_meta.into();
            v["origin"] = origin;
            is(v)
        };
        let task = json!({"kind": "task-notification"});
        assert_eq!(user(false, json!({"kind": "human"}), "Go."), "read");
        assert_eq!(user(false, plugin.clone(), "Go."), "silent");
        assert_eq!(user(false, task.clone(), done), "silent");
        assert_eq!(user(false, task.clone(), "Go."), "unknown");
        assert_eq!(user(false, json!({"kind": "new"}), "Go."), "unknown");
        assert_eq!(
            user(false, Value::Null, "<command-name>/clear</command-name>"),
            "silent"
        );
        assert_eq!(
            user(false, Value::Null, "# Memory\n\nYou are awake."),
            "silent"
        );
        assert_eq!(
            user(false, Value::Null, "# Memory use of the parser"),
            "unknown"
        );
        assert_eq!(user(false, Value::Null, "/compact"), "silent");
        assert_eq!(
            user(false, Value::Null, "/compact Keep the plan."),
            "unknown"
        );
        assert_eq!(
            user(false, Value::Null, "<bash-input>ls</bash-input>"),
            "read"
        );
        assert_eq!(user(true, plugin, "Go."), "silent");
        assert_eq!(user(true, task, "Go."), "silent");
        assert_eq!(user(true, json!({"kind": "human"}), "Go."), "unknown");
        assert_eq!(user(true, Value::Null, "<system-reminder>Go."), "silent");
        assert_eq!(user(true, Value::Null, "Go."), "unknown");

        for begins in [
            "<local-command-stdout>",
            "<local-command-stderr>",
            "<bash-stdout>",
            "<bash-stderr>",
            "# Thread `dev`",
            "You've inherited the conversation context above from a parent agent working in ",
        ] {
            assert_eq!(user(false, Value::Null, begins), "silent", "{begins}");
        }
        for begins in [
            "Base directory for this skill:",
            "<local-command-caveat>",
            "Salam. The user ran /",
            "[Image: ",
            "Stop hook feedback:",
        ] {
            assert_eq!(user(true, Value::Null, begins), "silent", "{begins}");
        }
        let fold = crate::harness::claude::hook::INSTRUCTIONS;
        assert_eq!(user(true, Value::Null, fold), "silent", "ai's own request");
        for is_meta in [false, true] {
            let go_on = json!({"kind": "auto-continuation"});
            assert_eq!(user(is_meta, go_on, "Go."), "silent");
            assert_eq!(user(is_meta, Value::Null, " \n"), "silent", "blank");
        }
        assert_eq!(user(false, json!({}), "/compact"), "silent");
        assert_eq!(is(user_of(json!([]))), "silent", "no words");
        assert_eq!(is(user_of(json!([{"type": "document"}]))), "unknown");
        assert_eq!(is(user_of(Value::Null)), "unknown");
        assert_eq!(
            is(user_of(
                json!([words("<bash-stdout>"), {"type": "document"}])
            )),
            "silent",
            "as a whole, with all its blocks"
        );

        let synthetic = |is_error: bool, blocks: Value| {
            let mut v = reply_of(blocks);
            v["message"]["model"] = "<synthetic>".into();
            v["isApiErrorMessage"] = is_error.into();
            is(v)
        };
        assert_eq!(synthetic(false, json!([words("No response.")])), "silent");
        assert_eq!(synthetic(true, json!([words("Overloaded.")])), "read");
        assert_eq!(
            synthetic(false, json!([words("Wait."), call("1"), call("2")])),
            "b1 unknown, b2 unknown"
        );

        let system = |kind: &str| is(json!({"type": "system", "subtype": kind}));
        assert_eq!(system("compact_boundary"), "read");
        for kind in [
            "away_summary",
            "informational",
            "local_command",
            "stop_hook_summary",
        ] {
            assert_eq!(system(kind), "silent", "{kind}");
        }
        for kind in UNKNOWN_SYSTEM.iter().chain(&["brand_new"]) {
            assert_eq!(system(kind), "unknown", "{kind}");
        }
        let attachment =
            |kind: &str| is(json!({"type": "attachment", "attachment": {"type": kind}}));
        for kind in [
            "edited_text_file",
            "file",
            "hook_blocking_error",
            "hook_success",
            "invoked_skills",
            "nested_memory",
            "session_cron_carry",
            "skill_listing",
            "task_status",
        ] {
            assert_eq!(attachment(kind), "silent", "{kind}");
        }
        for kind in UNKNOWN_ATTACHMENTS
            .iter()
            .chain(&["brand_new", "hook_brand_new"])
        {
            assert_eq!(attachment(kind), "unknown", "{kind}");
        }
        assert_eq!(is(json!({"type": "brand_new"})), "unknown");

        // A line without an id.
        let book = |kind: &str| super::tests::is(json!({"type": kind}));
        for kind in [
            "api-request-blob",
            "continued-in",
            "custom-title",
            "queue-operation",
        ] {
            assert_eq!(book(kind), "silent", "{kind}");
        }
        for kind in ["brand-new", "user", "assistant"] {
            assert_eq!(book(kind), "unknown", "{kind}");
        }
        assert_eq!(super::tests::is(json!([1])), "unknown");
    }

    /// Lines without an id, as a main file holds them and, with an `agentId`, a subagent's.
    #[test]
    fn what_claude_code_keeps_for_itself_is_silent_in_every_file() {
        let drawn_on = json!([
            {"response_id": "msg_1", "listed": ["msg_0"]},
            {"tool_use_id": "toolu_1", "tool_name": "Read"},
        ]);
        for line in [
            json!({"type": "atis-latch", "atis": "", "sessionId": SESSION}),
            json!({"type": "atis-latch", "atis": "0123456789abcdef", "sessionId": SESSION}),
            json!({"type": "data-flow-records", "v": 1, "sessionId": SESSION, "records": drawn_on}),
            json!({"type": "data-flow-records", "v": 1, "sessionId": SESSION, "records": [],
                "snapshot": true, "agentId": "a1"}),
            json!({"type": "data-flow-incomplete", "v": 1, "sessionId": SESSION, "codes": [16]}),
            json!({"type": "data-flow-incomplete", "v": 1, "sessionId": SESSION, "codes": [2, 9],
                "agentId": "a1"}),
        ] {
            let entry = entry(0, line.to_string().as_bytes());
            assert_eq!(entry.says, Says::Nothing, "{line}");
            assert!(entry.unknown.is_empty(), "{line}: {:?}", entry.unknown);
        }
    }

    /// Claude Code's own record is the end, whatever the model marked as its last reply.
    #[test]
    fn a_turn_ends_where_claude_code_writes_that_it_is_over() {
        let reply = |text: &str| {
            let mut v = reply_of(json!([words(text)]));
            v["message"]["stop_reason"] = "end_turn".into();
            v
        };
        let text = transcript(&[
            ("a1", "", reply("Done.")),
            (
                "h1",
                "a1",
                json!({"type": "system", "subtype": "stop_hook_summary"}),
            ),
            ("a2", "h1", reply("And now it is.")),
            (
                "d1",
                "a2",
                json!({"type": "system", "subtype": "turn_duration"}),
            ),
        ]);
        let entries = found(&text);
        assert_eq!(
            entries.iter().map(told).collect::<Vec<_>>(),
            ["read!", "silent", "read!", "silent"]
        );
        let ends: Vec<Option<TurnEnd>> = entries.iter().map(|e| e.turn_end).collect();
        assert_eq!(ends, [None, None, None, Some(TurnEnd::Over)]);
        let items = items_in(SESSION, &text);
        let ends: Vec<bool> = items.iter().map(|i| i.ends_turn).collect();
        assert_eq!(ends, [true, true], "a thread goes by the model's mark");
    }

    /// A subagent hands back its report with a tool, whose output is the last entry of its run.
    #[test]
    fn a_turn_ends_at_the_output_of_a_tool_that_ends_it() {
        let output_of = |mark: Value, is_error: bool| {
            let mut v = user_of(json!([output("1")]));
            v["isSidechain"] = true.into();
            v["message"]["content"][0]["is_error"] = is_error.into();
            v["toolEndsTurn"] = mark;
            v
        };
        let text = transcript(&[
            ("a1", "", reply_of(json!([call("1")]))),
            ("r1", "a1", output_of(true.into(), false)),
            ("r2", "r1", output_of(true.into(), true)),
            ("r3", "r2", output_of(false.into(), false)),
            ("r4", "r3", user_of(json!([output("1")]))),
            ("u1", "r4", {
                let mut v = user_of("And the tests.".into());
                v["origin"] = json!({"kind": "human"});
                v["toolEndsTurn"] = true.into();
                v
            }),
        ]);
        let entries = found(&text);
        let ends: Vec<Option<TurnEnd>> = entries.iter().map(|e| e.turn_end).collect();
        assert_eq!(
            ends,
            [None, Some(TurnEnd::Over), None, None, None, None],
            "Claude Code goes on after an error, and a message is no output"
        );
        for e in &entries {
            assert_eq!((told(e).as_str(), &e.unknown[..]), ("read", &[][..]));
        }
        let items = items_in(SESSION, &text);
        assert_eq!(items.len(), 6);
        assert!(
            items.iter().all(|i| !i.ends_turn),
            "a thread goes by the model's mark"
        );
    }

    /// The error `error` of a failed run, which Claude Code gives the stop reason `stop`.
    fn failed(error: &str, stop: &str) -> Value {
        let mut v = reply_of(json!([words(error)]));
        v["message"]["model"] = "<synthetic>".into();
        v["message"]["stop_reason"] = stop.into();
        v["isApiErrorMessage"] = true.into();
        v["error"] = "server_error".into();
        v
    }

    #[test]
    fn a_failed_run_ends_the_turn_and_its_error_is_no_reply() {
        let text = transcript(&[
            ("u1", "", user_of(json!([output("1")]))),
            (
                "e1",
                "u1",
                failed("API Error: Overloaded.", "stop_sequence"),
            ),
            ("a1", "e1", reply_of(json!([words("Once more.")]))),
        ]);
        let entries = found(&text);
        assert_eq!(
            entries[1].says,
            Says::one(Kind::Marker(Marker::Failed(
                "API Error: Overloaded.".into()
            )))
        );
        assert!(entries[1].unknown.is_empty());
        assert!(!entries[1].opens() && !entries[1].is_final_reply());
        let ends: Vec<Option<TurnEnd>> = entries.iter().map(|e| e.turn_end).collect();
        assert_eq!(ends, [None, Some(TurnEnd::Stopped), None]);
        assert_eq!(
            shape(&items_in(SESSION, &text)),
            ["u1<- result", "a1<-u1 text"],
            "a thread leaves the error out, and goes on past it"
        );

        let mut of_a_model = failed("Overloaded.", "stop_sequence");
        of_a_model["message"]["model"] = "m".into();
        let entry = &found(&transcript(&[("a1", "", of_a_model)]))[0];
        assert_eq!(entry.says, Says::one(Kind::Text("Overloaded.".into())));
        assert_eq!(entry.turn_end, None, "the words of a model are a reply");
    }

    /// The stream broke after the model had made a tool call: the tool runs, and the model goes on.
    #[test]
    fn a_turn_goes_on_after_an_error_behind_a_tool_call() {
        let mut typed = user_of("Run the tests.".into());
        typed["origin"] = json!({"kind": "human"});
        let text = transcript(&[
            ("u1", "", typed),
            ("a1", "u1", reply_of(json!([call("1")]))),
            (
                "e1",
                "a1",
                failed("API Error: Connection lost.", "tool_use"),
            ),
            ("r1", "e1", user_of(json!([output("1")]))),
            ("a2", "r1", reply_of(json!([words("They pass.")]))),
            (
                "d1",
                "a2",
                json!({"type": "system", "subtype": "turn_duration"}),
            ),
        ]);
        let entries = found(&text);
        assert!(matches!(
            entries[2].read().next(),
            Some((_, Kind::Marker(Marker::Failed(_)), false))
        ));
        let ends: Vec<Option<TurnEnd>> = entries.iter().map(|e| e.turn_end).collect();
        assert_eq!(ends, [None, None, None, None, None, Some(TurnEnd::Over)]);
        assert_eq!(
            shape(&items_in(SESSION, &text)),
            ["u1<- user", "a1<-u1 call", "r1<-a1 result", "a2<-r1 text"]
        );
    }

    /// The same notice is read where it asks for a reply, and so is what an agent says itself.
    #[test]
    fn an_agents_notice_that_asks_no_reply_is_silent() {
        let notice = |outcome: &str, result: &str| {
            let mut v = user_of(
                format!(
                    "<summary>Agent \"Fix the parser\" {outcome}</summary><result>{result}</result>"
                )
                .into(),
            );
            v["origin"] = json!({"kind": "task-notification"});
            v
        };
        let kept = |mut v: Value| {
            v["queueTranscriptOnly"] = true.into();
            v
        };
        const WAITS: &str = "It has not reported yet.";
        let mut typed = kept(user_of("Go on.".into()));
        typed["origin"] = json!({"kind": "human"});
        let mut sent = kept(user_of("Use the other parser.".into()));
        sent["origin"] = json!({"kind": "peer", "name": "project.review"});
        let text = transcript(&[
            ("a1", "", reply_of(json!([words("Started.")]))),
            ("n1", "a1", kept(notice("finished", WAITS))),
            ("n2", "n1", kept(notice("failed: rate limit", "Halfway."))),
            ("n3", "n2", notice("finished", WAITS)),
            ("a2", "n3", reply_of(json!([words("I wait for it.")]))),
            ("u1", "a2", typed),
            ("p1", "u1", sent),
        ]);
        let entries = found(&text);
        assert_eq!(
            entries.iter().map(told).collect::<Vec<_>>(),
            ["read", "silent", "silent", "read", "read", "read", "read"],
            "the user's own words and an agent's stay theirs"
        );
        assert!(entries.iter().all(|e| e.unknown.is_empty()));
        let opens: Vec<bool> = entries.iter().map(Entry::opens).collect();
        assert_eq!(opens, [false, false, false, true, false, true, true]);

        let items = items_in(SESSION, &text);
        assert_eq!(
            shape(&items),
            [
                "a1<- text",
                "n1<-a1 work",
                "n2<-n1 work",
                "n3<-n2 work",
                "a2<-n3 text",
                "u1<-a2 user",
                "p1<-u1 work",
            ],
            "a thread has each"
        );
        let work = |text: &str| Kind::Work {
            from: "Fix the parser".into(),
            text: text.into(),
        };
        assert_eq!(items[1].kind, work(WAITS));
        assert_eq!(items[2].kind, work("failed: rate limit\n\nHalfway."));
    }

    /// Words forwarded to a subagent are told elsewhere. Anywhere else they may be the user's own.
    #[test]
    fn words_of_no_known_origin_are_silent_only_where_they_were_forwarded_to_a_subagent() {
        let line = |is_sidechain: bool, mode: Value| {
            is(
                json!({"type": "attachment", "uuid": "q1", "isSidechain": is_sidechain,
                "timestamp": "2026-12-01T10:00:00Z", "attachment": {"type": "queued_command",
                "prompt": "Go.", "commandMode": mode, "origin": {"kind": "unclassified"}}}),
            )
        };
        assert_eq!(line(true, Value::Null), "silent");
        assert_eq!(line(false, Value::Null), "unknown", "a session's own file");
        assert_eq!(line(true, "prompt".into()), "unknown", "a mode");
        let of_an_agent = json!({"type": "attachment", "uuid": "q1", "agentId": "a1",
            "timestamp": "2026-12-01T10:00:00Z", "attachment": {"type": "queued_command",
            "prompt": "Go.", "origin": {"kind": "unclassified"}}});
        assert_eq!(is(of_an_agent), "silent", "by the agent's id alone");
    }

    /// Each is an entry with an id, and the next one hangs on it.
    #[test]
    fn what_claude_code_tells_beside_the_conversation_is_silent_and_links_the_chain() {
        let attachment = |a: Value| json!({"type": "attachment", "attachment": a});
        let forwarded = |source: &str| {
            let mut v = attachment(
                json!({"type": "queued_command", "prompt": "Keep the old name.",
                "source_uuid": "q-1", "origin": {"kind": "unclassified"}, "isMeta": true,
                "forwardedIntent": {"lineage": "q-0", "source": source}}),
            );
            v["isSidechain"] = true.into();
            v["agentId"] = "a1".into();
            v
        };
        let informational = |level: &str| {
            json!({"type": "system", "subtype": "informational", "level": level,
                "content": "Moved to the background.", "isMeta": false})
        };
        let lines = [
            ("the user's words, forwarded", forwarded("typed")),
            (
                "a sentence of its own, forwarded",
                forwarded("unattributed"),
            ),
            (
                "a file that changed",
                attachment(json!({"type": "edited_text_file", "filename": "/src/a.rs",
                    "snippet": "1\tfn main() {}"})),
            ),
            (
                "a file",
                attachment(json!({"type": "file", "filename": "/src/a.rs",
                    "content": {"type": "text", "file": {"content": "fn main() {}"}}})),
            ),
            ("a notice", informational("notice")),
            ("a warning", informational("warning")),
        ];
        let says = lines.clone().map(|(what, mut line)| {
            line["uuid"] = "x1".into();
            line["timestamp"] = "2026-12-01T10:00:00Z".into();
            (what, is(line))
        });
        assert_eq!(says, lines.clone().map(|(what, _)| (what, "silent".into())));
        for (what, line) in lines {
            let text = transcript(&[
                ("a1", "", reply_of(json!([words("First.")]))),
                ("x1", "a1", line),
                ("a2", "", reply_of(json!([words("Elsewhere.")]))),
                ("a3", "x1", reply_of(json!([words("Then.")]))),
            ]);
            let entries = found(&text);
            let told: Vec<String> = entries.iter().map(told).collect();
            assert_eq!(told, ["read", "silent", "read", "read"], "{what}");
            let x1 = &entries[1];
            assert!(x1.unknown.is_empty(), "{what}: {:?}", x1.unknown);
            assert_eq!(x1.id.as_deref(), Some("x1"), "{what}");
            assert_eq!(x1.parent, Parent::Entry("a1".into()), "{what}");
            assert_eq!(
                shape(&items_in(SESSION, &text)),
                ["a1<- text", "a2<- text", "a3<-a1 text"],
                "{what}"
            );
        }
    }

    /// Claude Code writes a notice as a text, and one in a list of blocks is not read as a report.
    #[test]
    fn a_fork_report_in_a_list_of_blocks_is_unknown() {
        let report = "<summary>Agent \"Fix the parser\" finished</summary><result>Fixed.</result>";
        let entry = |content: Value| {
            let mut v = user_of(content);
            v["uuid"] = "e1".into();
            v["timestamp"] = "2026-12-01T10:00:00Z".into();
            v["origin"] = json!({"kind": "task-notification"});
            is(v)
        };
        assert_eq!(entry(report.into()), "read");
        assert_eq!(entry(json!([words(report)])), "unknown");
        assert_eq!(
            entry(json!([output("1"), words(report)])),
            "read, 1 read",
            "beside a tool's output"
        );
    }

    #[test]
    fn an_entry_tells_where_it_belongs_and_what_it_follows() {
        let tell = |v: Value| {
            let e = entry(0, v.to_string().as_bytes());
            (e.belongs, e.parent)
        };
        let named = || Parent::Entry("a1".into());
        assert_eq!(
            tell(json!({"uuid": "u1", "parentUuid": null, "isSidechain": false})),
            (Belongs::Main, Parent::Root)
        );
        assert_eq!(
            tell(json!({"uuid": "u1", "parentUuid": "a1"})),
            (Belongs::Main, named())
        );
        assert_eq!(
            tell(json!({"uuid": "u1", "parentUuid": null, "logicalParentUuid": "a1"})),
            (Belongs::Main, named()),
            "after a compaction"
        );
        assert_eq!(
            tell(json!({"type": "mode"})),
            (Belongs::Main, Parent::Untold)
        );
        assert_eq!(
            tell(json!({"type": "api-request", "agentId": "a7"})).0,
            Belongs::Subagent(Some("a7".into()))
        );
        assert_eq!(
            tell(json!({"uuid": "s1", "isSidechain": true})).0,
            Belongs::Subagent(None)
        );
    }

    /// Every fixture, subagents' too, and a transcript with entries, blocks and lines ai does not know
    /// and a last line that is still being written.
    #[test]
    fn a_read_from_any_line_on_gives_what_a_read_of_the_whole_file_gives() {
        let mut files = Vec::new();
        below(&fixture(""), &mut files);
        assert!(files.len() > 15);
        for path in files {
            reads_on(Harness::Claude, &path);
        }
        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("s-1.jsonl");
        let text = transcript(&[
            (
                "u1",
                "",
                user_of(json!([output("1"), {"type": "document"}])),
            ),
            ("x1", "u1", json!({"type": "brand_new"})),
            ("a1", "gone", reply_of(json!([call("2"), words("Done.")]))),
            ("u2", "a1", user_of(json!([output("2")]))),
            ("u2", "a1", user_of(json!([output("2")]))),
        ]);
        let mut bytes = text.into_bytes();
        bytes.extend(b"{\"type\":\"mode\"}\r\n{\"type\":\"new\"}\n\nnot json\n");
        bytes.extend(b"{\"uuid\":\"b\xC3\"}\n{\"uuid\":\"to");
        fs::write(&path, bytes).unwrap();
        let entries = reads_on(Harness::Claude, &path);
        assert_eq!(
            entries.iter().map(told).collect::<Vec<_>>(),
            [
                "read, b1 unknown",
                "unknown",
                "read, 1 read",
                "read",
                "read",
                "silent",
                "unknown",
                "silent",
                "unknown",
                "unknown",
            ]
        );
    }

    /// Adds every `.jsonl` file under `dir` to `files`.
    fn below(dir: &Path, files: &mut Vec<PathBuf>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            match e.file_type().unwrap() {
                t if t.is_dir() => below(&e.path(), files),
                t if t.is_file() && e.path().extension() == Some("jsonl".as_ref()) => {
                    files.push(e.path());
                }
                _ => {}
            }
        }
    }

    #[test]
    fn source_capture_refuses_links_into_external_files() {
        let dir = tempfile::TempDir::new().unwrap();
        let transcript = dir.path().join("s-1.jsonl");
        fs::write(&transcript, "").unwrap();
        let companion = transcript.with_extension("");
        fs::create_dir(&companion).unwrap();
        let outside = dir.path().join("external");
        fs::write(&outside, "outside session").unwrap();
        std::os::unix::fs::symlink(&outside, companion.join("linked-file")).unwrap();

        let error = capture(&transcript).unwrap_err();

        assert!(error.to_string().contains("not a symbolic link"));
    }

    #[test]
    fn a_session_went_on_in_the_ones_its_transcript_ends_with() {
        const SECOND: &str = "9f8e7d6c-5b4a-4c3d-8e2f-1a0b9c8d7e6f";
        let sessions = |path: &Path| -> Vec<String> {
            let found = went_on_in(path).into_iter();
            let beside = |o: Onward| {
                let file = format!("{}.jsonl", o.session);
                assert_eq!(o.transcript, path.with_file_name(file));
                o.session
            };
            found.map(beside).collect()
        };
        let before = fixture("moved/before.jsonl");
        assert_eq!(sessions(&before), [SECOND]);
        let at = went_on_in(&before).remove(0).at.unwrap();
        assert_eq!(at.to_string(), "2026-12-24T18:40:49.944Z");
        assert!(
            sessions(&fixture("moved/after.jsonl")).is_empty(),
            "a copy names where it came from, not where it goes on"
        );
        assert!(sessions(Path::new("/gone.jsonl")).is_empty());

        let dir = tempfile::TempDir::new().unwrap();
        let path = dir.path().join("s-1.jsonl");
        let mut long = format!("{}\n", "x".repeat(200 << 10)).into_bytes();
        long.extend(fs::read(&before).unwrap());
        long.extend(br#"{"type":"continued-in","continuedInSessionId":"s-3"}"#);
        long.extend(b"\n");
        long.extend(br#"{"type":"continued-in","continuedInSessionId":"../s-4"}"#);
        long.extend(b"\n");
        fs::write(&path, &long).unwrap();
        assert_eq!(
            sessions(&path),
            [SECOND, "s-3"],
            "the end of a long one, moved again; an id names a file beside it"
        );
    }

    #[test]
    fn a_directory_cannot_be_used_as_the_main_transcript() {
        let dir = tempfile::TempDir::new().unwrap();
        fs::write(dir.path().join("unrelated.jsonl"), "outside session").unwrap();

        let error = capture(dir.path()).unwrap_err();

        assert!(
            error
                .to_string()
                .contains("A transcript must be a regular file")
        );
    }

    /// Reads every transcript of a Claude Code projects folder, subagents' too: `~/.claude/projects`
    /// is the default one. `AI_TEST_CLAUDE_PROJECTS` names the folder; without it, or in a folder with
    /// no transcript, it fails and says so.
    ///
    /// It fails on everything that is unknown and not so on purpose: a new Claude Code has begun to
    /// write it. Of the user's entries that are unknown and name no origin, it counts those that begin
    /// with the same three words, and fails on such a group in five files or more, as Claude Code's own
    /// texts are in many. It prints names and counts: no text of a session, no id and no path.
    #[test]
    #[ignore = "reads the projects folder that AI_TEST_CLAUDE_PROJECTS names"]
    fn the_testers_own_sessions_read() {
        const DIR: &str = "AI_TEST_CLAUDE_PROJECTS";
        /// What is unknown on purpose, beside the kinds of the lists above.
        const ON_PURPOSE: &[&str] = &[
            "a meta entry of origin none",
            "a tool call Claude Code made itself",
            "a user entry of origin none",
            // Nobody has looked at what these are for.
            "a meta entry of origin 'human'",
            "a queued command of mode 'task-notification' and origin none",
            "a queued command of mode none and origin 'human'",
            "unknown attachment type 'budget_usd'",
            "unknown line type 'artifact-autoreact-ledger'",
            "unknown line type 'artifact-comment-monitor'",
            "unknown line type 'frame-link'",
        ];
        let Some(dir) = std::env::var_os(DIR).map(PathBuf::from) else {
            panic!("Set {DIR} to the projects folder this test reads, such as ~/.claude/projects.");
        };
        let of = |what: &str, names: &[&str]| -> Vec<String> {
            names
                .iter()
                .map(|n| format!("unknown {what} '{n}'"))
                .collect()
        };
        let mut known: BTreeSet<String> = ON_PURPOSE.iter().map(|n| n.to_string()).collect();
        known.extend(of("attachment type", UNKNOWN_ATTACHMENTS));
        known.extend(of("system subtype", UNKNOWN_SYSTEM));
        let mut files = Vec::new();
        below(&dir, &mut files);
        assert!(
            !files.is_empty(),
            "{DIR} names a folder that holds no transcript."
        );
        let mut counts = [0; 3];
        let mut noted: BTreeMap<String, usize> = BTreeMap::new();
        // The files that hold each group of nameless entries.
        let mut nameless: HashMap<String, BTreeSet<&Path>> = HashMap::new();
        for path in &files {
            let bytes = fs::read(path).unwrap();
            for entry in super::parse(b"", whole(&bytes), 0) {
                counts[match &entry.says {
                    Says::Parts(_) if entry.read().next().is_some() => 0,
                    Says::Nothing => 1,
                    Says::Parts(_) | Says::Unknown => 2,
                }] += 1;
                if entry
                    .unknown
                    .iter()
                    .any(|n| n.ends_with(" entry of origin none"))
                {
                    let v: Value = serde_json::from_slice(&entry.line).unwrap();
                    let words = text(&v["message"]["content"]);
                    let first: Vec<&str> = words.split_whitespace().take(3).collect();
                    nameless.entry(first.join(" ")).or_default().insert(path);
                }
                for what in entry.unknown {
                    *noted.entry(what).or_default() += 1;
                }
            }
        }
        let [read, silent, unknown] = counts;
        let widest = nameless.values().map(BTreeSet::len).max().unwrap_or(0);
        println!(
            "{} files: {read} entries read, {silent} silent, {unknown} unknown. {noted:#?}",
            files.len()
        );
        noted.retain(|what, _| !known.contains(what));
        assert!(noted.is_empty(), "On no list: {noted:#?}");
        assert!(
            widest < 5,
            "Unknown user entries that begin alike are in {widest} files: Claude Code may write \
             them."
        );
    }
}
