use serde_json::json;

use super::*;
use crate::{
    harness::reads_on,
    thread::model::{Tree, What, turns},
};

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
    items_in(SESSION, Path::new(PATH), text.as_bytes())
}

/// The entries of the session file `text`.
fn found(text: &str) -> Vec<Entry> {
    let bytes = whole(text.as_bytes());
    parse(first_line(bytes), bytes, 0)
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
    checked(SESSION, Path::new(PATH), first_line(text.as_bytes())).unwrap();
    let entries = found(text);
    let (items, ties) = placed(SESSION, &entries);
    let mut passed: BTreeMap<String, usize> = BTreeMap::new();
    for what in entries.into_iter().flat_map(|e| e.unknown).chain(ties.0) {
        *passed.entry(what).or_default() += 1;
    }
    (shape(&items), passed.into_iter().collect())
}

/// The entries of the session file `text` after its header, `entry<-the one Pi says it follows`
/// each, `?` where it says none, then what it says: `silent`, `unknown`, or the mark of each part,
/// none for the one that has the entry's name, with `read` or `unknown`, `!` after one that ends
/// the model's last reply.
fn handed(text: &str) -> Vec<String> {
    let part = |p: &EntryPart| {
        let what = match p.what {
            What::Read { is_final, .. } => ["read", "read!"][usize::from(is_final)],
            What::Unknown => "unknown",
        };
        let mark = p.mark.as_ref().map(|m| format!("{m} "));
        format!("{}{what}", mark.unwrap_or_default())
    };
    let entry = |e: &Entry| {
        let says = match &e.says {
            Says::Nothing => "silent".into(),
            Says::Unknown => "unknown".into(),
            Says::Parts(parts) => parts.iter().map(part).collect::<Vec<_>>().join(", "),
        };
        assert!(
            !says.contains("unknown") || !e.unknown.is_empty(),
            "what is unknown is named"
        );
        let parent = match &e.parent {
            Parent::Root => "",
            Parent::Entry(parent) => parent,
            Parent::Untold => "?",
        };
        format!("{}<-{parent} {says}", e.id.as_deref().unwrap_or("?"))
    };
    found(text)[1..].iter().map(entry).collect()
}

/// What the one entry `entry` says, as [`handed`] writes it.
fn says(entry: Value) -> String {
    let handed = handed(&file(&[entry]));
    assert_eq!(handed.len(), 1);
    handed[0].strip_prefix("e2<- ").unwrap().into()
}

/// What a read passed over, `what` once each.
fn once(what: &[&str]) -> Vec<(String, usize)> {
    what.iter().map(|w| (w.to_string(), 1)).collect()
}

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
    let text = fs::read_to_string(fixture("passed-over.jsonl")).unwrap();
    let handed = handed(&text);
    let silent = handed.iter().filter(|e| e.ends_with(" silent")).count();
    assert_eq!(
        (handed.len(), silent),
        (15, 11),
        "each entry is handed over"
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

/// What ai does not know is handed over as unknown: an entry whole, and a content block as a part.
/// Of a field or a stop reason nothing but itself is passed over, and of a tool's result a block. A
/// thread holds what is read.
#[test]
fn what_ai_does_not_know_is_handed_over_as_unknown_and_the_rest_reads_on() {
    let entries = [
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
        json!({"type": "custom_message", "customType": "new-report", "content": "x"}),
    ];
    assert_eq!(
        handed(&file(&entries)),
        [
            "e2<- read",
            "e3<-e2 unknown",
            "e4<-e3 unknown",
            "e5<-e4 read, b0 unknown",
            "e6<-e5 read, b1 unknown, 2 read",
            "e7<-e6 read",
            "e8<-e7 unknown",
            "e9<-e8 read!",
            "e10<-e9 unknown",
        ]
    );
    let (items, over) = passed(&entries);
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
            "unknown customType 'new-report'",
            "unknown entry type 'bookmark'",
            "unknown role 'observer'",
            "unknown stop reason 'refused'",
        ])
    );
}

/// The `customType`s of extensions' messages that are unknown on purpose: nobody has looked at what
/// they say.
const UNKNOWN_CUSTOM: &[&str] = &[
    "blackhole-recall",
    "plan-mode-execute",
    "plan-todo-list",
    "subagent-incremental-child-notify",
    "subagent_supervisor_request",
];

/// Which entries are read, silent and unknown, each kind by its name.
#[test]
fn what_holds_no_conversation_is_told_from_what_is_unknown() {
    for silent in [
        "branch_summary",
        "context_edit",
        "custom",
        "label",
        "model_change",
        "session_info",
        "thinking_level_change",
        "usage",
    ] {
        assert_eq!(says(json!({"type": silent})), "silent", "{silent}");
    }
    assert_eq!(says(json!({"type": "brand_new"})), "unknown");
    assert_eq!(says(json!({"type": 7})), "unknown");
    assert_eq!(says(json!({"words": "x"})), "unknown", "no type");

    let of = |role: &str| says(message(json!({"role": role, "content": "x"})));
    assert_eq!(of("system"), "silent");
    assert_eq!(of("user"), "read");
    assert_eq!(of("observer"), "unknown");

    // An extension's message, in an entry of its own and as Pi wrote it before.
    let custom = |kind: &str| {
        let mut fields = json!({"customType": kind, "content": "x"});
        let mut entry = fields.clone();
        entry["type"] = "custom_message".into();
        fields["role"] = "custom".into();
        [says(entry), says(message(fields))]
    };
    assert_eq!(custom("subagent-notify"), ["read"; 2]);
    for silent in [
        "ai.view",
        "ai.brand-new",
        "claude-hook-context",
        "plan-execution-context",
        "plan-mode-context",
    ] {
        assert_eq!(custom(silent), ["silent"; 2], "{silent}");
    }
    let new = [
        "brand-new",
        "aim",
        "my-ai.view",
        "plan-mode-brand-new",
        "subagent-notify-2",
    ];
    for unknown in UNKNOWN_CUSTOM.iter().chain(&new) {
        assert_eq!(custom(unknown), ["unknown"; 2], "{unknown}");
    }

    let user = |content: Value| says(message(json!({"role": "user", "content": content})));
    for nothing in [
        json!(null),
        json!(" \n"),
        json!([]),
        json!([{"type": "text", "text": ""}]),
    ] {
        assert_eq!(user(nothing.clone()), "silent", "{nothing}");
        assert_eq!(says(reply(nothing.clone(), "stop")), "silent", "{nothing}");
    }
    let thinking = json!([{"type": "thinking", "thinking": "Hm."}]);
    assert_eq!(says(reply(thinking, "stop")), "silent");
}

/// An entry of a kind ai knows that is not written as Pi writes it is unknown when nothing of it
/// can be read.
#[test]
fn an_entry_ai_can_read_nothing_of_is_unknown() {
    let odd = || json!({"x": 1});
    for (entry, what) in [
        (json!({"type": "message"}), "no message"),
        (message(json!("x")), "a message that is no object"),
        (message(json!({"content": "x"})), "no role"),
        (
            message(json!({"role": "user", "content": odd()})),
            "a prompt",
        ),
        (reply(odd(), "stop"), "a reply"),
        (message(json!({"role": "bashExecution"})), "no command"),
        (
            json!({"type": "custom_message", "content": "x"}),
            "no customType",
        ),
        (
            json!({"type": "custom_message", "customType": "subagent-notify", "content": odd()}),
            "a report",
        ),
    ] {
        assert_eq!(says(entry), "unknown", "{what}");
    }
    assert_eq!(says(reply(odd(), "aborted")), "read", "its marker");
    let mut result = result("c1");
    result["message"]["content"] = odd();
    assert_eq!(says(result), "read", "a tool's output, with no words");
}

/// A block's name comes from its place alone. The words of a user's message are one part at place 0.
#[test]
fn an_unknown_block_is_a_part_named_by_its_place() {
    let new = || json!({"type": "brand_new"});
    let word = |text: &str| json!({"type": "text", "text": text});
    let blocks = json!([new(), word("One."), word(" "), new(), word("Two."), new()]);
    assert_eq!(
        says(reply(blocks.clone(), "stop")),
        "b0 unknown, 1 read, b3 unknown, 4 read!, b5 unknown",
        "the last part that is read ends the model's last reply"
    );
    assert_eq!(
        says(reply(blocks.clone(), "aborted")),
        "b0 unknown, 1 read, b3 unknown, 4 read, b5 unknown, 6 read",
        "the marker's place is after every block"
    );
    assert_eq!(says(reply(json!("One."), "aborted")), "read, 1 read");
    assert_eq!(
        says(reply(json!(" "), "aborted")),
        "read",
        "a blank text has no place"
    );
    assert_eq!(says(reply(json!([new()]), "stop")), "b0 unknown");
    // Blocks of a type ai knows, that it can't read, and blocks of no type.
    let broken = json!([
        {"type": "text"}, {"type": "text", "text": 7}, {"type": "toolCall", "id": "c1"},
        {"text": "x"}, 7, word("One."),
    ]);
    assert_eq!(
        says(reply(broken.clone(), "stop")),
        "b0 unknown, b1 unknown, b2 unknown, b3 unknown, b4 unknown, 5 read!"
    );

    let user = |content: Value| says(message(json!({"role": "user", "content": content})));
    let report = |content: Value| {
        says(
            json!({"type": "custom_message", "customType": "subagent-notify",
                    "content": content}),
        )
    };
    let old_report = |content: Value| {
        says(message(
            json!({"role": "custom", "customType": "subagent-notify",
                            "content": content}),
        ))
    };
    for says in [&user as &dyn Fn(Value) -> String, &report, &old_report] {
        assert_eq!(
            says(blocks.clone()),
            "read, b0 unknown, b3 unknown, b5 unknown",
            "after the words"
        );
        assert_eq!(says(json!([word(" "), new()])), "b1 unknown", "no words");
        assert_eq!(
            says(broken.clone()),
            "read, b0 unknown, b1 unknown, b2 unknown, b3 unknown, b4 unknown"
        );
    }
    let mut result = result("c1");
    result["message"]["content"] = blocks;
    assert_eq!(says(result), "read", "a tool's output is one part");
}

/// An entry says the one Pi names, read or not, and an item hangs on the nearest item above.
#[test]
fn an_entry_that_is_not_read_stands_between_two_that_are() {
    let on = |parent: Value, mut entry: Value| {
        entry["parentId"] = parent;
        entry
    };
    let text = file(&[
        json!({"type": "model_change"}),
        json!({"type": "bookmark"}),
        prompt("Go."),
        json!({"type": "label"}),
        json!({"type": "bookmark"}),
        reply(json!([{"type": "audio"}]), "stop"),
        answer("Gone."),
        // The user goes back to an entry that is not read, twice, then before the first message.
        on("e6".into(), prompt("Again.")),
        on("e5".into(), json!({"type": "bookmark"})),
        prompt("And again."),
        on("e3".into(), prompt("From the start.")),
        // An entry that names no entry before it hangs where the one before it does.
        json!({"type": "usage"}),
        on("lost".into(), prompt("Found.")),
        on(Value::Null, json!({"type": "bookmark"})),
        on("lost".into(), prompt("Another root.")),
    ]);
    assert_eq!(
        handed(&text),
        [
            "e2<- silent",
            "e3<-e2 unknown",
            "e4<-e3 read",
            "e5<-e4 silent",
            "e6<-e5 unknown",
            "e7<-e6 b0 unknown",
            "e8<-e7 read!",
            "e9<-e6 read",
            "e10<-e5 unknown",
            "e11<-e10 read",
            "e12<-e3 read",
            "e13<-e12 silent",
            "e14<-lost read",
            "e15<- unknown",
            "e16<-lost read",
        ]
    );
    assert_eq!(
        shape(&read_text(&text).unwrap()),
        [
            "e4<- user",
            "e8<-e4 text!",
            "e9<-e4 user",
            "e11<-e4 user",
            "e12<- user",
            "e14<-e12 user",
            "e16<- user",
        ]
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
        message(
            json!({"role": "custom", "customType": "claude-hook-context",
                       "content": {}, "x": 1}),
        ),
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
            "field 'parentId' of a 'message' entry is a number",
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
    // An entry that is not read has its id too, silent or unknown.
    let bookmark = label.replace("label", "bookmark");
    let taken = "an id an entry before it has";
    for (first, over) in [
        (label, &[taken][..]),
        (&bookmark, &[taken, "unknown entry type 'bookmark'"]),
    ] {
        let again = say(r#""id":"e3","#, r#""parentId":"e3","#);
        assert_eq!(
            passed_in(&text(&[&e2, first, &again])),
            (
                vec!["e2<- user".into(), format!("{SESSION}:4<-e2 user")],
                once(over)
            )
        );
    }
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

    // One that is not read has its own time, or that of the one before it, and hands it on.
    let untimed = |mut entry: Value| {
        entry["timestamp"] = "today".into();
        entry
    };
    let (label, bookmark) = (json!({"type": "label"}), json!({"type": "bookmark"}));
    let text = file(&[
        prompt("First."),
        label.clone(),
        untimed(prompt("Second.")),
        bookmark.clone(),
        untimed(prompt("Third.")),
        prompt("Fourth."),
        untimed(label),
        untimed(bookmark),
        untimed(prompt("Fifth.")),
    ]);
    let start = items[0].ts.as_second();
    let own: Vec<Option<i64>> = (found(&text)[1..].iter())
        .map(|e| e.ts.map(|ts| ts.as_second() - start))
        .collect();
    let (no, at) = (None, Some);
    assert_eq!(own, [at(0), at(1), no, at(3), no, at(5), no, no, no]);
    let items = read_text(&text).unwrap();
    let seconds: Vec<i64> = items.iter().map(|i| i.ts.as_second() - start).collect();
    assert_eq!(seconds, [0, 1, 3, 5, 5]);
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
    let text = text.replace("2026-12-14T10:00:02.000Z", "today");
    let text = text.replacen("2026-12-14T10:00:00.000Z", "2026-12-14T09:00:00.000Z", 1);
    let items = read_text(&text).unwrap();
    assert_eq!(items[1].ts, items[0].ts, "such a header gives no time");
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
    fork["parentSession"] =
        "/h/.pi/agent/sessions/--work-app--/2026-12-14T09-00-00-000Z_s_parent.jsonl".into();
    lines[0] = fork.to_string();
    let text = lines.join("\n") + "\n";
    let items = read_text(&text).unwrap();
    assert_eq!(shape(&items), ["e2<- user", "e3<-e2 text!"]);

    // A copy is older than the file's header.
    let belongs = |fork: &Value| -> Vec<Belongs> {
        let text = [&[fork.to_string()], &lines[1..]].concat().join("\n") + "\n";
        found(&text).into_iter().map(|e| e.belongs).collect()
    };
    let (main, copy) = (Belongs::Main, |of: Option<&str>| {
        Belongs::Copy(of.map(String::from))
    });
    assert_eq!(
        belongs(&fork),
        [Belongs::Main, Belongs::Main, Belongs::Main]
    );
    fork["timestamp"] = "2026-12-14T10:00:02.000Z".into();
    assert_eq!(
        belongs(&fork),
        [main.clone(), copy(Some("s_parent")), main.clone()]
    );
    fork["parentSession"] = "x.jsonl".into();
    assert_eq!(belongs(&fork)[1], copy(None), "a file not named as Pi does");
    fork.as_object_mut().unwrap().remove("parentSession");
    assert_eq!(belongs(&fork)[1], main, "a file made from no other");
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
        let (_, passed) = passed_in(std::str::from_utf8(bytes).unwrap());
        assert_eq!(passed, [], "{name} holds nothing unknown");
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
        let read = |bytes: &[u8]| items_in(SESSION, Path::new(PATH), bytes).unwrap();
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
        shape(&items_in(SESSION, Path::new(PATH), &inside).unwrap()),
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

/// Every fixture, and a file no thread takes, as an old Pi wrote one, with entries, blocks and lines
/// ai does not know and a last line that is still being written.
#[test]
fn a_read_from_any_line_on_gives_what_a_read_of_the_whole_file_gives() {
    for name in fs::read_dir(fixture("")).unwrap() {
        reads_on(Harness::Pi, &name.unwrap().path());
    }
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("odd.jsonl");
    let mut old = header(1);
    old["timestamp"] = "2026-12-14T10:00:02.000Z".into();
    old["parentSession"] = "2026-12-14T09-00-00-000Z_s-parent.jsonl".into();
    let text = file(&[
        prompt("Copied."),
        json!({"type": "bookmark"}),
        reply(
            json!([{"type": "audio"}, {"type": "text", "text": "Yes."}]),
            "stop",
        ),
    ]);
    let (_, body) = text.split_once('\n').unwrap();
    let odd = r#"{"type":"message","message":{"role":"user","content":"No id."}}"#;
    fs::write(
        &path,
        format!("{old}\n{body}{odd}\nnot json\n\n{old}\n{{\"type\""),
    )
    .unwrap();
    assert!(items(SESSION, &path).is_err(), "a thread takes none");
    reads_on(Harness::Pi, &path);
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(
        handed(&text),
        [
            "e2<- read",
            "e3<-e2 unknown",
            "e4<-e3 b0 unknown, 1 read!",
            "?<-? read",
            "?<-? unknown",
            "?<-? silent",
            "?<-? unknown",
        ]
    );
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
/// the one ai reads, and how many failed, then how many entries are read, silent and unknown. It
/// fails when one failed, or when a read noted anything, as after a Pi update wrote what ai does
/// not know: ai tells its user nothing of that, so this is where its developers hear of it. Only
/// the `customType`s that are unknown on purpose may be noted. It prints how often each is there,
/// and fails when the reader calls one something else. It reads no folder it is not given: without
/// the variable, or in a folder with no session, it fails and says so.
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
    let (mut said, mut with_unknown, mut silent, mut unknown) = (0, 0, 0, 0);
    let mut over: BTreeMap<String, usize> = BTreeMap::new();
    // How many messages are of each `customType` that is unknown on purpose.
    let mut on_purpose: BTreeMap<String, usize> = BTreeMap::new();
    for path in &files {
        let name = path.file_name().unwrap().to_str().unwrap();
        let Some(session) = super::super::session_of(name) else {
            continue;
        };
        let Ok(bytes) = fs::read(path) else {
            failed += 1;
            continue;
        };
        match items_in(session, path, &bytes) {
            Ok(made) => {
                read += 1;
                items += made.len();
                let bytes = whole(&bytes);
                let entries = parse(first_line(bytes), bytes, 0);
                for entry in &entries[1..] {
                    match &entry.says {
                        Says::Nothing => silent += 1,
                        Says::Unknown => unknown += 1,
                        Says::Parts(parts) => {
                            said += 1;
                            with_unknown +=
                                usize::from(parts.iter().any(|p| p.what == What::Unknown));
                        }
                    }
                }
                let ties = placed(session, &entries).1;
                for what in entries.into_iter().flat_map(|e| e.unknown).chain(ties.0) {
                    *over.entry(what).or_default() += 1;
                }
                for line in bytes.split(|&b| b == b'\n') {
                    let v: Value = serde_json::from_slice(line).unwrap_or_default();
                    let kind = match v["type"].as_str() {
                        Some("custom_message") => &v["customType"],
                        Some("message") if v["message"]["role"] == "custom" => {
                            &v["message"]["customType"]
                        }
                        _ => continue,
                    };
                    if let Some(kind) = kind.as_str().filter(|k| UNKNOWN_CUSTOM.contains(k)) {
                        *on_purpose.entry(kind.into()).or_default() += 1;
                    }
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
    println!(
        "{said} entries read, {with_unknown} of them with an unknown part, {silent} silent, \
         {unknown} unknown. Unknown on purpose: {on_purpose:?}"
    );
    for (kind, n) in &on_purpose {
        let noted = over.remove(&format!("unknown customType '{kind}'"));
        assert_eq!(
            noted,
            Some(*n),
            "called something else than unknown: {kind}"
        );
    }
    let over: Vec<String> = over
        .iter()
        .map(|(what, n)| format!("{n} times {what}"))
        .collect();
    assert!(
        over.is_empty(),
        "On no list, or not as Pi writes it:\n{}",
        over.join("\n")
    );
    assert_eq!(
        unknown,
        on_purpose.values().sum::<usize>(),
        "unknown entries that were not noted"
    );
    assert_eq!(failed, 0, "files that did not read");
}
