use serde_json::json;

use super::*;
use crate::thread::model::{Tree, turns};

const SESSION: &str = "019d1e7c-5a00-7000-8000-00000000a1f0";

/// The path the session files built in these tests are read as.
const PATH: &str = "/pi/session.jsonl";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/pi")
        .join(name)
}

fn load(name: &str) -> Vec<Item> {
    items(SESSION, &fixture(name)).unwrap()
}

/// The header of a file of this session, of `version`.
fn header(version: u64) -> Value {
    json!({"type": "session", "version": version, "id": SESSION,
           "timestamp": "2026-12-14T10:00:00.000Z", "cwd": "/work/app"})
}

/// `entries` as a session file's text after its header, each entry given its id, `e<n>` from
/// line 2, its parent, the entry before it, and a timestamp, unless it has its own.
fn file(entries: &[Value]) -> String {
    let mut parent = Value::Null;
    let mut text = format!("{}\n", header(3));
    for (i, entry) in entries.iter().enumerate() {
        let mut entry = entry.clone();
        let fields = entry.as_object_mut().unwrap();
        fields.entry("id").or_insert(format!("e{}", i + 2).into());
        fields.entry("parentId").or_insert(parent.clone());
        let at = format!("2026-12-14T10:00:{:02}.000Z", (i + 1) % 60);
        fields.entry("timestamp").or_insert(at.into());
        parent = fields["id"].clone();
        text += &format!("{entry}\n");
    }
    text
}

fn read_text(text: &str) -> Result<Vec<Item>> {
    Ok(parse(SESSION, Path::new(PATH), text.as_bytes())?.0)
}
/// The items of a session file that holds `entries` after its header.
fn made(entries: &[Value]) -> Vec<Item> {
    read_text(&file(entries)).unwrap()
}

/// The shape of the items of a session file that holds `entries` after its header, and what the
/// read passed over, each with how often.
fn passed(entries: &[Value]) -> (Vec<String>, Vec<(String, usize)>) {
    passed_in(&file(entries))
}

fn passed_in(text: &str) -> (Vec<String>, Vec<(String, usize)>) {
    let (items, passed) = parse(SESSION, Path::new(PATH), text.as_bytes()).unwrap();
    (shape(&items), passed.0.into_iter().collect())
}

/// What a read passed over, `what` once each.
fn once(what: &[&str]) -> Vec<(String, usize)> {
    what.iter().map(|w| (w.to_string(), 1)).collect()
}

/// A `message` entry of `message`.
/// A `message` entry of `message`.
fn message(message: Value) -> Value {
    json!({"type": "message", "message": message})
}

fn prompt(text: &str) -> Value {
    message(json!({"role": "user", "content": text, "timestamp": 1}))
}

/// An assistant message of `content`, which stopped for `stop`.
fn reply(content: Value, stop: &str) -> Value {
    message(json!({
        "role": "assistant", "content": content, "api": "anthropic-messages",
        "provider": "anthropic", "model": "m", "usage": {}, "stopReason": stop, "timestamp": 1,
    }))
}

fn answer(text: &str) -> Value {
    reply(json!([{"type": "text", "text": text}]), "stop")
}

fn call(id: &str) -> Value {
    reply(
        json!([{"type": "toolCall", "id": id, "name": "bash", "arguments": {}}]),
        "toolUse",
    )
}

fn result(id: &str) -> Value {
    message(json!({
        "role": "toolResult", "toolCallId": id, "toolName": "bash",
        "content": [{"type": "text", "text": "done"}], "isError": false, "timestamp": 1,
    }))
}

/// `entry`, an item's name, without the time in it: `e2.1` for `e2@1797242401000.1`.
fn timeless(entry: &str) -> String {
    let Some((id, rest)) = entry.split_once('@') else {
        return entry.into();
    };
    let place = rest.trim_start_matches(|c: char| c.is_ascii_digit());
    format!("{id}{place}")
}

/// `entry<-parent kind` per item, the names [`timeless`], `!` after one that ends the turn. Each
/// item is of this session, and named with its time unless named by its line.
fn shape(items: &[Item]) -> Vec<String> {
    let entry = |id: &SourceId| timeless(&id.entry);
    items
        .iter()
        .map(|i| {
            assert_eq!((&*i.id.harness, &*i.id.session), ("pi", SESSION));
            let time = format!("@{}", i.ts.as_millisecond());
            let line = format!("{SESSION}:");
            let name = &i.id.entry;
            assert!(name.contains(&time) || name.starts_with(&line), "{name}");
            let kind = match &i.kind {
                Kind::User(_) => "user".to_string(),
                Kind::Work { .. } => "work".into(),
                Kind::Text(_) => "text".into(),
                Kind::ToolCall { .. } => "call".into(),
                Kind::ToolResult { .. } => "result".into(),
                Kind::Marker(m) => format!("{m:?}").split('(').next().unwrap().to_lowercase(),
            };
            let parent = i.parent.as_ref().map(entry).unwrap_or_default();
            let end = if i.ends_turn { "!" } else { "" };
            format!("{}<-{parent} {kind}{end}", entry(&i.id))
        })
        .collect()
}

/// Per turn on the newest branch: its first item, then the entries of each step, [`timeless`].
fn steps(items: Vec<Item>) -> Vec<Vec<Vec<String>>> {
    let tree = Tree::new(items);
    let path = tree.path(*tree.tips().last().unwrap());
    let entries = |r: std::ops::Range<usize>| -> Vec<String> {
        path[r].iter().map(|i| timeless(&i.id.entry)).collect()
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
fn a_plain_session_reads_as_its_words_and_tool_calls() {
    let items = load("plain.jsonl");
    assert_eq!(
        shape(&items),
        [
            "b0000001<- user",
            "a0000001.1<-b0000001 text!",
            "b0000002<-a0000001.1 user",
            "a0000002<-b0000002 text",
            "a0000002.1<-a0000002 call",
            "e0000001<-a0000002.1 result",
            "a0000003<-e0000001 text!",
        ],
        "the settings, the system prompt, ai's view and the session's name make no item"
    );
    assert_eq!(items[0].kind, Kind::User("Add a changelog entry.".into()));
    assert_eq!(
        items[1].kind,
        Kind::Text("Added it under Unreleased.".into())
    );
    assert_eq!(items[2].kind, Kind::User("Now tag the release.".into()));
    assert_eq!(
        items[4].kind,
        Kind::ToolCall {
            id: "toolu_01tag".into(),
            name: "bash".into(),
            input: json!({"command": "git tag v1.2.0"}),
        }
    );
    assert_eq!(
        items[0].ts,
        "2026-12-14T10:00:01.100Z".parse::<Timestamp>().unwrap(),
        "the entry's time, not the message's"
    );
    assert_eq!(
        steps(items),
        [
            vec![vec!["b0000001"], vec!["a0000001.1"]],
            vec![
                vec!["b0000002"],
                vec!["a0000002", "a0000002.1", "e0000001"],
                vec!["a0000003"]
            ],
        ]
    );
}

/// Pi's ids differ only within a file, and the thread knows an item by its entry's name alone.
#[test]
fn an_entry_is_named_by_its_id_and_its_time() {
    let mut half = answer("Yes.");
    half["timestamp"] = "2026-12-14T10:00:02.345Z".into();
    half["message"]["stopReason"] = "aborted".into();
    let items = made(&[prompt("Go."), half]);
    let names: Vec<(&str, Option<&str>)> = items
        .iter()
        .map(|i| (&*i.id.entry, i.parent.as_ref().map(|p| &*p.entry)))
        .collect();
    assert_eq!(
        names,
        [
            ("e2@1797242401000", None),
            ("e3@1797242402345", Some("e2@1797242401000")),
            ("e3@1797242402345.1", Some("e3@1797242402345")),
        ],
        "an item after its entry's first has its place after the time"
    );
}

#[test]
fn tool_calls_and_their_results_read_in_file_order() {
    let items = load("tools.jsonl");
    assert_eq!(
        shape(&items),
        [
            "b0000001<- user",
            "a0000001<-b0000001 text",
            "a0000001.1<-a0000001 call",
            "a0000001.2<-a0000001.1 call",
            "e0000001<-a0000001.2 result",
            "e0000002<-e0000001 result",
            "a0000002.1<-e0000002 call",
            "a0000002.2<-a0000002.1 call",
            "e0000003<-a0000002.2 result",
            "e0000004<-e0000003 result",
            "a0000003<-e0000004 text!",
        ]
    );
    assert_eq!(
        items[0].kind,
        Kind::User("Why does the build fail?\n[image]".into())
    );
    assert_eq!(
        items[5].kind,
        Kind::ToolResult {
            id: "call_build".into(),
            output: "error[E0308]: mismatched types".into(),
            is_error: true,
        }
    );
    let Kind::ToolCall { name, .. } = &items[6].kind else {
        panic!("{:?}", items[6].kind)
    };
    assert_eq!(
        name, "browser.screenshot",
        "a call's namespace before its name"
    );
    assert_eq!(
        items[7].kind,
        Kind::ToolCall {
            id: "call_bad".into(),
            name: "edit".into(),
            input: Value::String(r#"Arguments are no JSON object: {"path": src/config.rs"#.into()),
        },
        "arguments that were no JSON object read as what the model sent"
    );
    assert_eq!(
        items[8].kind,
        Kind::ToolResult {
            id: "call_shot".into(),
            output: "Saved.\n[image]".into(),
            is_error: false,
        }
    );
    assert_eq!(
        steps(items),
        [[
            vec!["b0000001"],
            vec![
                "a0000001",
                "a0000001.1",
                "a0000001.2",
                "e0000001",
                "e0000002",
                "a0000002.1",
                "a0000002.2",
                "e0000003",
                "e0000004"
            ],
            vec!["a0000003"],
        ]]
    );
}

#[test]
fn a_branch_is_kept_and_the_newest_tip_is_the_sessions_branch() {
    let items = load("tree.jsonl");
    assert_eq!(
        shape(&items),
        [
            "b0000001<- user",
            "a0000001<-b0000001 text!",
            "b0000002<-a0000001 user",
            "a0000002<-b0000002 text!",
            "b0000003<-a0000001 user",
            "a0000003<-b0000003 text!",
        ],
        "the label and Pi's summary of the branch left make nothing"
    );
    let tree = Tree::new(items);
    let entry = |i: &Item| timeless(&i.id.entry);
    let tips: Vec<String> = tree
        .tips()
        .iter()
        .map(|&t| entry(&tree.items()[t]))
        .collect();
    assert_eq!(tips, ["a0000002", "a0000003"]);
    let path: Vec<String> = tree.path(5).into_iter().map(entry).collect();
    assert_eq!(path, ["b0000001", "a0000001", "b0000003", "a0000003"]);
}

#[test]
fn going_back_before_the_first_message_starts_another_root() {
    let items = made(&[
        prompt("Rename it."),
        answer("Renamed."),
        json!({"type": "message", "id": "e9", "parentId": null,
               "message": {"role": "user", "content": "Rename it, carefully.", "timestamp": 1}}),
        answer("Renamed, carefully."),
        json!({"type": "branch_summary", "parentId": null, "fromId": "e5", "summary": "x"}),
        prompt("Again."),
    ]);
    assert_eq!(
        shape(&items),
        [
            "e2<- user",
            "e3<-e2 text!",
            "e9<- user",
            "e5<-e9 text!",
            "e7<- user",
        ]
    );
    let tree = Tree::new(items);
    assert_eq!(tree.tips(), [1, 3, 4]);
}

#[test]
fn a_compaction_is_marked_and_the_conversation_reads_on() {
    let items = load("compaction.jsonl");
    assert_eq!(
        shape(&items),
        [
            "b0000001<- user",
            "a0000001<-b0000001 call",
            "e0000001<-a0000001 result",
            "a0000002<-e0000001 text!",
            "cc000001<-a0000002 compaction",
            "cc000001.1<-cc000001 summary",
            "b0000002<-cc000001.1 user",
            "a0000003<-b0000002 text!",
        ]
    );
    assert_eq!(
        steps(items),
        [
            vec![
                vec!["b0000001"],
                vec!["a0000001", "e0000001"],
                vec!["a0000002", "cc000001", "cc000001.1"]
            ],
            vec![vec!["b0000002"], vec!["a0000003"]],
        ]
    );
}

/// `migrated.jsonl` holds what a file older Pi versions wrote, or the migration from version 1
/// rewrote, can hold: a prompt's attachments beside its content, a document's text block,
/// the tools a result added, a compaction with no first kept entry, a subagent's report with no
/// `display`, and content that is missing or null.
#[test]
fn a_file_older_pis_or_a_migration_wrote_reads() {
    let items = load("migrated.jsonl");
    assert_eq!(
        shape(&items),
        [
            "b0000001<- user",
            "a0000001<-b0000001 call",
            "e0000001<-a0000001 result",
            "a0000002<-e0000001 call",
            "e0000002<-a0000002 result",
            "a0000003<-e0000002 failed",
            "cc000001<-a0000003 compaction",
            "cc000001.1<-cc000001 summary",
            "c0000001<-cc000001.1 work",
            "a0000004<-c0000001 text!",
        ],
        "a prompt with no content makes no item"
    );
    assert_eq!(
        items[0].kind,
        Kind::User("Check the spec against the code.\nParsing: inputs are UTF-8.".into()),
        "the attachment's text is in the content"
    );
    assert_eq!(
        items[4].kind,
        Kind::ToolResult {
            id: "call_grep".into(),
            output: String::new(),
            is_error: false,
        }
    );
}

#[test]
fn entries_that_carry_nothing_for_the_thread_make_no_item() {
    let items = load("passed-over.jsonl");
    assert_eq!(
        shape(&items),
        [
            "b0000001<- user",
            "a0000001<-b0000001 text!",
            "b0000002<-a0000001 user",
            "a0000002<-b0000002 text!",
        ],
        "an item hangs on the nearest item above its entry"
    );
}

#[test]
fn the_users_words_are_what_they_typed_or_ran() {
    let items = load("words.jsonl");
    assert_eq!(
        shape(&items),
        [
            "b0000001<- user",
            "a0000001<-b0000001 text!",
            "f0000001<-a0000001 user",
            "f0000002<-f0000001 user",
            "b0000002<-f0000002 user",
            "a0000002<-b0000002 text",
            "a0000002.1<-a0000002 interrupt",
            "c0000001<-a0000002.1 work",
            "a0000003<-c0000001 text!",
        ]
    );
    let words: Vec<&Kind> = items.iter().map(|i| &i.kind).collect();
    assert_eq!(*words[0], Kind::User("/skill:deslop README.md".into()));
    assert_eq!(*words[2], Kind::User("!git status --short".into()));
    assert_eq!(*words[3], Kind::User("!!cat .env".into()));
    assert_eq!(*words[4], Kind::User("/skill:review\n[image]".into()));
    assert_eq!(
        *words[7],
        Kind::Work {
            from: "subagent".into(),
            text: "Found three call sites of parse.".into()
        }
    );
    let skill = |s: &str| super::skill(s);
    assert_eq!(
        skill("<skill name=\"a\" location=\"/b\">\n\n</skill>"),
        Some("/skill:a".into())
    );
    assert_eq!(
        skill("Use <skill name=\"a\" location=\"/b\">\nx\n</skill>"),
        None
    );
    assert_eq!(
        skill("<skill name=\"a\" location=\"/b\">\nx\n</skill> and more"),
        None
    );
}

#[test]
fn a_message_of_nothing_makes_no_item() {
    let items = made(&[
        prompt(""),
        reply(
            json!([{"type": "thinking", "thinking": "Hm."}, {"type": "text", "text": " \n"}]),
            "stop",
        ),
        reply(json!([]), "length"),
        prompt("Go on."),
    ]);
    assert_eq!(shape(&items), ["e5<- user"]);
}

#[test]
fn a_prompt_of_an_image_alone_reads_as_the_image() {
    let items = made(
        &[message(json!({"role": "user", "timestamp": 1, "content": [
            {"type": "text", "text": ""},
            {"type": "image", "data": "iVBORw0K", "mimeType": "image/png"},
        ]}))],
    );
    assert_eq!(items[0].kind, Kind::User("[image]".into()));
}

#[test]
fn a_failed_run_is_marked_with_its_error() {
    let mut failed = reply(json!([{"type": "text", "text": "Reading."}]), "error");
    failed["message"]["errorMessage"] = "429 rate_limit_error".into();
    let items = made(&[prompt("Go."), failed, reply(json!([]), "error")]);
    assert_eq!(
        shape(&items),
        [
            "e2<- user",
            "e3<-e2 text",
            "e3.1<-e3 failed",
            "e4<-e3.1 failed"
        ]
    );
    assert_eq!(
        items[2].kind,
        Kind::Marker(Marker::Failed("429 rate_limit_error".into()))
    );
    assert_eq!(
        items[3].kind,
        Kind::Marker(Marker::Failed(String::new())),
        "an error Pi recorded no message of"
    );
}

#[test]
fn only_a_model_that_stopped_of_itself_ends_the_turn() {
    for (stop, ends) in [
        ("stop", true),
        ("length", false),
        ("toolUse", false),
        ("error", false),
        ("deferred", false),
        ("pending", false),
    ] {
        let items = made(&[
            prompt("Go."),
            reply(json!([{"type": "text", "text": "Yes."}]), stop),
        ]);
        assert_eq!(items[1].ends_turn, ends, "{stop}");
    }
    let items = made(&[
        prompt("Go."),
        reply(json!([{"type": "text", "text": "Yes."}]), "aborted"),
    ]);
    assert_eq!(
        shape(&items),
        ["e2<- user", "e3<-e2 text", "e3.1<-e3 interrupt"]
    );
}

/// What ai does not know is passed over: an entry whole, a content block alone, and of a field or
/// a stop reason nothing but itself. The items after it hang on those before it.
#[test]
fn what_ai_does_not_know_is_passed_over_and_the_rest_reads_on() {
    let (items, over) = passed(&[
        prompt("Go."),
        json!({"type": "bookmark", "words": "x"}),
        message(json!({"role": "observer", "content": "x", "timestamp": 1})),
        message(json!({"role": "user", "timestamp": 1, "content": [
            {"type": "file", "data": "x"}, {"type": "text", "text": "Look."},
        ]})),
        reply(
            json!([{"type": "text", "text": "Yes."}, {"type": "audio"},
                   {"type": "toolCall", "id": "c1", "name": "bash", "arguments": {}}]),
            "refused",
        ),
        message(
            json!({"role": "toolResult", "toolCallId": "c1", "toolName": "bash",
                       "content": [{"type": "video"}, {"type": "text", "text": "done"}],
                       "isError": false, "timestamp": 1}),
        ),
        json!({"words": "x"}),
        answer("Done."),
    ]);
    assert_eq!(
        items,
        [
            "e2<- user",
            "e5<-e2 user",
            "e6<-e5 text",
            "e6.2<-e6 call",
            "e7<-e6.2 result",
            "e9<-e7 text!",
        ],
        "an item keeps its place in its entry, so it is named the same once ai knows the rest"
    );
    assert_eq!(
        over,
        once(&[
            "an entry of no type",
            "unknown content type 'audio' of an 'assistant' message",
            "unknown content type 'file' of a 'user' message",
            "unknown content type 'video' of a 'toolResult' message",
            "unknown entry type 'bookmark'",
            "unknown role 'observer'",
            "unknown stop reason 'refused'",
        ])
    );
}

#[test]
fn a_field_ai_does_not_know_is_noted_and_its_entry_reads() {
    let with = |mut entry: Value, pointer: &str| {
        entry.pointer_mut(pointer).unwrap()["said"] = "?".into();
        passed(&[entry])
    };
    let bash = json!({"role": "bashExecution", "command": "ls", "output": "", "cancelled": false,
                      "truncated": false, "timestamp": 1});
    let compaction = json!({"type": "compaction", "summary": "s", "tokensBefore": 1});
    let report = json!({"type": "custom_message", "customType": "subagent-notify", "content": "x"});
    for (entry, pointer, first, of) in [
        (prompt("Go."), "", "user", "a 'message' entry"),
        (prompt("Go."), "/message", "user", "a 'user' message"),
        (
            answer("Yes."),
            "/message",
            "text!",
            "an 'assistant' message",
        ),
        (
            answer("Yes."),
            "/message/content/0",
            "text!",
            "a 'text' block of an 'assistant' message",
        ),
        (
            call("c1"),
            "/message/content/0",
            "call",
            "a 'toolCall' block of an 'assistant' message",
        ),
        (
            message(bash),
            "/message",
            "user",
            "a 'bashExecution' message",
        ),
        (compaction, "", "compaction", "a 'compaction' entry"),
        (report, "", "work", "a 'custom_message' entry"),
    ] {
        let (items, over) = with(entry, pointer);
        assert_eq!(items[0], format!("e2<- {first}"));
        assert_eq!(over, once(&[&format!("unknown field 'said' of {of}")]));
    }
    // Where nothing is read, a field ai does not know is not looked for.
    let nothing = passed(&[
        json!({"type": "label", "targetId": "x", "label": "y", "colour": "red"}),
        json!({"type": "branch_summary", "said": "x"}),
        json!({"type": "custom", "customType": "x", "data": {"at": "all"}, "more": true}),
        json!({"type": "custom_message", "customType": "ai.view", "content": 7, "extra": 1}),
        message(json!({"role": "custom", "customType": "hook", "content": {}, "x": 1})),
        message(json!({"role": "system", "content": "", "newField": 1})),
        reply(
            json!([{"type": "thinking", "thinking": "Hm.", "newField": 1}]),
            "stop",
        ),
    ]);
    assert_eq!(nothing, (Vec::new(), Vec::new()));
}

/// A field Pi always writes that is missing, or holds what Pi does not write there, is noted, and
/// what the rest of its entry says is read.
#[test]
fn an_entry_that_lacks_a_field_reads_as_far_as_it_goes() {
    let without = |mut entry: Value, pointer: &str, key: &str| {
        let fields = entry.pointer_mut(pointer).unwrap().as_object_mut().unwrap();
        fields.remove(key).unwrap();
        entry
    };
    for (entry, pointer, key, first, of) in [
        (
            prompt("Go."),
            "/message",
            "timestamp",
            "user",
            "a 'user' message",
        ),
        (
            answer("Yes."),
            "/message",
            "usage",
            "text!",
            "an 'assistant' message",
        ),
        (
            answer("Yes."),
            "/message",
            "stopReason",
            "text",
            "an 'assistant' message",
        ),
        (
            call("c1"),
            "/message/content/0",
            "arguments",
            "call",
            "a 'toolCall' block of an 'assistant' message",
        ),
        (
            call("c1"),
            "/message/content/0",
            "id",
            "call",
            "a 'toolCall' block of an 'assistant' message",
        ),
        (
            json!({"type": "compaction", "summary": "s", "tokensBefore": 1}),
            "",
            "tokensBefore",
            "compaction",
            "a 'compaction' entry",
        ),
    ] {
        let (items, over) = passed(&[without(entry, pointer, key)]);
        assert_eq!(items[0], format!("e2<- {first}"));
        assert_eq!(over, once(&[&format!("no field '{key}' in {of}")]));
    }
    for (entry, pointer, key, of) in [
        (prompt("Go."), "/message", "role", "a message"),
        (prompt("Go."), "", "message", "a 'message' entry"),
        (
            call("c1"),
            "/message/content/0",
            "name",
            "a 'toolCall' block of an 'assistant' message",
        ),
        (
            json!({"type": "custom_message", "customType": "x"}),
            "",
            "customType",
            "a 'custom_message' entry",
        ),
    ] {
        let (items, over) = passed(&[without(entry, pointer, key)]);
        assert!(items.is_empty(), "{items:?}");
        assert_eq!(over, once(&[&format!("no field '{key}' in {of}")]));
    }

    let mut odd = answer("Yes.");
    odd["message"]["content"] = "Yes, as a text.".into();
    odd["message"]["stopReason"] = 7.into();
    let (items, over) = passed(&[
        message(json!({"role": "user", "content": {"x": 1}, "timestamp": 1})),
        message(
            json!({"role": "user", "content": [7, {"type": "text", "text": 7}],
                       "timestamp": 1}),
        ),
        json!({"type": "message", "message": 7}),
        odd,
    ]);
    assert_eq!(items, ["e5<- text"]);
    assert_eq!(
        over,
        once(&[
            "a content block of a 'user' message that is no object",
            "field 'content' of a 'user' message is an object",
            "field 'message' of a 'message' entry is a number",
            "field 'stopReason' of an 'assistant' message is a number",
            "field 'text' of a 'text' block of a 'user' message is a number",
        ])
    );
}

#[test]
fn a_result_of_no_call_ai_read_is_read() {
    let (items, over) = passed(&[prompt("Go."), result("c1")]);
    assert_eq!(items, ["e2<- user", "e3<-e2 result"]);
    assert_eq!(over, once(&["a result of no tool call before it"]));
    let answered = passed(&[call("c1"), result("c1")]);
    let shape = ["e2<- call", "e3<-e2 result"].map(String::from).to_vec();
    assert_eq!(answered, (shape, Vec::new()));
}

/// An entry whose parent is not in the file before it hangs where the entry before it does, so
/// what the session said earlier stays on its branch.
#[test]
fn an_entry_whose_parent_is_not_found_hangs_where_the_one_before_it_does() {
    let header = header(3);
    let text = |entries: &[&str]| format!("{header}\n{}\n", entries.join("\n"));
    let say = |id: &str, parent: &str| {
        format!(
            r#"{{"type":"message",{id}{parent}"timestamp":"2026-12-14T10:00:01Z","message":{{"role":"user","content":"Go.","timestamp":1}}}}"#
        )
    };
    let e2 = say(r#""id":"e2","#, r#""parentId":null,"#);
    let label = r#"{"type":"label","id":"e3","parentId":"e2","timestamp":"2026-12-14T10:00:01Z"}"#;
    for (parent, over) in [
        (
            r#""parentId":"gone","#,
            "a parent that is no entry before its child",
        ),
        (
            r#""parentId":"e4","#,
            "a parent that is no entry before its child",
        ),
        (
            r#""parentId":7,"#,
            "a parent that is no entry before its child",
        ),
        ("", "no field 'parentId' in a 'message' entry"),
    ] {
        let e4 = say(r#""id":"e4","#, parent);
        let e5 = say(r#""id":"e5","#, r#""parentId":"e4","#);
        assert_eq!(
            passed_in(&text(&[&e2, label, &e4, &e5])),
            (
                ["e2<- user", "e4<-e2 user", "e5<-e4 user"]
                    .map(String::from)
                    .to_vec(),
                once(&[over])
            )
        );
    }

    // An entry with no id of its own is named by its line, and is the parent of no other.
    let nameless = say("", r#""parentId":"e2","#);
    let after = say(r#""id":"e5","#, r#""parentId":"lost","#);
    assert_eq!(
        passed_in(&text(&[&e2, &nameless, &after])),
        (
            vec![
                "e2<- user".into(),
                format!("{SESSION}:3<-e2 user"),
                format!("e5<-{SESSION}:3 user")
            ],
            once(&[
                "a parent that is no entry before its child",
                "no field 'id' in a 'message' entry"
            ])
        )
    );
    // Of two entries of one id, an entry after them follows the second, as in Pi.
    let again = say(r#""id":"e2","#, r#""parentId":"e2","#);
    let after = say(r#""id":"e5","#, r#""parentId":"e2","#);
    assert_eq!(
        passed_in(&text(&[&e2, &again, &after])),
        (
            vec![
                "e2<- user".into(),
                format!("{SESSION}:3<-e2 user"),
                format!("e5<-{SESSION}:3 user")
            ],
            once(&["an id an entry before it has"])
        )
    );
}

#[test]
fn an_entry_of_no_time_has_that_of_the_entry_before_it() {
    let mut late = prompt("Second.");
    late["timestamp"] = "today".into();
    let text = file(&[prompt("First."), late]);
    let items = read_text(&text).unwrap();
    assert_eq!(items[1].ts, items[0].ts);
    assert_eq!(
        passed_in(&text),
        (
            vec!["e2<- user".into(), format!("{SESSION}:3<-e2 user")],
            once(&["field 'timestamp' of a 'message' entry is no time"])
        ),
        "it is named by its line"
    );
}

#[test]
fn a_line_that_is_json_and_no_entry_is_passed_over() {
    let text = file(&[prompt("Go."), answer("Gone.")]);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let head = format!("{}\n", header(3));
    let text = [lines[0], lines[1], "7\n", &head, lines[2]].concat();
    assert_eq!(
        passed_in(&text),
        (
            vec!["e2<- user".into(), "e3<-e2 text!".into()],
            once(&["a header after the first line", "a line that is no entry"])
        )
    );
}

/// The header says whose session the file is of. A file a newer Pi wrote reads as far as ai knows
/// it; one older than version 3 does not, as Pi gives its entries other ids when it opens it.
#[test]
fn the_header_says_whose_file_it_is() {
    let text = file(&[prompt("Go.")]);
    let body: String = text.split_inclusive('\n').skip(1).collect();
    let with = |header: Value| read_text(&format!("{header}\n{body}"));
    assert_eq!(shape(&with(header(3)).unwrap()), ["e2<- user"]);

    let mut other = header(3);
    other["id"] = "p-2".into();
    assert_eq!(
        with(other).unwrap_err().to_string(),
        format!("{PATH} belongs to pi session p-2, not {SESSION}.")
    );
    let mut v1 = header(3);
    v1.as_object_mut().unwrap().remove("version");
    for (header, version) in [(header(2), 2), (v1, 1)] {
        assert_eq!(
            with(header).unwrap_err().to_string(),
            format!(
                "Cannot read pi session {SESSION}: its file is of version {version}, which Pi \
                 rewrites into version 3 when it opens the session, and ai reads no version \
                 before 3. Open the session in Pi once, then read it again: {PATH}."
            )
        );
    }
    let mut odd = header(3);
    odd["version"] = "three".into();
    let mut bare = header(3);
    bare.as_object_mut().unwrap().remove("cwd");
    bare.as_object_mut().unwrap().remove("timestamp");
    for (header, over) in [
        (header(4), &["unknown file version 4"][..]),
        (odd, &["field 'version' of the header is a text"]),
        (
            bare,
            &[
                "no field 'cwd' in the header",
                "no field 'timestamp' in the header",
            ],
        ),
    ] {
        assert_eq!(
            passed_in(&format!("{header}\n{body}")),
            (vec!["e2<- user".into()], once(over))
        );
    }
    for first in [
        prompt("Go.").to_string(),
        r#"{"type":"session"}"#.into(),
        r#"{"type":"sess"#.into(),
    ] {
        assert_eq!(
            read_text(&format!("{first}\n{body}"))
                .unwrap_err()
                .to_string(),
            format!(
                "{PATH} is no Pi session file: its first line is no 'session' entry with an id."
            )
        );
    }
}

#[test]
fn a_subagents_report_of_nothing_makes_no_item() {
    let report = |content: Value| json!({"type": "custom_message", "customType": "subagent-notify", "content": content});
    let items = made(&[
        report(" \n".into()),
        report(Value::Null),
        report(json!([])),
        prompt("Go on."),
    ]);
    assert_eq!(shape(&items), ["e5<- user"]);
}

#[test]
fn a_forks_file_reads_as_its_own_with_the_entries_it_copied() {
    let text = file(&[prompt("Go."), answer("Gone.")]);
    let mut lines: Vec<String> = text.lines().map(String::from).collect();
    let mut fork = header(3);
    fork["parentSession"] = "/h/.pi/agent/sessions/--work-app--/x.jsonl".into();
    lines[0] = fork.to_string();
    let items = read_text(&(lines.join("\n") + "\n")).unwrap();
    assert_eq!(shape(&items), ["e2<- user", "e3<-e2 text!"]);
}

#[test]
fn a_file_cut_at_any_byte_reads_to_the_first_of_its_items() {
    let mut files: Vec<(&str, Vec<u8>)> = [
        "plain.jsonl",
        "tools.jsonl",
        "tree.jsonl",
        "leaf.jsonl",
        "compaction.jsonl",
        "passed-over.jsonl",
        "words.jsonl",
        "migrated.jsonl",
    ]
    .map(|name| (name, fs::read(fixture(name)).unwrap()))
    .into();
    for (name, bytes) in &files {
        let (_, passed) = parse(SESSION, Path::new(PATH), bytes).unwrap();
        assert_eq!(passed, Passed::default(), "{name} holds nothing unknown");
    }
    let mut orphan = prompt("Second.");
    orphan["parentId"] = "e9".into();
    let unknown = file(&[
        prompt("First."),
        json!({"type": "bookmark"}),
        orphan,
        reply(
            json!([{"type": "audio"}, {"type": "text", "text": "Yes."}]),
            "x",
        ),
        json!({"type": "label", "id": "e2"}),
        prompt("Third."),
    ]);
    files.push(("a file with what ai does not know", unknown.into()));
    for (name, bytes) in files {
        let read = |bytes: &[u8]| parse(SESSION, Path::new(PATH), bytes).unwrap().0;
        let all = read(&bytes);
        let mut seen = 0;
        for cut in 0..=bytes.len() {
            let part = read(&bytes[..cut]);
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
fn a_line_pi_was_killed_in_is_passed_over() {
    let text = file(&[prompt("First."), answer("Yes."), prompt("Second.")]);
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    // Pi was killed while it wrote the answer, then opened the session again: it ended the torn
    // line and went on from the prompt before it.
    let torn = &lines[2][..lines[2].len() / 2];
    let again = lines[3].replace(r#""parentId":"e3""#, r#""parentId":"e2""#);
    let healed = [lines[0], lines[1], torn, "\n", "\n", &again].concat();
    assert_eq!(
        shape(&read_text(&healed).unwrap()),
        ["e2<- user", "e4<-e2 user"]
    );
    let lost = [lines[0], lines[1], torn, "\n", lines[3]].concat();
    assert_eq!(
        shape(&read_text(&lost).unwrap()),
        ["e2<- user", "e4<-e2 user"],
        "the entry of a lost line named as a parent"
    );
    let mut inside = lines[0].as_bytes().to_vec();
    inside.extend(
        br#"{"type":"message","id":"e2","parentId":null,"message":{"role":"user","content":"caf"#,
    );
    inside.extend([0xC3, b'\n']);
    inside.extend(lines[1].as_bytes());
    assert_eq!(
        shape(&parse(SESSION, Path::new(PATH), &inside).unwrap().0),
        ["e2<- user"],
        "a line torn inside a character"
    );
}

#[test]
fn a_session_reads_as_its_one_file() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("session.jsonl");
    let none = read(SESSION, &path).unwrap();
    assert!(
        none.items.is_empty() && none.files.is_empty(),
        "no file yet"
    );
    let e = items(SESSION, &path).unwrap_err();
    let missing = e.downcast_ref::<std::io::Error>().map(std::io::Error::kind);
    assert_eq!(missing, Some(std::io::ErrorKind::NotFound));

    fs::write(&path, "").unwrap();
    assert!(
        read(SESSION, &path).unwrap().items.is_empty(),
        "an empty file"
    );
    fs::write(&path, r#"{"type":"session","vers"#).unwrap();
    assert!(
        read(SESSION, &path).unwrap().items.is_empty(),
        "no whole line yet, so nothing is checked"
    );

    let text = fs::read(fixture("plain.jsonl")).unwrap();
    fs::write(&path, &text).unwrap();
    let whole = read(SESSION, &path).unwrap();
    assert_eq!(whole.items.len(), 7);
    assert_eq!(
        whole.files,
        BTreeMap::from([("session.jsonl".into(), text)])
    );
    assert_eq!(
        (whole.dir.as_path(), whole.main.as_path()),
        (dir.path(), Path::new("session.jsonl"))
    );
    assert!(whole.agents.is_empty() && whole.rewritten.is_empty());
    assert_eq!(items(SESSION, &path).unwrap(), whole.items);
}

#[test]
fn a_session_ran_in_the_folder_its_header_names() {
    assert_eq!(
        ran_in(&fixture("plain.jsonl")).unwrap(),
        Some("/work/app".into())
    );
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("s.jsonl");
    let mut old = header(1);
    old["cwd"] = "/old".into();
    fs::write(&path, format!("{old}\n")).unwrap();
    assert_eq!(
        ran_in(&path).unwrap(),
        Some("/old".into()),
        "a file of any version"
    );
    fs::write(&path, format!("{}\n", prompt("Go."))).unwrap();
    assert_eq!(ran_in(&path).unwrap(), None);
    fs::write(&path, r#"{"type":"session","cwd":"/half"#).unwrap();
    assert_eq!(ran_in(&path).unwrap(), None, "no whole line");
    let mut empty = header(3);
    empty["cwd"] = "".into();
    fs::write(&path, format!("{empty}\n")).unwrap();
    assert_eq!(ran_in(&path).unwrap(), None);
    fs::remove_file(&path).unwrap();
    let e = ran_in(&path).unwrap_err().to_string();
    assert_eq!(e, format!("Cannot read {}.", path.display()));
}

/// Reads every session file in the folders of the sessions folder `AI_TEST_PI_SESSIONS` names,
/// such as `~/.pi/agent/sessions`, and prints how many read, how many are of a version before
/// the one ai reads, and how many failed. It fails when one failed, or when a read passed over
/// anything, as after a Pi update wrote what ai does not know: ai tells its user nothing of
/// that, so this is where its developers hear of it. It reads no folder it is not given:
/// without the variable, or in a folder with no session, it fails and says so.
///
/// It prints the names of fields and types, and counts: no text of a session, no id and no path.
#[test]
#[ignore = "reads the sessions folder that AI_TEST_PI_SESSIONS names"]
fn the_testers_own_sessions_read() {
    const DIR: &str = "AI_TEST_PI_SESSIONS";
    let Some(dir) = std::env::var_os(DIR).map(PathBuf::from) else {
        panic!(
            "Set {DIR} to the Pi sessions folder this test reads, such as ~/.pi/agent/sessions."
        );
    };
    let mut files: Vec<PathBuf> = Vec::new();
    for folder in fs::read_dir(&dir).unwrap().flatten() {
        if let Ok(entries) = fs::read_dir(folder.path()) {
            files.extend(entries.flatten().map(|e| e.path()));
        }
    }
    let (mut read, mut items, mut old, mut failed) = (0, 0, 0, 0);
    let mut over: BTreeMap<String, usize> = BTreeMap::new();
    for path in &files {
        let name = path.file_name().unwrap().to_str().unwrap();
        let Some(session) = super::super::session_of(name) else {
            continue;
        };
        let parsed = fs::read(path)
            .map_err(Into::into)
            .and_then(|bytes| parse(session, path, &bytes));
        match parsed {
            Ok((made, passed)) => {
                read += 1;
                items += made.len();
                for (what, n) in passed.0 {
                    *over.entry(what).or_default() += n;
                }
            }
            Err(e) if e.to_string().starts_with("Cannot read pi session") => old += 1,
            Err(_) => failed += 1,
        }
    }
    assert!(
        read + old + failed > 0,
        "{DIR} names a folder that holds no Pi session file in its folders."
    );
    println!("{read} read, {items} items; {old} of an older version; {failed} failed");
    let over: Vec<String> = over
        .iter()
        .map(|(what, n)| format!("{n} times {what}"))
        .collect();
    assert!(over.is_empty(), "Passed over:\n{}", over.join("\n"));
    assert_eq!(failed, 0, "files that did not read");
}
