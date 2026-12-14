use super::*;
use crate::thread::model::{Tree, turns};

const SESSION: &str = "0199c0de-0001-7000-8000-00000000c0de";

/// The path the rollout files built in these tests are read as.
const PATH: &str = "/codex/rollout.jsonl";

/// What ends the error of something ai does not know in a file [`rollout`] builds.
const STARTED: &str = " Codex 0.177.3 started this session.";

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
            format!("{at}: ai does not know the {what}.{STARTED}")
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
        format!("{at}: a 'realtime_item' record, of a spoken conversation, which ai cannot read.")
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
        format!("{PATH}, line 2 (ordinal 1): ai does not know the provenance 'oracle'.{STARTED}")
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
        "0.177.0+build.7",
        "0.177.3",
        "0.177.1-alpha.1",
        "0.178.0-alpha.1",
        "1.0.0",
        "0.200.12+build",
    ] {
        assert_eq!(started(version), Ok(1), "{version}");
    }
    for version in [
        "0.176.9",
        "0.165.0",
        "0.0.0",
        "0.177.0-alpha.1",
        "0.177.0-rc.2+build.7",
        "0.177.0rc2",
        "nightly",
        "0.177",
        "",
    ] {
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
    let old = with(&|m| {
        m.remove("history_mode");
        m["cli_version"] = "0.150.0".into();
    });
    assert!(
        old.contains("Codex 0.150.0 started it"),
        "an old file is told as old before its history mode is: {old}"
    );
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
        answer("\n", None),
        answer("Done.", Some("final_answer")),
        event(json!({"type": "task_complete", "turn_id": "t1", "last_agent_message": "Done."})),
        event(json!({"type": "turn_started", "turn_id": "t2"})),
        event(json!({"type": "turn_complete", "turn_id": "t2"})),
    ]);
    assert_eq!(
        shape(&items),
        ["2 user", "3 text", "4 text", "5 text", "7 text", "8 text!"],
        "an answer of no text makes no item, and one of blank text does"
    );
    assert_eq!(items[4].kind, Kind::Text("\n".into()));
}

#[test]
fn the_models_reasoning_makes_no_item() {
    let summed = item(json!({
        "type": "reasoning", "id": "rs_1", "encrypted_content": "gAAAAB",
        "summary": [{"type": "summary_text", "text": "Weighing two ways to do it."}],
    }));
    let sealed = item(json!({
        "type": "reasoning", "id": "rs_2", "summary": [], "encrypted_content": "gAAAAB",
    }));
    let read = item(json!({
        "type": "reasoning", "summary": [], "encrypted_content": null,
        "content": [{"type": "reasoning_text", "text": "Step one."}],
    }));
    let items = made(&[
        prompt("Go on."),
        summed,
        sealed,
        read,
        answer("Done.", None),
    ]);
    assert_eq!(
        shape(&items),
        ["1 user", "5 text"],
        "with a summary or without"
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
        refused(&[event(
            json!({"type": "turn_aborted", "turn_id": null, "reason": "bored"})
        )]),
        format!(
            "{PATH}, line 2 (ordinal 1): ai does not know the reason of a 'turn_aborted' \
             event 'bored'.{STARTED}"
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
    let found = item(json!({"type": "tool_search_output", "call_id": null,
                            "status": "completed", "execution": "client", "tools": []}));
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
        refused(&[search("s1".into()), found.clone(), found]).contains("answers no tool search"),
        "an output answers one search"
    );
    let unnamed = item(
        json!({"type": "local_shell_call", "call_id": null, "status": "completed",
                              "action": {"type": "exec", "command": ["ls"]}}),
    );
    assert_eq!(
        refused(&[unnamed]),
        format!("{at}: a 'local_shell_call' record has neither a 'call_id' nor an 'id'.")
    );
}

/// Codex writes some fields always, as null when they have no value, and leaves others out;
/// it writes no null for one it leaves out.
#[test]
fn a_field_codex_always_writes_is_needed_and_takes_no_default() {
    let at = format!("{PATH}, line 2 (ordinal 1)");
    let why = |payload: Value| refused(&[item(payload)]);
    let lacks = |record: &str, key: &str| format!("{at}: a '{record}' record has no '{key}'.");
    let null = |record: &str, key: &str| {
        format!("{at}: the field '{key}' of a '{record}' record is null.")
    };
    let shell = json!({"type": "local_shell_call", "call_id": "c1", "status": "completed",
                       "action": {"type": "exec", "command": ["ls"]}});
    let search = json!({"type": "tool_search_call", "call_id": null, "execution": "client",
                        "arguments": {}});
    let without = |record: &Value, key: &str| {
        let mut record = record.clone();
        record.as_object_mut().unwrap().remove(key);
        record
    };
    let with = |record: &Value, key: &str, value: Value| {
        let mut record = record.clone();
        record[key] = value;
        record
    };
    assert_eq!(made(&[item(shell.clone()), item(search.clone())]).len(), 2);
    for key in ["action", "status", "call_id"] {
        assert_eq!(why(without(&shell, key)), lacks("local_shell_call", key));
    }
    assert_eq!(
        why(with(&shell, "action", Value::Null)),
        format!("{at}: the field 'action' of a 'local_shell_call' record is no JSON object.")
    );
    for key in ["arguments", "execution", "call_id"] {
        assert_eq!(why(without(&search, key)), lacks("tool_search_call", key));
    }
    assert_eq!(
        made(&[item(with(&search, "arguments", Value::Null))]).len(),
        1,
        "a search's arguments are any JSON"
    );

    let unasked = json!({"type": "function_call_output", "name": "note", "output": "x"});
    assert_eq!(made(&[item(unasked.clone())]), []);
    assert_eq!(
        why(with(&unasked, "call_id", Value::Null)),
        null("function_call_output", "call_id"),
        "an output that answers no call names none"
    );
    let said = json!({"type": "message", "role": "assistant", "content": []});
    assert_eq!(
        why(with(&said, "phase", Value::Null)),
        null("message", "phase")
    );
    assert_eq!(
        why(with(&said, "encrypted_content", Value::Null)),
        null("message", "encrypted_content")
    );
    let searched = json!({"type": "web_search_call", "id": "ws_1"});
    assert_eq!(made(&[item(searched.clone())]).len(), 1);
    assert_eq!(
        why(with(&searched, "action", Value::Null)),
        null("web_search_call", "action")
    );
    let mail = json!({"type": "agent_message", "author": "/root/a", "recipient": "/root",
                      "content": []});
    assert_eq!(
        why(without(&mail, "recipient")),
        lacks("agent_message", "recipient")
    );
    assert_eq!(
        refused(&[event(
            json!({"type": "turn_aborted", "reason": "interrupted"})
        )]),
        lacks("turn_aborted", "turn_id")
    );
    assert_eq!(
        refused(&[json!({"type": "compacted", "payload": {}})]),
        lacks("compacted", "message")
    );

    let mut first = meta("0.177.3");
    first["payload"]
        .as_object_mut()
        .unwrap()
        .remove("cli_version");
    assert_eq!(
        read_text(&numbered(&[first])).unwrap_err().to_string(),
        format!("{PATH}, line 1 (ordinal 0): a 'session_meta' record has no 'cli_version'.")
    );
    let mut flagged = answer("A summary.", None);
    flagged["metadata"] = json!({"compaction_output": "yes"});
    assert_eq!(
        refused(&[flagged]),
        format!("{at}: the 'compaction_output' of the record is neither true nor false.")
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
    assert!(with("source", json!({"subagent": "review"})).contains("it is a subagent's session"));
    assert!(with("subagent_history_start_ordinal", 4.into()).contains("a subagent's session"));
    assert!(
        with("parent_thread_id", parent.into())
            .contains(&format!("it is a subagent of session {parent}, ")),
        "a parent alone marks a subagent"
    );
    let spawned = json!({"subagent": {"thread_spawn": {"parent_thread_id": parent, "depth": 1}}});
    assert!(with("source", spawned).contains(&format!("a subagent of session {parent}, ")));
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
            "2 user", "3 call", "4 result", "7 call", "8 result", "9 text!", "12 work", "14 text!",
            "17 work", "18 work", "19 work",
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

/// `delivered.jsonl` holds each form Codex writes of a message the assistant sent the user
/// through a messaging tool: from a script, kept whole (ordinal 4), in part (6) and not at all
/// (7); and by a call of the tool itself, its output marked with the text (9) and as not kept
/// (11).
#[test]
fn a_message_the_assistant_sent_the_user_reads_as_what_it_sent() {
    let items = load("delivered.jsonl");
    assert_eq!(
        shape(&items),
        [
            "2 user",
            "3 call",
            "4 text",
            "5 result",
            "6 text",
            "7 text",
            "8 call",
            "9 result",
            "10 call",
            "11 result",
            "12 text!",
        ]
    );
    let said = |i: usize| match &items[i].kind {
        Kind::Text(text) => text.as_str(),
        other => panic!("{other:?}"),
    };
    assert_eq!(said(2), "The summary: three files changed.");
    assert_eq!(
        said(4),
        "The long report begins with the parser",
        "what Codex kept, not its note that the message is unavailable"
    );
    assert_eq!(said(5), "[unavailable]", "Codex kept none of it");
    assert_eq!(
        items[6].kind,
        Kind::ToolCall {
            id: "call_2".into(),
            name: "mcp__codex_apps.user_messaging_send_message".into(),
            input: json!({"text": "Done: the tests pass."}),
        },
        "a message the tool was called with is in the call"
    );
}

#[test]
fn a_delivered_message_marked_in_a_form_codex_does_not_write_is_refused() {
    let at = format!("{PATH}, line 2 (ordinal 1)");
    let refused_as = |record: Value, tag: &str| {
        assert_eq!(
            refused(&[record]),
            format!(
                "{at}: the metadata of a '{tag}' record marks a message delivered to the user, \
                 in a form ai does not know."
            ),
            "{tag}"
        );
    };
    let marked = |mut record: Value, mark: Value| {
        record["metadata"] = json!({"delivered_assistant_message": mark});
        record
    };
    let secret = "The words of a message.";
    refused_as(marked(answer("Sent.", None), secret.into()), "message");
    refused_as(
        marked(
            answer("Sent.", None),
            "codex:code-mode-delivery:v2:complete".into(),
        ),
        "message",
    );
    let mut flagged = answer("Sent.", None);
    flagged["metadata"] = json!({"delivered_assistant_message_incomplete": true});
    refused_as(flagged, "message");
    let whole = "codex:code-mode-delivery:v1:complete";
    refused_as(marked(prompt("Send it."), whole.into()), "message");
    refused_as(marked(call("c1"), whole.into()), "function_call");
    let unasked = item(json!({"type": "function_call_output", "name": "note", "output": "x"}));
    refused_as(marked(unasked, secret.into()), "function_call_output");
    assert_eq!(
        refused(&[marked(answer("Sent.", None), 7.into())]),
        format!("{at}: the 'delivered_assistant_message' of the record is no text.")
    );

    assert_eq!(
        refused(&[marked(answer("Sent.", None), Value::Null)]),
        format!("{at}: the 'delivered_assistant_message' of the record is no text.")
    );

    let mut plain = answer("Sent.", None);
    plain["metadata"] = json!({"delivered_assistant_message_incomplete": false});
    assert_eq!(made(&[plain])[0].kind, Kind::Text("Sent.".into()));
}

#[test]
fn a_field_ai_does_not_know_stops_the_read_where_it_could_hold_words() {
    let at = format!("{PATH}, line 2 (ordinal 1)");
    let mut top = prompt("Go on.");
    top["annotations"] = json!({});
    assert_eq!(
        refused(&[top]),
        format!(
            "{at}: ai does not know the field 'annotations' of a 'response_item' record.{STARTED}"
        )
    );
    let mut meta_on_event = event(json!({"type": "token_count"}));
    meta_on_event["metadata"] = json!({});
    assert_eq!(
        refused(&[meta_on_event]),
        format!("{at}: ai does not know the field 'metadata' of a 'event_msg' record.{STARTED}")
    );
    let mut extra = prompt("Go on.");
    extra["payload"]["attachments"] = json!([]);
    assert_eq!(
        refused(&[extra]),
        format!("{at}: ai does not know the field 'attachments' of a 'message' record.{STARTED}")
    );
    let mut part = prompt("Go on.");
    part["payload"]["content"][0]["hidden"] = "more".into();
    assert_eq!(
        refused(&[part]),
        format!(
            "{at}: ai does not know the field 'hidden' of a 'input_text' part of a 'message' \
             record.{STARTED}"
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
        "delivered.jsonl",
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

/// Reads every rollout file of the Codex home that the variable `AI_TEST_CODEX_HOME` names, in
/// its `sessions` and `archived_sessions` folders, and prints how many read, how many were
/// refused as a session ai does not read, and how many failed. It tells when a Codex update
/// wrote a record ai does not know. It reads no folder it is not given: without the variable,
/// or in a home with no session, it fails and says so.
///
/// On a failure it prints the first error, which names the file's path, with the session's id
/// in it, the line and the ordinal of a record, the version of Codex, and the tag, the field's
/// name or the tool call's id the reader stopped at. No error holds the text of a message.
#[test]
#[ignore = "reads the Codex home that AI_TEST_CODEX_HOME names"]
fn the_testers_own_sessions_read() {
    const HOME: &str = "AI_TEST_CODEX_HOME";
    let Some(home) = std::env::var_os(HOME).map(PathBuf::from) else {
        panic!("Set {HOME} to the Codex home whose sessions this test reads, such as ~/.codex.");
    };
    let mut files = super::super::below(&home.join("sessions"), 3);
    files.extend(super::super::below(&home.join("archived_sessions"), 0));
    let (mut read, mut refused, mut failed) = (0, 0, Vec::new());
    for path in &files {
        let name = path.file_name().unwrap().to_str().unwrap();
        let Some(name) = super::super::Name::parse(name) else {
            continue;
        };
        match Harness::Codex.adapter().items(name.session, path) {
            Ok(_) => read += 1,
            Err(e) if e.to_string().starts_with("Cannot read codex session") => refused += 1,
            Err(e) => failed.push(e.to_string()),
        }
    }
    assert!(
        read + refused + failed.len() > 0,
        "{} holds no Codex session: no rollout file is in its sessions or archived_sessions \
         folder. {HOME} names it.",
        home.display()
    );
    println!(
        "{read} read, {refused} refused as sessions ai does not read, {} failed",
        failed.len()
    );
    if let Some(first) = failed.first() {
        panic!("{first}");
    }
}
