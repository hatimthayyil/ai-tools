//! Codex's rollout files read into the neutral model. A rollout file is one session's
//! transcript, one JSON record a line: `{timestamp, ordinal, type, payload}`, and on a
//! `response_item` line a `metadata` beside them. Codex numbers the records of a session from
//! 0, and only appends to the file.
//!
//! Every line is handed over ([`entries`]): read, silent, which is known to hold no conversation,
//! or unknown. What is known is named here, one by one, with why nothing is read of what is
//! silent. What ai does not know never stops the read: a record, a content part or a label of it is
//! handed over as unknown, and a field is noted by name beside what is read ([`Notes`]). So the
//! file of any Codex is read, one older than ai's reading of the records too.
//!
//! The conversation is read from the `response_item` records alone: they are what Codex
//! replays, and only they say where each part of a message came from. An `event_msg` record
//! tells the same things again for Codex's own screen, and is never read but as the marker of a
//! turn the user stopped and as the record that a turn is over.
//!
//! The file of a subagent begins, unless it was given none, with a copy of its sender's records,
//! numbered anew. Its first record says where the copy ends.
//!
//! A thread does not take its items from these entries: it takes them as [`super::read`] gives them,
//! which refuses a file where this reader goes on.

use std::path::Path;

use anyhow::Result;
use serde_json::{Map, Value, json};

use crate::{
    harness::{
        lines,
        notes::{Notes, a},
        read_on,
    },
    thread::model::{Belongs, Entry, EntryPart, Kind, Marker, Parent, Reading, Says, TurnEnd},
};

/// What stands for content only the model's provider can read.
pub(super) const ENCRYPTED: &str = "[encrypted]";

/// What stands for a message the assistant sent the user, of which Codex kept no text.
const UNAVAILABLE: &str = "[unavailable]";

/// What Codex's metadata says of an assistant message it wrote for a message the assistant
/// sent the user from a script, when it kept the whole of it: the record's text is the message.
const DELIVERED: &str = "codex:code-mode-delivery:v1:complete";

/// What begins the metadata of such a message when Codex did not keep the whole of it: what
/// it kept follows, and the record's own text is a note that the message is unavailable.
const DELIVERED_IN_PART: &str = "codex:code-mode-delivery:v1:incomplete:";

/// The entries of the rollout file at `path` from byte `from` on.
pub(super) fn entries(path: &Path, from: u64) -> Result<Reading> {
    read_on(path, from, parse)
}

/// The entries of `bytes`, whole lines of a rollout file from its byte `from` on. `first` is the
/// file's first line.
pub(super) fn parse(first: &[u8], bytes: &[u8], from: u64) -> Vec<Entry> {
    let head = Head::of(first);
    lines(bytes, from)
        .map(|(offset, line)| entry(&head, offset, line))
        .collect()
}

/// What a rollout file's first record says of the session.
#[derive(Default)]
struct Head {
    session: String,
    is_subagent: bool,
    /// The session a subagent was sent from.
    sender: Option<String>,
    /// The ordinal a subagent's own records begin at: those before it are copies of its sender's.
    own: Option<u64>,
}

impl Head {
    fn of(first: &[u8]) -> Head {
        let record = serde_json::from_slice::<Value>(first).unwrap_or_default();
        if record["type"] != "session_meta" {
            return Head::default();
        }
        let meta = &record["payload"];
        let spawned = &meta["source"]["subagent"];
        let text = |v: &Value| v.as_str().map(String::from);
        let sender = text(&meta["parent_thread_id"])
            .or_else(|| text(&spawned["thread_spawn"]["parent_thread_id"]));
        Head {
            session: text(&meta["id"]).unwrap_or_default(),
            is_subagent: sender.is_some() || !spawned.is_null(),
            sender,
            own: meta["subagent_history_start_ordinal"].as_u64(),
        }
    }

    /// Where the record of `ordinal`, which starts at byte `offset`, belongs.
    fn belongs(&self, offset: u64, ordinal: Option<u64>) -> Belongs {
        let is_copy = offset > 0 && ordinal.zip(self.own).is_some_and(|(n, own)| n < own);
        match (is_copy, self.is_subagent) {
            (true, _) => Belongs::Copy(self.sender.clone()),
            (false, true) => Belongs::Subagent(Some(self.session.clone())),
            (false, false) => Belongs::Main,
        }
    }
}

/// The entry of the line `line`, which starts at byte `offset`, of the file `head` begins.
fn entry(head: &Head, offset: u64, line: &[u8]) -> Entry {
    let mut notes = Notes::default();
    let value = serde_json::from_slice::<Value>(line).ok();
    let record = value.as_ref().and_then(Value::as_object);
    let ordinal = record.and_then(|r| r.get("ordinal")?.as_u64());
    let (mut ts, mut turn_end) = (None, None);
    let says = match (&value, record) {
        (_, Some(record)) => {
            ts = notes.time("a record", record);
            let name = match ordinal {
                Some(n) => format!("{}.{n}", head.session),
                None => format!("{}:{offset}", head.session),
            };
            let mut it = Record {
                name,
                notes,
                turn_end: None,
            };
            let says = it.says(record);
            turn_end = it.turn_end;
            notes = it.notes;
            says.unwrap_or(Says::Unknown)
        }
        (None, _) if line.trim_ascii().is_empty() => Says::Nothing,
        // A line Codex was killed in the middle of. When it resumes the session it ends the torn
        // line with a newline and writes on, so the torn text stays in the file for good, and
        // Codex's own loader skips it. A torn line took no ordinal.
        (None, _) => {
            notes.note("a line that is no JSON");
            Says::Unknown
        }
        (Some(_), None) => {
            notes.note("a line that is no record");
            Says::Unknown
        }
    };
    Entry {
        offset,
        line: line.into(),
        id: ordinal.map(|n| n.to_string()),
        parent: Parent::Untold,
        ts,
        belongs: head.belongs(offset, ordinal),
        says,
        turn_end,
        unknown: notes.0,
    }
}

/// The records that hold no conversation, by their type.
const SILENT_RECORDS: &[&str] = &[
    // What the session is: its id, its version of Codex and its source.
    "session_meta",
    // A turn's settings, the model and the folder among them; `ran_in` and `model` read them on
    // their own.
    "turn_context",
    // What a turn cost in tokens.
    "token_usage_record",
    // Codex's own state, the text of AGENTS.md, the tools and the environment, which it renders
    // into the injected messages.
    "world_state",
    // Whether the `agent_message` that follows starts a turn in Codex.
    "inter_agent_communication_metadata",
    // The tools a client offers the session.
    "dynamic_tools_updated",
    // What Codex keeps across a compaction, copies of what other records hold.
    "retained_context",
    // How risky Codex scored a tool call.
    "security_risk_score",
];

/// The `response_item` records that hold no conversation, by their type.
const SILENT_ITEMS: &[&str] = &[
    // The model's reasoning, as a summary and as content only the provider can read. The neutral
    // model has no kind for it.
    "reasoning",
    // The tools declared to the model.
    "additional_tools",
    // The provider's summary of a compacted context, which only it can read. The `compacted` record
    // marks the compaction.
    "compaction",
    "compaction_summary",
    "context_compaction",
    // A setting of the request, how much the model reasons.
    "configuration_update",
];

/// The `event_msg` records that hold no conversation, by their type.
const SILENT_EVENTS: &[&str] = &[
    // Where a turn of Codex's starts. A turn of the neutral model opens at a message.
    "task_started",
    "turn_started",
    // Token counts and rate limits.
    "token_count",
    "raw_response_completed",
    // The settings a turn runs under.
    "thread_settings_applied",
    // The goal the user set the session, which the neutral model has no kind for.
    "thread_goal_updated",
];

/// The turn items of an `item_completed` event that hold no conversation of their own, by their
/// type.
const SILENT_TURN_ITEMS: &[&str] = &[
    // What Codex's screen shows of something a `response_item` record holds as the model saw it: a
    // message, the reasoning, a tool call and its output, a compaction.
    "UserMessage",
    "AgentMessage",
    "Plan",
    "Reasoning",
    "HookPrompt",
    "FunctionCallOutput",
    "CommandExecution",
    "FileChange",
    "McpToolCall",
    "DynamicToolCall",
    "CollabAgentToolCall",
    "WebSearch",
    "ImageView",
    "ImageGeneration",
    "Extension",
    "ContextCompaction",
    // A note that a subagent started or finished, and one that a review began, with what it
    // reviews. Neither is said by the user or the assistant.
    "SubAgentActivity",
    "EnteredReviewMode",
    // A review ended, with its findings in `review_output`. Codex writes the same findings as an
    // assistant `message` in the record after this one, which is read.
    "ExitedReviewMode",
];

/// The `event_msg` record that a turn is over, by its type and the other name Codex reads it under.
/// It is the last record of a turn, after any Stop hook, and also of one that failed. A turn that was
/// stopped has a `turn_aborted` in its place.
const TURN_ENDS: [&str; 2] = ["task_complete", "turn_complete"];

/// The fields every response item that makes an item can have, beside its own: its type, its
/// id and how Codex allotted it, and what Codex keeps of the request that made it.
const ITEM: [&str; 4] = [
    "type",
    "id",
    "internal_chat_message_metadata_passthrough",
    "id_allocation",
];

/// What the content of a record says.
#[derive(Default)]
struct Said {
    /// The place of each part that is read, with its text, or a word in brackets for what is none.
    words: Vec<(usize, String)>,
    /// The place of each part ai cannot tell.
    unknown: Vec<usize>,
}

impl Said {
    /// Its words, joined by `by`.
    fn joined(&self, by: &str) -> String {
        let words: Vec<&str> = self.words.iter().map(|(_, text)| text.as_str()).collect();
        words.join(by)
    }

    /// A record of this content: `kind`, which its words make, then a part for each that is
    /// unknown.
    fn says(self, kind: Option<Kind>) -> Says {
        let read = kind.map(|kind| EntryPart::read(0, kind));
        let unknown = self.unknown.into_iter().map(EntryPart::unknown);
        Says::of(read.into_iter().chain(unknown).collect())
    }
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
    /// Something, in a form ai does not know.
    Odd,
}

impl<'v> Delivery<'v> {
    /// What `metadata`, that of a `response_item` record, says.
    fn read(metadata: Option<&'v Map<String, Value>>) -> Delivery<'v> {
        let get = |key| metadata.and_then(|m| m.get(key));
        match get("delivered_assistant_message") {
            Some(Value::String(mark)) => Delivery::Marked(mark),
            Some(_) => Delivery::Odd,
            None => match get("delivered_assistant_message_incomplete") {
                None | Some(Value::Bool(false)) => Delivery::None,
                Some(Value::Bool(true)) => Delivery::NotKept,
                Some(_) => Delivery::Odd,
            },
        }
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

/// A record as it is read, with what of it ai does not know. Each of its readings is `None` for
/// what cannot be read at all, once that is noted.
struct Record {
    /// Its name among the records of every session, for a call that has no id.
    name: String,
    notes: Notes,
    /// How a turn ended, once the record is read as one of its end.
    turn_end: Option<TurnEnd>,
}

impl Record {
    /// What the record `record` says.
    fn says(&mut self, record: &Map<String, Value>) -> Option<Says> {
        let tag = self.notes.text("a record", record, "type")?;
        let of = format!("{} record", a(tag));
        // Codex's metadata of a record sits beside the payload of a `response_item` alone.
        let beside: &[&str] = match tag {
            "response_item" => &["metadata"],
            _ => &[],
        };
        let known = ["timestamp", "ordinal", "type", "payload"];
        self.notes.only(&of, record, &[&known, beside]);
        if SILENT_RECORDS.contains(&tag) {
            return Some(Says::Nothing);
        }
        let payload = match self.notes.field(&of, record, "payload")? {
            Value::Object(payload) => payload,
            other => {
                self.notes.odd(&of, "payload", other);
                return None;
            }
        };
        match tag {
            "response_item" => {
                let metadata = record.get("metadata").and_then(Value::as_object);
                self.response(payload, metadata)
            }
            "event_msg" => self.event(payload),
            "compacted" => Some(self.compacted(payload)),
            "inter_agent_communication" => self.communication(payload),
            // A `realtime_item`, a frame of a spoken conversation, is among these. It may hold what
            // the user and the assistant said, and the neutral model has no kind for it.
            other => {
                self.notes.note(format!("unknown record type '{other}'"));
                None
            }
        }
    }

    /// The text field `key` of `of`, which Codex always writes, as null when it has no value.
    fn nullable<'v>(
        &mut self,
        of: &str,
        fields: &'v Map<String, Value>,
        key: &str,
    ) -> Option<&'v str> {
        match self.notes.field(of, fields, key)? {
            Value::Null => None,
            _ => self.notes.optional(of, fields, key),
        }
    }

    /// What the content `parts` of `of` says: a text part its text, and an image, a sound or an
    /// encrypted part a word in brackets. A part of a type that is not among `types`, those the
    /// record's content holds, is unknown.
    fn said(&mut self, of: &str, parts: &[Value], types: &[&str]) -> Said {
        let mut said = Said::default();
        for (place, part) in parts.iter().enumerate() {
            match self.part(of, part, types) {
                Some(text) => said.words.push((place, text)),
                None => said.unknown.push(place),
            }
        }
        said
    }

    /// What the content part `part` of `of` says, as [`Record::said`] tells it; `None` when it is
    /// unknown.
    fn part(&mut self, of: &str, part: &Value, types: &[&str]) -> Option<String> {
        let Some(fields) = part.as_object() else {
            self.notes
                .note(format!("a content part of {of} that is no object"));
            return None;
        };
        let tag = self
            .notes
            .text(&format!("a content part of {of}"), fields, "type")?;
        let part_of = format!("{} part of {of}", a(tag));
        let (known, word): (&[&str], _) = match tag {
            _ if !types.contains(&tag) => {
                self.notes
                    .note(format!("unknown content type '{tag}' of {of}"));
                return None;
            }
            "input_text" => (&["type", "text"], None),
            "output_text" => (&["type", "text", "annotations", "logprobs"], None),
            "input_image" => (&["type", "image_url", "file_id", "detail"], Some("[image]")),
            "input_audio" => (&["type", "audio_url", "file_id"], Some("[audio]")),
            _ => (&["type", "encrypted_content"], Some(ENCRYPTED)),
        };
        self.notes.only(&part_of, fields, &[known]);
        match word {
            Some(word) => Some(word.into()),
            None => self.notes.text(&part_of, fields, "text").map(String::from),
        }
    }

    /// The list field `key` of `of`.
    fn list<'v>(
        &mut self,
        of: &str,
        fields: &'v Map<String, Value>,
        key: &str,
    ) -> Option<&'v [Value]> {
        match self.notes.field(of, fields, key)? {
            Value::Array(list) => Some(list),
            other => {
                self.notes.odd(of, key, other);
                None
            }
        }
    }

    /// What the `output` of the output record `item`, `of`, says: its text, or its content parts, a
    /// line each. A part ai cannot tell is noted, and left out.
    fn output(&mut self, of: &str, item: &Map<String, Value>) -> Option<String> {
        const PARTS: [&str; 4] = [
            "input_text",
            "input_image",
            "input_audio",
            "encrypted_content",
        ];
        match self.notes.field(of, item, "output")? {
            Value::String(text) => Some(text.clone()),
            Value::Array(parts) => Some(self.said(of, parts, &PARTS).joined("\n")),
            other => {
                self.notes.odd(of, "output", other);
                None
            }
        }
    }

    /// What the `response_item` record of the payload `item` says, `metadata` beside it.
    fn response(
        &mut self,
        item: &Map<String, Value>,
        metadata: Option<&Map<String, Value>>,
    ) -> Option<Says> {
        let tag = self.notes.text("a 'response_item' record", item, "type")?;
        if SILENT_ITEMS.contains(&tag) {
            return Some(Says::Nothing);
        }
        let of = format!("{} item", a(tag));
        let of = of.as_str();
        let delivery = Delivery::read(metadata);
        let kind = match tag {
            "message" => {
                let none = Map::new();
                let metadata = metadata.unwrap_or(&none);
                let is_summary =
                    self.notes
                        .flag("a record's metadata", metadata, "compaction_output");
                return self.message(item, is_summary, delivery);
            }
            "agent_message" => {
                let known = ["author", "recipient", "content"];
                self.notes.only(of, item, &[&ITEM, &known]);
                self.notes.has(of, item, &["recipient"]);
                let from = self.notes.text(of, item, "author")?.into();
                let parts = self.list(of, item, "content")?;
                let said = self.said(of, parts, &["input_text", "encrypted_content"]);
                // A message of parts ai cannot tell alone is unknown.
                let is_read = said.unknown.is_empty() || !said.words.is_empty();
                let text = said.joined("\n");
                return Some(said.says(is_read.then_some(Kind::Work { from, text })));
            }
            "function_call" => {
                let known = [
                    "status",
                    "name",
                    "namespace",
                    "arguments",
                    "call_id",
                    "encrypted_content",
                    "encrypted_function_args",
                ];
                self.notes.only(of, item, &[&ITEM, &known]);
                let arguments = self.notes.text(of, item, "arguments")?;
                let input = serde_json::from_str(arguments)
                    .unwrap_or_else(|_| Value::String(arguments.into()));
                self.call(of, item, input)?
            }
            "custom_tool_call" => {
                let known = [
                    "status",
                    "call_id",
                    "name",
                    "namespace",
                    "input",
                    "encrypted_content",
                ];
                self.notes.only(of, item, &[&ITEM, &known]);
                let input = self.notes.text(of, item, "input")?.into();
                self.call(of, item, input)?
            }
            "local_shell_call" => {
                let known = ["call_id", "status", "action", "encrypted_content"];
                self.notes.only(of, item, &[&ITEM, &known]);
                self.notes.has(of, item, &["status"]);
                let id = match self.nullable(of, item, "call_id") {
                    Some(id) => Some(id),
                    None => self.notes.optional(of, item, "id"),
                };
                let id = id.map_or(self.name.clone(), String::from);
                let input = self.notes.field(of, item, "action")?.clone();
                let name = "local_shell".into();
                Kind::ToolCall { id, name, input }
            }
            "tool_search_call" => {
                let known = [
                    "call_id",
                    "status",
                    "execution",
                    "arguments",
                    "encrypted_content",
                ];
                self.notes.only(of, item, &[&ITEM, &known]);
                self.notes.has(of, item, &["execution"]);
                let id = self.nullable(of, item, "call_id");
                let id = id.map_or(self.name.clone(), String::from);
                let input = self.notes.field(of, item, "arguments")?.clone();
                let name = "tool_search".into();
                Kind::ToolCall { id, name, input }
            }
            // The provider runs the search, so no record gives its result.
            "web_search_call" => {
                let known = ["status", "action", "encrypted_content"];
                self.notes.only(of, item, &[&ITEM, &known]);
                let id = self.notes.optional(of, item, "id");
                let id = id.map_or(self.name.clone(), String::from);
                // A search has no action until the provider says what it does.
                let input = item.get("action").cloned().unwrap_or_default();
                let name = "web_search".into();
                Kind::ToolCall { id, name, input }
            }
            // The image itself, `result`, is not carried.
            "image_generation_call" => {
                let known = ["status", "revised_prompt", "result", "encrypted_content"];
                self.notes.only(of, item, &[&ITEM, &known]);
                self.notes.has(of, item, &["result"]);
                let id = self.notes.optional(of, item, "id");
                let id = id.map_or(self.name.clone(), String::from);
                let input = json!({
                    "status": self.notes.text(of, item, "status"),
                    "revised_prompt": self.notes.optional(of, item, "revised_prompt"),
                });
                let name = "image_generation".into();
                Kind::ToolCall { id, name, input }
            }
            "function_call_output" => {
                let known = ["call_id", "name", "namespace", "output"];
                self.notes.only(of, item, &[&ITEM, &known]);
                let output = self.output(of, item);
                match self.notes.optional(of, item, "call_id") {
                    // Passed over with it: what the metadata says of a message this call
                    // sent the user, its text or that Codex did not keep it. The text is the
                    // call's own `text` argument, which the call's item holds.
                    Some(id) => result(id, output?),
                    None if item.contains_key("call_id") => return None,
                    None if delivery != Delivery::None => {
                        self.notes
                            .note(format!("a message delivered by no call in {of}"));
                        return None;
                    }
                    // Silent: context Codex hands the model in the form of a tool's
                    // output, under a `name` and no call: a hook's output it encrypted, a
                    // note on the token budget, an approved plan. No call asked for it.
                    None => return Some(Says::Nothing),
                }
            }
            "custom_tool_call_output" => {
                let known = ["call_id", "name", "output"];
                self.notes.only(of, item, &[&ITEM, &known]);
                let output = self.output(of, item)?;
                result(self.notes.text(of, item, "call_id")?, output)
            }
            "tool_search_output" => {
                let known = ["call_id", "status", "execution", "tools"];
                self.notes.only(of, item, &[&ITEM, &known]);
                self.notes.has(of, item, &["status", "execution"]);
                let tools = Value::from(self.list(of, item, "tools")?).to_string();
                // One that names no call answers a search before it, which its line does not tell.
                let id = self.nullable(of, item, "call_id").unwrap_or_default();
                if id.is_empty() {
                    self.notes.note(format!("no call named in {of}"));
                }
                result(id, tools)
            }
            other => {
                self.notes.note(format!("unknown response item '{other}'"));
                return None;
            }
        };
        // Codex marks a delivered message on an assistant message and on the output of the tool
        // call that sent it, and on no other record.
        if delivery == Delivery::Odd || delivery != Delivery::None && tag != "function_call_output"
        {
            self.notes
                .note(format!("a delivered message marked on {of}"));
        }
        Some(Says::one(kind))
    }

    /// The tool call of the call record `item`, `of`. A tool is named by its `name`, after its
    /// `namespace` and a dot when it has one, as a tool of an MCP server or of Codex's
    /// collaboration tools does.
    fn call(&mut self, of: &str, item: &Map<String, Value>, input: Value) -> Option<Kind> {
        let id = self.notes.text(of, item, "call_id");
        let name = self.notes.text(of, item, "name")?;
        Some(Kind::ToolCall {
            id: id?.into(),
            name: match self.notes.optional(of, item, "namespace") {
                Some(namespace) => format!("{namespace}.{name}"),
                None => name.into(),
            },
            input,
        })
    }

    /// What the `message` response item `message` says: the user's words, the assistant's words,
    /// the marker of a compaction's summary, when it `is_summary`, or nothing for a message Codex
    /// injected. `delivery` is what the record's metadata says of a message delivered to the user,
    /// which Codex says of an assistant message alone.
    fn message(
        &mut self,
        message: &Map<String, Value>,
        is_summary: bool,
        delivery: Delivery,
    ) -> Option<Says> {
        const FIELDS: [&str; 5] = ["role", "content", "phase", "status", "encrypted_content"];
        const PARTS: [&str; 4] = ["input_text", "input_image", "input_audio", "output_text"];
        let role = self.notes.text("a message", message, "role")?;
        let of = format!("{} message", a(role));
        let of = of.as_str();
        self.notes.only(of, message, &[&ITEM, &FIELDS]);
        if delivery != Delivery::None && role != "assistant" {
            self.notes
                .note(format!("a delivered message marked on {of}"));
        }
        match role {
            // The assistant's words, whatever labels they carry: Codex labels none of them.
            "assistant" => {
                // The summary a compaction made on this machine: the model's words, and not
                // said to the user.
                if is_summary {
                    return Some(Says::one(Kind::Marker(Marker::Summary)));
                }
                // A message the assistant sent the user from a script, which Codex writes
                // as an assistant message of its own once the send is confirmed. What it
                // kept of a message it did not keep whole is in the metadata, cut short,
                // and the record's text is then Codex's note that the message is
                // unavailable, which the assistant never said.
                let kept = match delivery {
                    Delivery::None | Delivery::Marked(DELIVERED) => None,
                    Delivery::Marked(mark) if mark.starts_with(DELIVERED_IN_PART) => {
                        Some(&mark[DELIVERED_IN_PART.len()..])
                    }
                    Delivery::Marked(_) | Delivery::NotKept | Delivery::Odd => {
                        // The mark can hold the message, so the note does not.
                        self.notes
                            .note(format!("an unknown mark of a delivered message on {of}"));
                        return None;
                    }
                };
                if let Some(kept) = kept {
                    let kept = if kept.is_empty() { UNAVAILABLE } else { kept };
                    return Some(Says::one(Kind::Text(kept.into())));
                }
                let phase = self.notes.optional(of, message, "phase");
                if let Some(other) = phase
                    .filter(|p| !matches!(*p, "commentary" | "partial_answer" | "final_answer"))
                {
                    self.notes.note(format!("unknown phase '{other}'"));
                }
                let parts = self.list(of, message, "content")?;
                let said = self.said(of, parts, &PARTS);
                let mut words = said.joined("");
                if words.is_empty() && said.unknown.is_empty() {
                    if !message.contains_key("encrypted_content") {
                        return Some(Says::Nothing);
                    }
                    words = ENCRYPTED.into();
                }
                let mut says = said.says((!words.is_empty()).then_some(Kind::Text(words)));
                if let Says::Parts(parts) = &mut says
                    && phase == Some("final_answer")
                {
                    EntryPart::mark_final(parts);
                }
                Some(says)
            }
            // Injected, whatever its labels: the developer role is never the user typing. It
            // holds the instructions, the permissions, notes on tools, and a hook's output.
            "developer" => {
                let parts = self.list(of, message, "content")?;
                let sources = self.sources(of, message, parts.len());
                if sources.contains(&Source::User) {
                    self.notes
                        .note(format!("a part labelled as the user's words in {of}"));
                    return None;
                }
                Some(Says::Nothing)
            }
            // The user's words are the parts Codex labels as theirs; every other part of the
            // message is injected, and a message with none of theirs says nothing. Of a part with
            // no label ai cannot tell the user's words from injected text, so it is unknown.
            "user" => {
                let parts = self.list(of, message, "content")?;
                let mut said = self.said(of, parts, &PARTS);
                let sources = self.sources(of, message, parts.len());
                let unlabelled = (sources.iter().enumerate())
                    .filter(|(_, source)| **source == Source::Unknown)
                    .map(|(place, _)| place);
                for place in unlabelled {
                    self.notes
                        .note(format!("a part with no source label in {of}"));
                    if !said.unknown.contains(&place) {
                        said.unknown.push(place);
                    }
                }
                said.unknown.sort_unstable();
                said.words
                    .retain(|(place, _)| sources[*place] == Source::User);
                let words = (!said.words.is_empty()).then(|| Kind::User(said.joined("\n")));
                Some(said.says(words))
            }
            other => {
                self.notes.note(format!("unknown role '{other}'"));
                None
            }
        }
    }

    /// The source of each of the `parts` content parts of the message `message`, `of`, by the
    /// labels Codex keeps beside them in the message's `internal_chat_message_metadata_passthrough`,
    /// one for each part in order: the `provenance.type` of `content_item_metadata`, and where that
    /// does not tell, as in the files of a Codex that wrote none, `user.text` in
    /// `content_item_kinds`. Codex leaves the labels out when it knows no part's source, and a label
    /// a part lacks says the same. A message's text is never looked at, nor is the record after it.
    fn sources(&mut self, of: &str, message: &Map<String, Value>, parts: usize) -> Vec<Source> {
        let beside = message.get("internal_chat_message_metadata_passthrough");
        let list = |key: &str| {
            let list = beside.and_then(|b| b.get(key)?.as_array());
            list.map_or(&[][..], Vec::as_slice)
        };
        let (labels, kinds) = (list("content_item_metadata"), list("content_item_kinds"));
        let mut provenance = |i: usize| {
            let tag = labels
                .get(i)
                .and_then(|l| l.get("provenance")?.get("type")?.as_str());
            match tag {
                None | Some("unknown" | "user_configured") => Source::Unknown,
                Some("user") => Source::User,
                // AGENTS.md, skills, the configured developer instructions, and what a tool
                // adds to the context.
                Some("agents_md" | "skills" | "developer_instructions" | "tool") => {
                    Source::Injected
                }
                // What Codex itself adds, and what a hook prints, ai's thread view among it.
                // Passed over with it: three things the user does that Codex labels as its
                // own, a `!command`, an answer to a question the assistant asked through
                // its question tool, and a goal. The label is all that tells the user's words
                // from injected text, so they open no turn.
                Some("harness") => Source::Injected,
                Some(other) => {
                    self.notes
                        .note(format!("unknown provenance '{other}' in {of}"));
                    Source::Unknown
                }
            }
        };
        let source = |i: usize| match provenance(i) {
            Source::Unknown if kinds.get(i).is_some_and(|kind| kind == "user.text") => Source::User,
            source => source,
        };
        (0..parts).map(source).collect()
    }

    /// The marker the `compacted` record `compacted` makes: Codex compacted its context
    /// here. The record's `replacement_history` is what the model sees from here on, copies of
    /// earlier messages and a summary only the provider can read: it is no line of the file, and
    /// is not read. Every record before this one stays where it was.
    fn compacted(&mut self, compacted: &Map<String, Value>) -> Says {
        const OF: &str = "a 'compacted' record";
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
        self.notes.only(OF, compacted, &[&FIELDS]);
        self.notes.has(OF, compacted, &["message"]);
        Says::one(Kind::Marker(Marker::Compaction))
    }

    /// The work the `inter_agent_communication` record `mail` makes: a message from one
    /// agent to another, in the form Codex 0.177 reads and no longer writes; it writes
    /// `agent_message` response items.
    fn communication(&mut self, mail: &Map<String, Value>) -> Option<Says> {
        const OF: &str = "an 'inter_agent_communication' record";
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
        self.notes.only(OF, mail, &[&FIELDS]);
        self.notes.has(OF, mail, &["recipient", "trigger_turn"]);
        let from = self.notes.text(OF, mail, "author")?.into();
        let said = self.notes.text(OF, mail, "content")?;
        let text = match said.is_empty() && mail.contains_key("encrypted_content") {
            true => ENCRYPTED.into(),
            false => said.into(),
        };
        Some(Says::one(Kind::Work { from, text }))
    }

    /// What the `event_msg` record `event` says: the marker of a turn the user stopped, and
    /// nothing else. Codex writes an event for its own screen, and what one tells of the
    /// conversation a `response_item` record tells too.
    fn event(&mut self, event: &Map<String, Value>) -> Option<Says> {
        let tag = self.notes.text("an 'event_msg' record", event, "type")?;
        let of = format!("{} event", a(tag));
        let of = of.as_str();
        match tag {
            silent if SILENT_EVENTS.contains(&silent) => Some(Says::Nothing),
            end if TURN_ENDS.contains(&end) => {
                self.turn_end = Some(TurnEnd::Over);
                Some(Says::Nothing)
            }
            "turn_aborted" => {
                self.turn_end = Some(TurnEnd::Stopped);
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
                self.notes.only(of, event, &[&FIELDS]);
                self.notes.has(of, event, &["turn_id"]);
                match self.notes.text(of, event, "reason")? {
                    "interrupted" => Some(Says::one(Kind::Marker(Marker::Interrupt))),
                    // Silent: Codex ended the turn itself, for a task that replaced it, a
                    // review that ended or a budget it reached. The user stopped nothing.
                    "replaced" | "review_ended" | "budget_limited" => Some(Says::Nothing),
                    other => {
                        self.notes.note(format!("unknown reason '{other}' of {of}"));
                        None
                    }
                }
            }
            "item_completed" => {
                let item = match self.notes.field(of, event, "item")? {
                    Value::Object(item) => item,
                    other => {
                        self.notes.odd(of, "item", other);
                        return None;
                    }
                };
                let kind = self.notes.text("a turn item", item, "type")?;
                if SILENT_TURN_ITEMS.contains(&kind) {
                    return Some(Says::Nothing);
                }
                self.notes.note(format!("unknown turn item '{kind}'"));
                None
            }
            // A `thread_rolled_back` is among these: it takes back the turns before it, which ai
            // cannot tell.
            other => {
                self.notes.note(format!("unknown event '{other}'"));
                None
            }
        }
    }
}

/// The output `output` of the tool call `id`. Whether the tool failed is not in the file.
fn result(id: &str, output: String) -> Kind {
    Kind::ToolResult {
        id: id.into(),
        output,
        is_error: false,
    }
}

#[cfg(test)]
mod tests;
