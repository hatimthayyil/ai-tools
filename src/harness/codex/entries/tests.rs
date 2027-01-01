use std::{
    collections::BTreeMap,
    fs,
    ops::AddAssign,
    path::{Path, PathBuf},
};

use super::*;
use crate::{
    harness::{Adapter, Harness, first_line, reads_on, whole},
    thread::model::What,
};

const SESSION: &str = "0199c0de-0001-7000-8000-00000000c0de";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/codex")
        .join(name)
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

/// What an entry says: `silent`, `unknown`, or each of its parts, `read` or `unknown` after its
/// mark, `!` after the end of the model's last reply.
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

/// The entries of the rollout file `bytes`.
fn found(bytes: &[u8]) -> Vec<Entry> {
    let bytes = whole(bytes);
    parse(first_line(bytes), bytes, 0)
}

/// What the entry of `record` says, as [`told`] writes it, and what of it is unknown.
fn says(record: Value) -> (String, Vec<String>) {
    let text = rollout(&[record]);
    let entries = found(text.as_bytes());
    assert_eq!(entries.len(), 2);
    (told(&entries[1]), entries[1].unknown.clone())
}

/// An entry that says `what`, with `notes` of what is unknown in it.
fn is(what: &str, notes: &[&str]) -> (String, Vec<String>) {
    (what.into(), notes.iter().map(|n| n.to_string()).collect())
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

/// The first record of a subagent's session, whose own records begin at the ordinal `own`.
fn subagents(own: Option<u64>) -> Value {
    let mut first = meta("0.163.0");
    first["payload"]["source"] =
        json!({"subagent": {"thread_spawn": {"parent_thread_id": "s-parent", "depth": 1}}});
    if let Some(own) = own {
        first["payload"]["subagent_history_start_ordinal"] = own.into();
    }
    first
}

#[test]
fn a_record_ai_does_not_know_is_handed_over_as_unknown_and_named() {
    for (record, what) in [
        (
            json!({"type": "mystery", "payload": {}}),
            "unknown record type 'mystery'",
        ),
        (
            json!({"type": "realtime_item", "payload": {}}),
            "unknown record type 'realtime_item'",
        ),
        (json!({"payload": {}}), "no field 'type' in a record"),
        (
            json!({"type": "event_msg"}),
            "no field 'payload' in an 'event_msg' record",
        ),
        (
            item(json!({"type": "mystery"})),
            "unknown response item 'mystery'",
        ),
        (
            item(json!({"type": "compaction_trigger"})),
            "unknown response item 'compaction_trigger'",
        ),
        (event(json!({"type": "mystery"})), "unknown event 'mystery'"),
        (
            event(json!({"type": "user_message", "message": "hi"})),
            "unknown event 'user_message'",
        ),
        (
            event(json!({"type": "thread_rolled_back", "num_turns": 1})),
            "unknown event 'thread_rolled_back'",
        ),
        (
            event(json!({"type": "item_completed", "item": {"type": "Mystery"}})),
            "unknown turn item 'Mystery'",
        ),
        (
            event(json!({"type": "turn_aborted", "turn_id": null, "reason": "bored"})),
            "unknown reason 'bored' of a 'turn_aborted' event",
        ),
        (
            message("system", &[("hi", "user")]),
            "unknown role 'system'",
        ),
    ] {
        assert_eq!(says(record), is("unknown", &[what]));
    }
    let refusal = json!({"type": "message", "role": "assistant", "content": [
        {"type": "refusal", "refusal": "no"}, {"type": "output_text", "text": "Yes."}]});
    assert_eq!(
        says(item(refusal)),
        is(
            "read, b0 unknown",
            &["unknown content type 'refusal' of an 'assistant' message"]
        )
    );
    let aside = json!({"type": "message", "role": "assistant", "phase": "aside",
                       "content": [{"type": "output_text", "text": "Yes."}]});
    assert_eq!(says(item(aside)), is("read", &["unknown phase 'aside'"]));

    // What follows reads on.
    let text = rollout(&[
        prompt("Go on."),
        json!({"type": "mystery", "payload": {}}),
        answer("Done.", Some("final_answer")),
    ]);
    let all: Vec<String> = found(text.as_bytes()).iter().map(told).collect();
    assert_eq!(all, ["silent", "read", "unknown", "read!"]);
    let text = format!("{}[1, 2]\n\n{{\"type\n", rollout(&[]));
    let found: Vec<_> = found(text.as_bytes())
        .into_iter()
        .map(|e| (told(&e), e.unknown))
        .collect();
    assert_eq!(
        found,
        [
            is("silent", &[]),
            is("unknown", &["a line that is no record"]),
            is("silent", &[]),
            is("unknown", &["a line that is no JSON"]),
        ]
    );
}

#[test]
fn a_part_of_a_user_message_without_a_label_is_unknown() {
    const WHY: &str = "a part with no source label in a 'user' message";
    let bare = item(json!({
        "type": "message", "role": "user",
        "content": [{"type": "input_text", "text": "Go on."}],
    }));
    assert_eq!(says(bare), is("b0 unknown", &[WHY]));
    let short = item(json!({
        "type": "message", "role": "user",
        "content": [{"type": "input_text", "text": "One."}, {"type": "input_text", "text": "Two."}],
        "internal_chat_message_metadata_passthrough": {
            "content_item_metadata": [{"provenance": {"type": "user"}}],
        },
    }));
    assert_eq!(says(short), is("read, b1 unknown", &[WHY]));
    for (parts, what) in [
        (
            &[("One.", "user"), ("Two.", "unknown")][..],
            "read, b1 unknown",
        ),
        (&[("One.", "user_configured")], "b0 unknown"),
        (&[("One.", "")], "b0 unknown"),
        (&[("One.", "harness"), ("Two.", "")], "b1 unknown"),
    ] {
        assert_eq!(says(message("user", parts)), is(what, &[WHY]), "{parts:?}");
    }
    assert_eq!(
        says(message("user", &[("One.", "oracle")])),
        is(
            "b0 unknown",
            &["unknown provenance 'oracle' in a 'user' message", WHY]
        )
    );
    assert_eq!(
        says(message("developer", &[("One.", "user")])),
        is(
            "unknown",
            &["a part labelled as the user's words in a 'developer' message"]
        ),
        "Codex gives only a user message that label"
    );
}

/// A record that lacks a field it cannot be read without is unknown; one that lacks another is
/// read, and the field is noted.
#[test]
fn a_record_that_lacks_a_field_reads_as_far_as_it_goes() {
    let without = |mut record: Value, key: &str| {
        record["payload"].as_object_mut().unwrap().remove(key);
        says(record)
    };
    let shell = item(
        json!({"type": "local_shell_call", "call_id": "c1", "status": "completed",
                       "action": {"type": "exec", "command": ["ls"]}}),
    );
    let search = item(
        json!({"type": "tool_search_call", "call_id": null, "execution": "client",
                        "arguments": {}}),
    );
    let mail = item(
        json!({"type": "agent_message", "author": "/root/a", "recipient": "/root",
                      "content": []}),
    );
    let stopped = event(json!({"type": "turn_aborted", "turn_id": null, "reason": "interrupted"}));
    let compacted = json!({"type": "compacted", "payload": {"message": ""}});
    for (record, of, needed, other) in [
        (
            &shell,
            "a 'local_shell_call' item",
            &["action"][..],
            &["status", "call_id"][..],
        ),
        (
            &search,
            "a 'tool_search_call' item",
            &["arguments"],
            &["execution", "call_id"],
        ),
        (
            &mail,
            "an 'agent_message' item",
            &["author", "content"],
            &["recipient"],
        ),
        (
            &call("c1"),
            "a 'function_call' item",
            &["name", "arguments", "call_id"],
            &[],
        ),
        (
            &output("c1"),
            "a 'function_call_output' item",
            &["output"],
            &[],
        ),
        (
            &stopped,
            "a 'turn_aborted' event",
            &["reason"],
            &["turn_id"],
        ),
        (&compacted, "a 'compacted' record", &[], &["message"]),
    ] {
        assert_eq!(says(record.clone()), is("read", &[]), "{of}");
        for (keys, what) in [(needed, "unknown"), (other, "read")] {
            for key in keys {
                let note = format!("no field '{key}' in {of}");
                assert_eq!(without(record.clone(), key), is(what, &[&note]));
            }
        }
    }
    let unasked = json!({"type": "function_call_output", "name": "note", "output": "x"});
    assert_eq!(says(item(unasked.clone())), is("silent", &[]));
    let mut odd = unasked;
    odd["call_id"] = Value::Null;
    assert_eq!(
        says(item(odd)),
        is(
            "unknown",
            &["field 'call_id' of a 'function_call_output' item is null"]
        )
    );
    let searched = item(json!({"type": "tool_search_output", "call_id": null,
                               "status": "completed", "execution": "client", "tools": []}));
    assert_eq!(
        says(searched),
        is("read", &["no call named in a 'tool_search_output' item"])
    );
    let mut flagged = answer("A summary.", None);
    flagged["metadata"] = json!({"compaction_output": "yes"});
    assert_eq!(
        says(flagged),
        is(
            "read",
            &["field 'compaction_output' of a record's metadata is a text"]
        )
    );
    let mut undated = prompt("Go on.");
    undated["timestamp"] = "yesterday".into();
    assert_eq!(
        says(undated),
        is("read", &["field 'timestamp' of a record is no time"])
    );
}

#[test]
fn a_delivered_message_marked_in_a_form_codex_does_not_write_is_unknown() {
    const WHY: &str = "an unknown mark of a delivered message on an 'assistant' message";
    let marked = |mut record: Value, mark: Value| {
        record["metadata"] = json!({"delivered_assistant_message": mark});
        says(record)
    };
    let secret = "The words of a message.";
    for mark in [
        secret.into(),
        "codex:code-mode-delivery:v2:complete".into(),
        7.into(),
        Value::Null,
    ] {
        assert_eq!(
            marked(answer("Sent.", None), mark),
            is("unknown", &[WHY]),
            "and the note does not hold the mark, which can be the message"
        );
    }
    let mut flagged = answer("Sent.", None);
    flagged["metadata"] = json!({"delivered_assistant_message_incomplete": true});
    assert_eq!(says(flagged), is("unknown", &[WHY]));
    let whole = "codex:code-mode-delivery:v1:complete";
    assert_eq!(
        marked(prompt("Send it."), whole.into()),
        is("read", &["a delivered message marked on a 'user' message"])
    );
    assert_eq!(
        marked(call("c1"), whole.into()),
        is(
            "read",
            &["a delivered message marked on a 'function_call' item"]
        )
    );
    let unasked = item(json!({"type": "function_call_output", "name": "note", "output": "x"}));
    assert_eq!(
        marked(unasked, secret.into()),
        is(
            "unknown",
            &["a message delivered by no call in a 'function_call_output' item"]
        )
    );

    let mut plain = answer("Sent.", None);
    plain["metadata"] = json!({"delivered_assistant_message_incomplete": false});
    assert_eq!(says(plain), is("read", &[]));
}

#[test]
fn a_field_ai_does_not_know_is_noted_where_it_could_hold_words() {
    let with = |mut record: Value, at: &str, what: &str, note: &str| {
        let fields = record.pointer_mut(at).unwrap().as_object_mut().unwrap();
        fields.insert("new".into(), json!(["x"]));
        let note = format!("unknown field 'new' of {note}");
        assert_eq!(says(record), is(what, &[&note]));
    };
    let stopped = event(json!({"type": "turn_aborted", "turn_id": null, "reason": "interrupted"}));
    let compacted = json!({"type": "compacted", "payload": {"message": ""}});
    with(prompt("Go on."), "", "read", "a 'response_item' record");
    with(
        event(json!({"type": "token_count"})),
        "",
        "silent",
        "an 'event_msg' record",
    );
    with(prompt("Go on."), "/payload", "read", "a 'user' message");
    with(
        prompt("Go on."),
        "/payload/content/0",
        "read",
        "an 'input_text' part of a 'user' message",
    );
    with(call("c1"), "/payload", "read", "a 'function_call' item");
    with(stopped, "/payload", "read", "a 'turn_aborted' event");
    with(compacted, "/payload", "read", "a 'compacted' record");
    let mut beside = event(json!({"type": "token_count"}));
    beside["metadata"] = json!({});
    assert_eq!(
        says(beside),
        is(
            "silent",
            &["unknown field 'metadata' of an 'event_msg' record"]
        )
    );
}

#[test]
fn a_field_ai_does_not_know_is_passed_over_where_codex_keeps_its_books() {
    let mut first = meta("0.177.3");
    first["payload"]["a_new_account_field"] = true.into();
    let mut labelled = prompt("Go on.");
    labelled["metadata"] = json!({"a_new_counter": 3});
    labelled["payload"]["internal_chat_message_metadata_passthrough"]["a_new_flag"] = true.into();
    labelled["payload"]["internal_chat_message_metadata_passthrough"]["content_item_metadata"][0]
        ["provenance"]["a_new_detail"] = true.into();
    let text = numbered(&[
        first,
        json!({"type": "turn_context", "payload": {"cwd": "/work/app", "a_new_setting": 1}}),
        event(json!({"type": "item_completed", "a_new_time": 1,
                     "item": {"type": "AgentMessage", "a_new_part": []}})),
        event(json!({"type": "task_started", "a_new_field": 1})),
        labelled,
    ]);
    let entries = found(text.as_bytes());
    assert_eq!(
        entries.iter().map(told).collect::<Vec<_>>(),
        ["silent", "silent", "silent", "silent", "read"]
    );
    for entry in entries {
        assert_eq!(entry.unknown, [""; 0]);
    }
}

#[test]
fn a_subagents_file_tells_its_own_records_from_the_copies_of_its_senders() {
    let belongs = |records: &[Value]| -> Vec<Belongs> {
        let text = numbered(records);
        let entries = found(text.as_bytes());
        entries.into_iter().map(|e| e.belongs).collect()
    };
    let own = || Belongs::Subagent(Some(SESSION.into()));
    let copy = || Belongs::Copy(Some("s-parent".into()));
    let (copied, sender) = (prompt("Copied."), meta("0.163.0"));
    assert_eq!(
        belongs(&[subagents(Some(3)), sender, copied, prompt("Own.")]),
        [own(), copy(), copy(), own()],
        "the first record is the subagent's own"
    );
    assert_eq!(
        belongs(&[subagents(None), prompt("Own.")]),
        [own(), own()],
        "one given no copy"
    );
    assert_eq!(
        belongs(&[meta("0.177.3"), prompt("Go on.")]),
        [Belongs::Main, Belongs::Main]
    );
}

/// Before 0.165 Codex wrote no source beside a part of a message, and before 0.154 no kind either. The
/// end of a turn is Codex's own record of it, and not the model's last reply, which a Stop hook can
/// have go on.
#[test]
fn a_turn_of_an_older_codex_has_a_beginning_and_an_end_and_a_thread_takes_none() {
    let of_kinds = |kinds: &[&str]| {
        let text = |_: &&str| json!({"type": "input_text", "text": "Go on."});
        item(json!({
            "type": "message", "role": "user",
            "content": kinds.iter().map(text).collect::<Vec<_>>(),
            "internal_chat_message_metadata_passthrough": {"content_item_kinds": kinds},
        }))
    };
    let records = [
        event(json!({"type": "task_started", "turn_id": "t1"})),
        of_kinds(&["agents_md.instructions", "environments.environment_context"]),
        of_kinds(&["user.text"]),
        answer("Done.", Some("final_answer")),
        answer("And now it is.", Some("final_answer")),
        event(json!({"type": "task_complete", "turn_id": "t1"})),
    ];
    let of = |version: &str| numbered(&[&[meta(version)], &records[..]].concat());
    let entries = found(of("0.163.0").as_bytes());
    assert_eq!(
        entries.iter().map(told).collect::<Vec<_>>(),
        [
            "silent",
            "silent",
            "b0 unknown, b1 unknown",
            "read",
            "read!",
            "read!",
            "silent"
        ]
    );
    let at = |is: fn(&Entry) -> bool| entries.iter().position(is);
    assert_eq!((at(Entry::opens), at(Entry::ends_turn)), (Some(3), Some(6)));
    assert_eq!(entries[6].turn_end, Some(TurnEnd::Over));

    // A stopped turn has another record of its end. It says so, and who stopped it if the user did.
    for (reason, what) in [
        ("interrupted", "read"),
        ("replaced", "silent"),
        ("budget_limited", "silent"),
        ("bored", "unknown"),
    ] {
        let stopped = event(json!({"type": "turn_aborted", "turn_id": "t1", "reason": reason}));
        let text = rollout(&[stopped]);
        let end = &found(text.as_bytes())[1];
        assert_eq!(
            (told(end).as_str(), end.turn_end),
            (what, Some(TurnEnd::Stopped))
        );
        let by_the_user = (end.read()).any(|(_, k, _)| *k == Kind::Marker(Marker::Interrupt));
        assert_eq!(by_the_user, reason == "interrupted");
    }

    // A thread refuses such a file by its version, and a part that only its kind tells of.
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("rollout.jsonl");
    for (version, why) in [
        ("0.163.0", "Codex 0.163.0 started it"),
        ("0.177.3", "part 1 of a user message has no source label"),
    ] {
        fs::write(&path, of(version)).unwrap();
        let e = super::super::Codex.items(SESSION, &path).unwrap_err();
        assert!(e.to_string().contains(why), "{e}");
    }
}

/// Every fixture, and a file an older Codex wrote, of a subagent, with records, parts and lines ai
/// does not know and with a last line that is still being written.
#[test]
fn a_read_from_any_line_on_gives_what_a_read_of_the_whole_file_gives() {
    let dir = tempfile::TempDir::new().unwrap();
    let odd = dir.path().join("odd.jsonl");
    let text = numbered(&[
        subagents(Some(3)),
        prompt("Copied."),
        json!({"type": "mystery", "payload": {}}),
        item(json!({"type": "message", "role": "user",
                    "content": [{"type": "input_text", "text": "No label."}]})),
        call("c1"),
        output("c1"),
        answer("Done.", Some("final_answer")),
    ]);
    fs::write(
        &odd,
        format!("{text}not json\n\n[1]\n{{\"type\":\"event_msg\""),
    )
    .unwrap();
    for file in fs::read_dir(fixture("")).unwrap() {
        let path = file.unwrap().path();
        let entries = reads_on(Harness::Codex, &path);
        // What a thread takes of the file is what its entries say.
        let Ok(items) = super::super::Codex.items(SESSION, &path) else {
            continue;
        };
        let read = entries.iter().flat_map(Entry::read);
        let said: Vec<(Kind, bool)> = (read.zip(&items))
            .map(|((_, kind, is_final), item)| match (kind, &item.kind) {
                // The search that an output answers is not on its line.
                (Kind::ToolResult { id, .. }, taken) if id.is_empty() => (taken.clone(), is_final),
                _ => (kind.clone(), is_final),
            })
            .collect();
        let taken: Vec<(Kind, bool)> = items.into_iter().map(|i| (i.kind, i.ends_turn)).collect();
        assert_eq!(said, taken, "{}", path.display());
    }
    let told: Vec<String> = reads_on(Harness::Codex, &odd).iter().map(told).collect();
    assert_eq!(
        told,
        [
            "silent",
            "read",
            "unknown",
            "b0 unknown",
            "read",
            "read",
            "read!",
            "unknown",
            "silent",
            "unknown",
        ],
        "a file no thread takes"
    );
}

/// Reads every rollout file of the Codex home that the variable `AI_TEST_CODEX_HOME` names, in
/// its `sessions` and `archived_sessions` folders. It prints how many a thread takes, how many it
/// refuses, and, by the version of Codex that started the session, how many entries are read,
/// silent and unknown. It reads no folder it is not given: without the variable, or in a home with
/// no session, it fails and says so.
///
/// It fails when a file does not read, and when a file a thread takes holds something ai does not
/// know, as after a Codex update, which it names with how often it is there. It prints names and
/// counts: no text of a session, no id and no path.
#[test]
#[ignore = "reads the Codex home that AI_TEST_CODEX_HOME names"]
fn the_testers_own_sessions_read() {
    const HOME: &str = "AI_TEST_CODEX_HOME";
    let Some(home) = std::env::var_os(HOME).map(PathBuf::from) else {
        panic!("Set {HOME} to the Codex home whose sessions this test reads, such as ~/.codex.");
    };
    let mut files = super::super::below(&home.join("sessions"), 3);
    files.extend(super::super::below(&home.join("archived_sessions"), 0));
    let (mut taken, mut refused) = (0, 0);
    let mut versions: BTreeMap<String, [usize; 6]> = BTreeMap::new();
    let mut new: BTreeMap<String, usize> = BTreeMap::new();
    for path in &files {
        let name = path.file_name().unwrap().to_str().unwrap();
        let Some(name) = super::super::Name::parse(name) else {
            continue;
        };
        let found = found(&fs::read(path).unwrap());
        let is_taken = super::super::Codex.items(name.session, path).is_ok();
        [&mut refused, &mut taken][usize::from(is_taken)].add_assign(1);
        let first: Value = serde_json::from_slice(&found[0].line).unwrap_or_default();
        let version = first["payload"]["cli_version"].as_str().unwrap_or("none");
        let counts = versions.entry(version.into()).or_default();
        counts[0] += 1;
        for entry in found {
            let n = match &entry.says {
                Says::Parts(_) if entry.read().next().is_some() => 1,
                Says::Nothing => 2,
                Says::Parts(_) | Says::Unknown => 3,
            };
            counts[n] += 1;
            counts[4] += usize::from(
                !matches!(entry.belongs, Belongs::Copy(_))
                    && entry
                        .read()
                        .any(|(_, kind, _)| matches!(kind, Kind::User(_))),
            );
            counts[5] +=
                usize::from(!matches!(entry.belongs, Belongs::Copy(_)) && entry.ends_turn());
            assert!(n < 3 || !entry.unknown.is_empty(), "unknown, and not noted");
            for what in entry.unknown.into_iter().filter(|_| is_taken) {
                *new.entry(what).or_default() += 1;
            }
        }
    }
    assert!(
        taken + refused > 0,
        "{} holds no Codex session: no rollout file is in its sessions or archived_sessions \
         folder. {HOME} names it.",
        home.display()
    );
    println!("A thread takes {taken} and refuses {refused}.");
    for (version, [files, read, silent, unknown, words, ends]) in versions {
        println!(
            "{version}: {files} files, {read} read, {silent} silent, {unknown} unknown; of the \
             sessions' own, {words} messages of the user and {ends} ends of a turn"
        );
    }
    assert!(new.is_empty(), "Not known: {new:?}");
}
