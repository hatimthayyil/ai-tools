use std::fs;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::thread::{
    ITEMS, Store,
    testing::{attach, init, sync},
};

/// A thread named `t` in a temporary folder, and the transcripts of its sessions.
struct Stored {
    dir: TempDir,
    store: Store,
}

impl Stored {
    fn new() -> Stored {
        let dir = tempfile::tempdir().unwrap();
        let store = init(dir.path(), &["t"]);
        Stored { dir, store }
    }

    /// Writes `lines` as what session `session` said, and attaches it.
    fn attach(&self, session: &str, lines: &[Value]) {
        let path = self.write(&format!("{session}.jsonl"), lines);
        let attach = attach("t", "claude", session, Some(&path));
        attach.apply(&self.store).unwrap();
    }

    /// The same, for a session that is attached.
    fn sync(&self, session: &str, lines: &[Value]) {
        let path = self.write(&format!("{session}.jsonl"), lines);
        let sync = sync("claude", session, Some(&path));
        sync.apply(&self.store).unwrap();
    }

    fn write(&self, name: &str, lines: &[Value]) -> std::path::PathBuf {
        let path = self.dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines: String = lines.iter().map(|line| format!("{line}\n")).collect();
        fs::write(&path, lines).unwrap();
        path
    }

    fn shape(&self) -> Shape {
        let snap = self.store.existing("t").unwrap().snapshot().unwrap();
        let shape = shape(&snap, "p", "t", Words::All).unwrap();
        let stored = snap
            .agents()
            .unwrap()
            .iter()
            .fold(snap.len().unwrap(), |n, a| {
                n + snap.agent_items(&a.harness, &a.agent).unwrap().len() as u64
            });
        let left_out: usize = shape.misfits.iter().map(|m| m.left_out.len()).sum();
        let all = shape.places().len() + left_out;
        assert_eq!(
            (shape.stored as u64, all as u64),
            (stored, stored),
            "{shape}"
        );
        shape
    }

    /// Writes `lines` as what subagent `name` of session `s1` said. It is described as "Look", and `call`
    /// started it.
    fn agent(&self, name: &str, call: &str, lines: &[Value]) {
        let path = format!("s1/subagents/agent-{name}");
        self.write(&format!("{path}.jsonl"), lines);
        let meta = json!({"agentType": "fork", "description": "Look", "toolUseId": call});
        self.write(&format!("{path}.meta.json"), &[meta]);
    }
}

/// An entry that says `says`: a user's message if `id` starts with `u`, else a reply.
fn entry(id: &str, parent: &str, at: &str, says: &str) -> Value {
    let is_user = id.starts_with('u');
    json!({
        "type": if is_user { "user" } else { "assistant" },
        "uuid": id,
        "parentUuid": (!parent.is_empty()).then_some(parent),
        "timestamp": at,
        "origin": {"kind": "human"},
        "message": {
            "role": if is_user { "user" } else { "assistant" },
            "model": "claude",
            "content": [{"type": "text", "text": says}],
        },
    })
}

/// A call that starts a subagent.
fn call(id: &str, parent: &str, at: &str, call: &str) -> Value {
    let mut entry = entry(id, parent, at, "");
    entry["message"]["content"] =
        json!([{"type": "tool_use", "id": call, "name": "Agent", "input": {"prompt": "Look."}}]);
    entry
}

/// The output of such a call, which says which subagent it started.
fn output(id: &str, parent: &str, at: &str, call: &str, agent: &str) -> Value {
    let mut entry = entry(id, parent, at, "");
    let says = format!("Started.\nagentId: {agent}");
    entry["message"]["content"] =
        json!([{"type": "tool_result", "tool_use_id": call, "content": says}]);
    entry
}

/// What a subagent was given to do.
fn brief(id: &str, parent: &str, at: &str) -> Value {
    let mut entry = entry(id, parent, at, "go");
    entry["isSidechain"] = json!(true);
    entry["brief"] = json!("go");
    entry
}

/// A message from an agent that is named `from`.
fn report(id: &str, parent: &str, at: &str, from: &str, says: &str) -> Value {
    let mut entry = entry(id, parent, at, says);
    entry["origin"] = json!({"kind": "peer", "name": from});
    entry
}

fn stored_id(entry: &str) -> Id {
    id("item", &["claude", entry])
}

/// The items of a segment, turn by turn, each by the word it says.
fn said(segment: &core::Segment) -> Vec<Vec<&str>> {
    let word = |item: &core::Item| item.content.rfind(' ').map_or(0, |space| space + 1);
    (segment.turns.iter())
        .map(|turn| turn.items.iter().map(|i| &i.content[word(i)..]).collect())
        .collect()
}

fn stack(shape: &Shape) -> &[core::Segment] {
    &shape.thread.branches[MAIN].stack
}

const EARLY: &str = "2026-01-01T00:00:00Z";
/// After any session was attached, which happens now.
const LATE: &str = "2999-01-01T00:00:00Z";
const LATER: &str = "2999-01-02T00:00:00Z";
const LAST: &str = "2999-01-03T00:00:00Z";

/// The thread gets both at once, and their names are in the other order.
#[test]
fn sidethreads_are_in_the_order_in_which_they_were_started() {
    let stored = Stored::new();
    let at = |minute: u32| format!("2026-01-01T00:0{minute}:00Z");
    stored.agent("z", "one", &[brief("u8", "", &at(2))]);
    stored.agent("a", "two", &[brief("u9", "", &at(4))]);
    stored.attach(
        "s1",
        &[
            entry("u1", "", &at(0), "go"),
            call("k1", "u1", &at(1), "one"),
            call("k2", "k1", &at(3), "two"),
        ],
    );
    let shape = stored.shape();
    let sidethreads = shape.thread.sidethreads.iter();
    let names: Vec<&str> = sidethreads
        .map(|s| shape.name(s.segment.session_id))
        .collect();
    assert_eq!(names, ["claude z", "claude a"], "{shape}");
}

#[test]
fn a_session_is_a_segment_with_its_turns() {
    let stored = Stored::new();
    stored.attach(
        "s1",
        &[
            entry("u1", "", EARLY, "one"),
            entry("a1", "u1", EARLY, "two"),
            entry("u2", "a1", LATE, "three"),
        ],
    );
    let shape = stored.shape();
    let [segment] = stack(&shape) else {
        panic!("{shape}")
    };
    assert_eq!(said(segment), [vec!["one", "two"], vec!["three"]]);
    assert_eq!(segment.state, State::Open);
    assert_eq!(shape.misfits, []);
    assert_eq!(shape, stored.shape(), "the ids are the same each time");
}

#[test]
fn a_new_session_folds_and_the_older_one_is_closed() {
    let stored = Stored::new();
    let mut first = vec![
        entry("u1", "", EARLY, "one"),
        entry("a1", "u1", LATE, "two"),
    ];
    stored.attach("s1", &first);
    stored.attach("s2", &[entry("u2", "", LATER, "three")]);
    first.push(entry("u3", "a1", LAST, "four"));
    first.push(entry("a3", "u3", LAST, "five"));
    stored.sync("s1", &first);
    let shape = stored.shape();
    let [older, newer] = stack(&shape) else {
        panic!("{shape}")
    };
    assert_eq!(
        (older.state, said(older)),
        (State::Ended, vec![vec!["one", "two"]])
    );
    assert_eq!(
        (newer.state, said(newer)),
        (State::Open, vec![vec!["three"]])
    );
    let [misfit] = &shape.misfits[..] else {
        panic!("{shape}")
    };
    assert_eq!((misfit.act, misfit.why), (Act::AddTurn, Why::Closed));
    assert_eq!(misfit.left_out, [3, 4]);
}

#[test]
fn a_rewind_leaves_out_what_it_left_behind() {
    let stored = Stored::new();
    stored.attach(
        "s1",
        &[
            entry("u1", "", EARLY, "one"),
            entry("a1", "u1", EARLY, "two"),
            entry("u2", "a1", EARLY, "gone"),
            entry("a2", "u2", EARLY, "too"),
            entry("u3", "a1", EARLY, "three"),
            // It follows the first turn too, but the session has gone on.
            entry("u4", "a1", EARLY, "late"),
            entry("a3", "u3", EARLY, "four"),
        ],
    );
    let shape = stored.shape();
    let [segment] = stack(&shape) else {
        panic!("{shape}")
    };
    assert_eq!(said(segment), [["one", "two"], ["three", "four"]]);
    let misfits: Vec<_> = (shape.misfits.iter())
        .map(|m| (m.why, m.item, m.left_out.clone()))
        .collect();
    assert_eq!(
        misfits,
        [(Why::Rewind, 4, vec![2, 3]), (Why::Late, 5, vec![5])]
    );
    let spots: Vec<_> = shape.misfits.iter().map(|m| m.spot).collect();
    let after = |entry| Some(Spot::After(id("item", &["claude", entry])));
    assert_eq!(spots, [after("a1"), after("u3")]);
}

#[test]
fn what_the_store_got_late_is_where_it_was_said() {
    let stored = Stored::new();
    stored.attach(
        "s1",
        &[
            entry("u1", "", EARLY, "one"),
            entry("a1", "u1", EARLY, "two"),
            entry("u2", "a1", EARLY, "gone"),
            entry("u3", "a1", LATER, "five"),
            entry("a3", "u3", LAST, "six"),
        ],
    );
    // What a sync added that knew more than the ones before it: two items said between `u2` and `u3`.
    let late = |seq, parent, says| {
        let row = json!({
            "seq": seq, "parent": parent, "harness": "claude", "session": "s1", "entry": says,
            "ts": LATE, "kind": "work", "content": {"from": "a", "text": says},
        });
        format!("{row}\n")
    };
    let file = stored.store.existing("t").unwrap().dir().join(ITEMS);
    let items = fs::read_to_string(&file).unwrap();
    fs::write(&file, items + &late(5, 1, "three") + &late(6, 5, "four")).unwrap();

    let shape = stored.shape();
    let [segment] = stack(&shape) else {
        panic!("{shape}")
    };
    let turns = [
        vec!["one", "two"],
        vec!["three"],
        vec!["four"],
        vec!["five", "six"],
    ];
    assert_eq!(said(segment), turns);
    let misfits: Vec<_> = (shape.misfits.iter())
        .map(|m| (m.why, m.left_out.clone()))
        .collect();
    assert_eq!(misfits, [(Why::Rewind, vec![2])]);
}

#[test]
fn a_fork_is_a_sidethread_linked_from_its_brief_and_to_its_report() {
    let stored = Stored::new();
    stored.agent(
        "found",
        "call",
        &[
            call("c1", "", LATE, "call"),
            output("uc2", "c1", LATE, "call", "found"),
            brief("ub", "uc2", LATE),
            entry("d1", "ub", LATE, "it is there"),
        ],
    );
    // One that no call started.
    stored.agent("lost", "other", &[brief("ul", "", LATE)]);
    stored.attach(
        "s1",
        &[
            entry("u1", "", LATE, "one"),
            call("k1", "u1", LATE, "call"),
            output("uo", "k1", LATE, "call", "found"),
            report("ur", "uo", LATER, "fork", "it is there"),
        ],
    );

    let shape = stored.shape();
    let [sidethread] = &shape.thread.sidethreads[..] else {
        panic!("{shape}")
    };
    let id = stored_id;
    assert_eq!(said(&sidethread.segment), [["go", "there"]]);
    assert_eq!(
        sidethread.links,
        [(id("k1"), id("ub")), (id("d1"), id("ur"))]
    );
    let misfits: Vec<_> = (shape.misfits.iter())
        .map(|m| (m.why, m.item, m.left_out.clone()))
        .collect();
    assert_eq!(
        misfits,
        [(Why::Copied, 2, vec![0, 1]), (Why::NoCaller, 0, vec![0])]
    );
    let spots: Vec<_> = shape.misfits.iter().map(|m| m.spot).collect();
    assert_eq!(spots, [Some(Spot::Before(id("ub"))), None]);
}

#[test]
fn a_report_is_linked_to_the_one_of_two_alike_that_says_its_words() {
    let stored = Stored::new();
    stored.agent(
        "outer",
        "call",
        &[
            brief("ub", "", LATE),
            entry("b1", "ub", LATE, "done"),
            call("k2", "b1", LATE, "nested"),
            output("uo2", "k2", LATE, "nested", "inner"),
            report("ur2", "uo2", LATER, "Look", "it is red"),
            entry("b2", "ur2", LATER, "it is blue"),
        ],
    );
    // The store has no caller for it, since the session did not call it.
    stored.agent(
        "inner",
        "nested",
        &[
            brief("un", "", LATE),
            entry("n1", "un", LATE, "done"),
            entry("n2", "n1", LATE, "it is red"),
        ],
    );
    stored.attach(
        "s1",
        &[
            entry("u1", "", LATE, "one"),
            call("k1", "u1", LATE, "call"),
            output("uo1", "k1", LATE, "call", "outer"),
            report("ur1", "uo1", LAST, "Look", "it is blue"),
            // Both said this.
            report("ur3", "ur1", LAST, "Look", "done"),
        ],
    );

    let shape = stored.shape();
    let links: Vec<_> = (shape.thread.sidethreads.iter())
        .map(|sidethread| &sidethread.links[..])
        .collect();
    let id = stored_id;
    assert_eq!(
        links,
        [
            [(id("k1"), id("ub")), (id("b2"), id("ur1"))],
            [(id("k2"), id("un")), (id("n2"), id("ur2"))],
        ]
    );
    let misfits: Vec<_> = shape.misfits.iter().map(|m| (m.why, m.item)).collect();
    assert_eq!(misfits, [(Why::NoReporter, 4)]);
}

#[test]
fn a_session_attached_after_a_report_has_its_link() {
    let stored = Stored::new();
    stored.agent(
        "early",
        "call",
        &[brief("ub", "", EARLY), entry("b1", "ub", EARLY, "found")],
    );
    stored.attach(
        "s1",
        &[
            entry("u1", "", EARLY, "one"),
            call("k1", "u1", EARLY, "call"),
            output("uo", "k1", EARLY, "call", "early"),
            report("ur", "uo", EARLY, "fork", "found"),
            entry("u2", "ur", LATE, "two"),
        ],
    );
    let shape = stored.shape();
    let [sidethread] = &shape.thread.sidethreads[..] else {
        panic!("{shape}")
    };
    let id = stored_id;
    assert_eq!(
        sidethread.links,
        [(id("k1"), id("ub")), (id("b1"), id("ur"))]
    );
    assert_eq!(shape.misfits, []);
}
