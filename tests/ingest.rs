//! `ai thread ingest`, on files as the harnesses write them, with a server that is a process of its own.

use std::{
    fs,
    io::{BufRead, BufReader},
    os::unix::fs::symlink,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

use ai_server::{
    api::{
        BranchId, Content, NameProject, OnThread, Operation, OperationId, ProjectId, Says,
        SegmentId, ThreadId, ThreadOperation, ToldItem,
    },
    client::{Client, Error},
};
use rusqlite::Connection;
use serde_json::json;
use tempfile::TempDir;

#[path = "ingest/beside.rs"]
mod beside;
mod common;

const LIMIT: Duration = Duration::from_secs(30);

/// `ai server run`, killed with the test.
struct Server(Child);

impl Server {
    fn start(mut run: Command) -> Server {
        let mut child = run
            .args(["server", "run"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        out.read_line(&mut line).unwrap();
        assert!(line.contains("listens on"), "{line:?}");
        Server(child)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `ai` by a user whose stores `AI_HOME` moves out of the home.
fn ai(root: &Path) -> Command {
    let mut ai = common::ai(root);
    ai.env("AI_HOME", root.join("moved"));
    ai
}

fn ingest(mut ai: Command, harness: &str, session: &str, file: &Path) -> Command {
    ai.args([
        "thread",
        "ingest",
        "--harness",
        harness,
        "--session",
        session,
    ]);
    ai.arg("--transcript").arg(file);
    ai
}

/// How many records the store in `machine` has of `kind` in the session of `key`.
fn count(machine: &Path, kind: &str, key: &str) -> usize {
    let db = Connection::open(machine.join("store.db")).unwrap();
    db.query_row(
        "SELECT count(*) FROM record
         WHERE kind = ?1 AND coalesce(body ->> '$.wrote.session', body ->> '$.session') = (
           SELECT body ->> '$.wrote.id' FROM record
           WHERE kind = 'session' AND body ->> '$.wrote.key' = ?2
         )",
        (kind, key),
        |row| row.get(0),
    )
    .unwrap()
}

fn lines(lines: &[serde_json::Value]) -> String {
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// A line of Claude Code's, which the user said or the assistant.
fn said(id: &str, by: &str, agent: Option<&str>) -> serde_json::Value {
    let content = match by {
        "user" => json!("Hello."),
        _ => json!([{"type": "text", "text": "Hello."}]),
    };
    let mut line = json!({
        "uuid": id, "parentUuid": null, "type": by, "timestamp": "2026-12-01T00:00:00Z",
        "origin": {"kind": "human"},
        "message": {"role": by, "content": content},
    });
    if let Some(agent) = agent {
        line["agentId"] = agent.into();
        line["isSidechain"] = true.into();
    }
    line
}

#[test]
fn a_session_of_claude_code_is_read_with_its_subagents_each_as_its_own() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let _server = Server::start(ai(root));
    let machine = root.join("moved/.ai");
    let [before, after] = ["before", "after"].map(|session| root.join(session));
    for session in [&before, &after] {
        fs::create_dir_all(session.join("subagents")).unwrap();
    }
    let begun = [said("1", "user", None), said("2", "assistant", None)];
    fs::write(before.with_extension("jsonl"), lines(&begun)).unwrap();
    let agent = [
        said("3", "user", Some("x")),
        said("4", "assistant", Some("x")),
    ];
    let of_agent = before.join("subagents/agent-x.jsonl");
    fs::write(&of_agent, lines(&agent)).unwrap();
    fs::write(before.join("subagents/agent-x.meta.json"), "{}").unwrap();
    // It went on in another session: a copy of what was said, and a link to the subagent's file.
    let gone_on = [&begun[..], &[said("5", "user", None)]].concat();
    fs::write(after.with_extension("jsonl"), lines(&gone_on)).unwrap();
    symlink(&of_agent, after.join("subagents/agent-x.jsonl")).unwrap();
    symlink(root.join("gone"), after.join("subagents/agent-y.jsonl")).unwrap();

    for session in ["before", "after", "before", "after"] {
        let file = root.join(session).with_extension("jsonl");
        common::ok(&ingest(ai(root), "claude", session, &file).output().unwrap());
    }
    let key = "before/subagents/agent-x";
    for (key, turns, items) in [("before", 1, 1), (key, 1, 1), ("after", 1, 0)] {
        assert_eq!(count(&machine, "turn", key), turns, "{key}");
        assert_eq!(count(&machine, "item", key), items, "{key}");
        assert_eq!(count(&machine, "aside", key), 0, "{key}");
    }
}

/// Nothing is recorded in the store in `machine`.
fn is_empty(machine: &Path) -> bool {
    let db = Connection::open(machine.join("store.db")).unwrap();
    let kinds = "SELECT group_concat(DISTINCT kind) FROM record";
    let kinds: String = db.query_row(kinds, [], |row| row.get(0)).unwrap();
    kinds == "device"
}

/// Else the subagent's file would be taken for where the entry that it copies was said, and the session's
/// own would be passed over as the copy.
#[test]
fn a_linked_file_of_a_subagent_is_read_only_after_its_sessions_own() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let _server = Server::start(ai(root));
    let machine = root.join("moved/.ai");
    let [before, after] = ["before", "after"].map(|session| root.join(session));
    for session in [&before, &after] {
        fs::create_dir_all(session.join("subagents")).unwrap();
    }
    let begun = said("1", "user", None);
    let of_agent = before.join("subagents/agent-x.jsonl");
    let agent = [begun.clone(), said("2", "assistant", Some("x"))];
    fs::write(&of_agent, lines(&agent)).unwrap();
    symlink(&of_agent, after.join("subagents/agent-x.jsonl")).unwrap();
    let [of_before, of_after] = [&before, &after].map(|session| session.with_extension("jsonl"));
    let read = || {
        ingest(ai(root), "claude", "after", &of_after)
            .output()
            .unwrap()
    };
    let has = |turns: [usize; 3]| {
        for (key, turns) in ["before", "before/subagents/agent-x", "after"]
            .into_iter()
            .zip(turns)
        {
            assert_eq!(count(&machine, "turn", key), turns, "{key}");
        }
    };

    // A folder cannot be read as a file. What can be read for now stays behind it.
    fs::write(&of_after, lines(&[said("3", "user", None)])).unwrap();
    fs::create_dir(&of_before).unwrap();
    let stopped = read();
    assert_eq!(common::code(&stopped), 1);
    let why = common::stderr(&stopped);
    assert!(why.contains("with 2 files left"), "{why}");
    assert!(is_empty(&machine));

    fs::remove_dir(&of_before).unwrap();
    fs::write(&of_before, lines(&[begun])).unwrap();
    common::ok(&read());
    has([1, 1, 1]);

    // Another file in its place is refused each time, so what comes after it is read all the same.
    fs::write(
        &of_before,
        lines(&["4", "5"].map(|id| said(id, "user", None))),
    )
    .unwrap();
    for (file, id, agent) in [(&of_agent, "6", Some("x")), (&of_after, "7", None)] {
        let more = lines(&[said(id, "user", agent)]);
        fs::write(file, fs::read_to_string(file).unwrap() + &more).unwrap();
    }
    let refused = read();
    assert_eq!(common::code(&refused), 1);
    let why = common::stderr(&refused);
    assert!(
        why.contains("before.jsonl is not the file that was read before"),
        "{why}"
    );
    has([1, 2, 2]);
}

/// Pi rewrites a file of an older version: what was read of it would be of no file any more, and the file
/// would be refused from then on.
#[test]
fn a_file_of_pi_is_read_only_for_its_own_session_and_in_the_version_that_pi_keeps() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let _server = Server::start(ai(root));
    let machine = root.join("moved/.ai");
    let file = root.join("session.jsonl");
    for (version, id, is_read) in [(2, "s", false), (3, "other", false), (3, "s", true)] {
        let at = "2026-12-01T00:00:00Z";
        let entries = [
            json!({"type": "session", "version": version, "id": id, "timestamp": at, "cwd": "/"}),
            json!({
                "type": "message", "id": "0000000a", "parentId": null, "timestamp": at,
                "message": {"role": "user", "content": "Hello.", "timestamp": 0},
            }),
        ];
        fs::write(&file, lines(&entries)).unwrap();
        let read = ingest(ai(root), "pi", "s", &file).output().unwrap();
        assert_eq!(common::code(&read), i32::from(!is_read), "{version} {id}");
        assert_eq!(is_empty(&machine), !is_read, "{version} {id}");
    }
    assert_eq!(count(&machine, "turn", "s"), 1);
}

/// Codex numbers the records of each session from 0.
#[test]
fn two_sessions_of_codex_are_both_read() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let _server = Server::start(ai(root));
    for session in ["one", "two"] {
        let record = |ordinal: u64, kind: &str, payload: serde_json::Value| {
            json!({
                "timestamp": "2026-12-01T00:00:00Z", "ordinal": ordinal, "type": kind, "payload": payload,
            })
        };
        let text = json!([{"type": "output_text", "text": "Hello."}]);
        let message = json!({"type": "message", "role": "assistant", "content": text});
        let file = root.join(session);
        let records = [
            record(0, "session_meta", json!({"id": session})),
            record(1, "response_item", message),
        ];
        fs::write(&file, lines(&records)).unwrap();
        common::ok(&ingest(ai(root), "codex", session, &file).output().unwrap());
        assert_eq!(
            count(&root.join("moved/.ai"), "aside", session),
            1,
            "{session}"
        );
    }
}

/// Else a part of what was said would be hidden without a sign, and a failure told as none.
#[test]
fn what_is_left_out_of_a_tools_output_is_noted_and_a_failure_is_told_only_where_it_is_written() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let _server = Server::start(ai(root));
    let mut result = said("2", "user", None);
    result["message"]["content"] = json!([{
        "type": "tool_result", "tool_use_id": "call", "is_error": true, "content": [{"type": "document"}],
    }]);
    let record = |ordinal: u64, kind: &str, payload: serde_json::Value| {
        json!({
            "timestamp": "2026-12-01T00:00:00Z", "ordinal": ordinal, "type": kind, "payload": payload,
        })
    };
    let output = json!({"type": "function_call_output", "call_id": "call", "output": "Done."});
    let of_codex = [
        record(0, "session_meta", json!({"id": "codex"})),
        record(1, "response_item", output),
    ];
    let of_claude = [said("1", "user", None), result];
    for (harness, records) in [("claude", &of_claude), ("codex", &of_codex)] {
        let file = root.join(harness);
        fs::write(&file, lines(records)).unwrap();
        common::ok(&ingest(ai(root), harness, harness, &file).output().unwrap());
    }

    let machine = root.join("moved/.ai");
    let db = Connection::open(machine.join("store.db")).unwrap();
    let client = Client::new(&machine).unwrap();
    // The only item of a record of this kind.
    let told = |kind: &str, id: &str| {
        let select = "SELECT body ->> ?2 FROM record WHERE kind = ?1";
        let id: String = db.query_row(select, (kind, id), |row| row.get(0)).unwrap();
        let ToldItem { says, notes, .. } = client.item(id.parse().unwrap(), LIMIT).unwrap();
        (says, notes)
    };
    let result = |output: &str, has_failed| Says::ToolResult {
        call: "call".to_owned(),
        output: output.to_owned(),
        has_failed,
    };
    let (says, notes) = told("item", "$.wrote.item.id");
    assert_eq!(says, result("", Some(true)));
    assert!(
        matches!(&notes[..], [note] if note.contains("document")),
        "{notes:?}"
    );
    let of_codex = told("aside", "$.item.id");
    assert_eq!(of_codex, (result("Done.", None), vec![]));
}

/// The words of an agent are told without the envelope that Codex writes them into, and the line of each is
/// kept as Codex wrote it. What names another sender than the message's author is no such envelope.
#[test]
fn a_message_of_a_codex_agent_is_told_without_its_envelope_and_kept_with_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let _server = Server::start(ai(root));
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/codex/envelopes.jsonl");
    // The id of the session that the file names.
    let session = "0199c0de-0001-7000-8000-00000000c0de";
    common::ok(&ingest(ai(root), "codex", session, &file).output().unwrap());

    let machine = root.join("moved/.ai");
    let client = Client::new(&machine).unwrap();
    let db = Connection::open(machine.join("store.db")).unwrap();
    let select =
        "SELECT body ->> '$.wrote.first_item.id' FROM record WHERE kind = 'turn' ORDER BY rowid";
    let mut select = db.prepare(select).unwrap();
    let ids = select.query_map((), |row| row.get::<_, String>(0)).unwrap();
    let told: Vec<ToldItem> = ids
        .map(|id| client.item(id.unwrap().parse().unwrap(), LIMIT).unwrap())
        .collect();

    let envelope = |kind: &str, sender: &str| {
        format!("Message Type: {kind}\nTask name: /root\nSender: {sender}\nPayload:")
    };
    let says = |text: &str, notice: Option<String>| Says::Agent {
        from: "/root/kiln".to_owned(),
        text: text.to_owned(),
        notice,
    };
    let of_kiln = |kind: &str| Some(envelope(kind, "/root/kiln"));
    let of_another = envelope("FINAL_ANSWER", "/root/glaze") + "\nThe kiln is hot.";
    let expected = [
        says(
            "The kiln is cold.\n\nPayload:\nNone.",
            of_kiln("FINAL_ANSWER"),
        ),
        says("[encrypted]", of_kiln("MESSAGE")),
        says("[encrypted]", of_kiln("NEW_TASK")),
        says(&of_another, None),
    ];
    let told_says: Vec<Says> = told.iter().map(|its| its.says.clone()).collect();
    assert_eq!(told_says, expected);

    let written = fs::read_to_string(&file).unwrap();
    let written = written.lines().filter(|line| line.contains("am_"));
    let kept = told.iter().map(|its| match &its.content {
        Content::Archived(said) => client.passage(&said.line, LIMIT).unwrap(),
        other => panic!("{other:?}"),
    });
    assert!(kept.eq(written.map(str::as_bytes)));
}

/// An older ai cannot open a store that holds a record it does not know, and the user's memory is in it.
#[test]
fn the_store_of_the_users_own_home_takes_no_session() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let file = root.join("session.jsonl");
    fs::write(&file, lines(&[said("1", "user", None)])).unwrap();
    fs::create_dir_all(root.join("session/tool-results")).unwrap();
    fs::write(root.join("session/tool-results/a.txt"), "a").unwrap();
    for names_home in [false, true] {
        // `common::ai` names the home by AI_HOME too.
        let ai = || {
            let mut ai = common::ai(root);
            if !names_home {
                ai.env_remove("AI_HOME");
            }
            ai
        };
        let _server = Server::start(ai());
        let refused = ingest(ai(), "claude", "session", &file).output().unwrap();
        assert_eq!(common::code(&refused), 1);
        let why = common::stderr(&refused);
        assert!(why.contains("your own home"), "{why}");
        let machine = root.join("home/.ai");
        let name = NameProject {
            id: OperationId::new(),
            project: ProjectId::new(),
            name: "app".to_owned(),
        };
        let client = Client::new(&machine).unwrap();
        let refused = client.operate(vec![name.into()], LIMIT).unwrap_err();
        assert!(
            matches!(
                &refused,
                Error::Refused { status, message }
                    if status.as_u16() == 403 && message.contains("your own home")
            ),
            "{refused}"
        );
        assert!(is_empty(&machine));
    }
}

/// Each harness writes the folder in a form of its own. Another than the session's would have whoever goes on
/// with its thread work in the wrong one.
#[test]
fn a_thread_tells_the_folder_that_the_session_of_each_harness_began_in() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let _server = Server::start(ai(root));
    let client = Client::new(&root.join("moved/.ai")).unwrap();
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for (harness, session, file, folder) in [
        ("claude", "plain", "plain.jsonl", "/home/user/project"),
        // Its last turn is in a folder of that one.
        ("codex", "resume", "resume.jsonl", "/work/app"),
        (
            "pi",
            "019d1e7c-5a00-7000-8000-00000000a1f0",
            "plain.jsonl",
            "/work/app",
        ),
    ] {
        let file = fixtures.join(harness).join(file);
        common::ok(&ingest(ai(root), harness, session, &file).output().unwrap());
        let sessions = client.archived_sessions(LIMIT).unwrap();
        let its = sessions.iter().find(|its| its.harness == harness).unwrap();
        let (thread, branch) = (ThreadId::new(), BranchId::new());
        let operations = [
            OnThread::NewThread {
                name: "main".to_owned(),
                project: ProjectId::new(),
            },
            OnThread::StartBranch {
                branch,
                name: String::new(),
            },
            OnThread::OpenSegment {
                branch,
                session: its.files[0].file.session,
                segment: SegmentId::new(),
            },
        ];
        let operations = operations.map(|operation| {
            Operation::Thread(ThreadOperation {
                id: OperationId::new(),
                thread,
                operation,
            })
        });
        client.operate(operations.into(), LIMIT).unwrap();
        let latest = client.thread(thread, LIMIT).unwrap().latest_session;
        let latest = latest.unwrap();
        assert_eq!(latest.harness, harness);
        assert_eq!(
            latest.folder.as_deref(),
            Some(Path::new(folder)),
            "{harness}"
        );
    }
}
