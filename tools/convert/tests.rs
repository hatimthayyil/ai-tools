//! The conversion of a memory with what a real one may not have: a tree that was dropped, one that is being
//! built, and summaries that are out of date. That all is the same afterwards the conversion proves itself.

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use ai_server::{
    api::{Line, NewNote, Note, NoteId, Place, Run, SummaryId, TreeChange, Trees, Writer},
    client::Client,
    server::Server,
    summaries::{Retry, Setup},
};
use ai_tools::{
    memory::{Kind, Message, Node, old::State},
    server,
    settings_file::Homes,
    summariser::Who,
    tree::Coord,
};
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::{
    convert,
    memory::{Files, LIMIT, Outcome, add_notes},
    remove_leftovers,
    under_way::UnderWay,
};

/// Files, and a store that is empty.
struct Case {
    client: Client,
    /// How many times the server began to call a model.
    calls: Arc<AtomicUsize>,
    homes: Homes,
    _server: Server,
    _folder: TempDir,
}

const NOTES: u64 = 9;

fn who(agent: &str) -> Who {
    Who {
        agent: agent.to_owned(),
        ..Who::default()
    }
}

/// A tree over the notes: every note, and over them summaries by `agent`, but for those of `without`.
fn tree(agent: &str, without: &[Coord], stale: &[Coord]) -> BTreeMap<Coord, Node> {
    let coords = (0..4).flat_map(|l| (0..NOTES >> l).map(move |i| Coord::new(l, i)));
    let node = |c: Coord| {
        let (who, text) = match c.l {
            // As ai wrote it when notes stood among other messages.
            0 if c.i == 2 => (Who::default(), format!("note: {}", text(c.i))),
            0 => (Who::default(), text(c.i)),
            _ => (who(agent), format!("{c} by {agent}")),
        };
        let node = Node {
            ts: "20260301T000000Z".to_owned(),
            origin: "0LD".to_owned(),
            who,
            stale: stale.contains(&c),
            text,
        };
        (c, node)
    };
    coords.filter(|c| !without.contains(c)).map(node).collect()
}

fn text(number: u64) -> String {
    format!("Note {number}: {}", "é".repeat(300))
}

fn note(number: u64) -> Message {
    Message {
        ts: format!("2026020{}T101112Z", 1 + number / 3),
        // From another machine of the user's.
        origin: ["0LD", "ELSE_1"][(number % 2) as usize].to_owned(),
        who: who("codex"),
        ..Message::new(Kind::Note, &text(number))
    }
}

/// The memory's files, as ai 0.21 wrote them.
fn write_files(homes: &Homes, trees: &BTreeMap<u64, BTreeMap<Coord, Node>>, state: &State) {
    let root = homes.repo.join("memory");
    fs::create_dir_all(root.join("trees")).unwrap();
    fs::write(root.join("format"), "4\n").unwrap();
    write_lines(&root.join("notes.jsonl"), (0..NOTES).map(note_line));
    for (number, tree) in trees {
        let put = |(c, node): (&Coord, &Node)| {
            json!({
                "op": "put", "l": c.l, "i": c.i, "ts": node.ts, "origin": node.origin,
                "agent": node.who.agent, "stale": node.stale, "text": node.text,
            })
        };
        let path = root.join(format!("trees/{number}.jsonl"));
        write_lines(&path, tree.iter().map(put));
    }
    let state = json!({"current": state.current, "building": state.building, "last": state.last});
    fs::write(root.join("state"), state.to_string()).unwrap();
}

fn note_line(number: u64) -> Value {
    let note = note(number);
    json!({
        "n": number, "ts": note.ts, "kind": "note", "origin": note.origin, "agent": note.who.agent,
        "text": note.text,
    })
}

fn write_lines(path: &Path, lines: impl Iterator<Item = Value>) {
    let lines = lines.map(|line| format!("{line}\n"));
    fs::write(path, lines.collect::<String>()).unwrap();
}

fn case(trees: BTreeMap<u64, BTreeMap<Coord, Node>>, state: State) -> Case {
    let folder = TempDir::new().unwrap();
    let homes = Homes::at(folder.path());
    write_files(&homes, &trees, &state);
    let calls = Arc::new(AtomicUsize::new(0));
    let its = calls.clone();
    let summaries = Setup {
        is_automatic: Box::new(|| Ok(true)),
        make: Box::new(move || {
            its.fetch_add(1, Ordering::SeqCst);
            Err(anyhow!("no model"))
        }),
        retry: Retry::default(),
    };
    Case {
        client: Client::new(&homes.machine).unwrap(),
        _server: server::start_with(&homes, summaries).unwrap(),
        calls,
        homes,
        _folder: folder,
    }
}

/// Tree 1 is current, 2 was dropped, 3 is an older one, and 4 is being built.
fn odd() -> Case {
    let missing = [Coord::new(2, 1), Coord::new(3, 0)];
    let stale = [Coord::new(1, 0), Coord::new(2, 0), Coord::new(3, 0)];
    let trees = [
        (1, tree("first", &[], &[])),
        (3, tree("third", &missing, &[])),
        (4, tree("first", &[], &stale)),
    ];
    let state = State {
        current: 1,
        building: Some(4),
        last: 4,
    };
    case(trees.into(), state)
}

impl Case {
    fn files(&self) -> Files {
        Files::open(&self.homes).unwrap().unwrap()
    }

    fn convert(&self) -> Result<Outcome> {
        convert(&self.homes, &self.files(), &self.client)
    }

    /// All that the store tells of the notes that were brought and of the summaries over them, but which device
    /// added them.
    fn told(&self) -> (Vec<Note>, Trees, Vec<Vec<Option<Line>>>) {
        let mut notes = self.client.notes(LIMIT).unwrap();
        notes.retain(|note| note.origin.is_some());
        notes.iter_mut().for_each(|note| note.device.clear());
        let mut trees = self.client.trees(LIMIT).unwrap();
        // The server makes the first tree, with the first note.
        let first = trees.trees.iter_mut().filter(|tree| tree.number == 1);
        first.for_each(|tree| tree.id = None);
        let runs: Vec<Run> = (0..4)
            .flat_map(|l| (0..NOTES >> l).map(move |i| Coord::new(l, i).into()))
            .collect();
        let lines = |number| {
            let mut lines = self
                .client
                .lines(Some(number), runs.clone(), LIMIT)
                .unwrap();
            for summary in lines
                .iter_mut()
                .flatten()
                .flat_map(|line| &mut line.summary)
            {
                summary.device.clear();
            }
            lines
        };
        let lines = trees.trees.iter().map(|tree| lines(tree.number)).collect();
        (notes, trees, lines)
    }

    /// As an agent does that the user did not think of.
    fn add_own_note(&self) {
        let own = NewNote {
            id: NoteId::new(),
            text: "of the store".to_owned(),
            writer: Writer::default(),
            place: Place::default(),
            time: None,
            origin: None,
        };
        self.client.add_notes(vec![own], LIMIT).unwrap();
    }

    fn records(&self) -> u64 {
        self.client.status(LIMIT).unwrap().store.records
    }
}

#[test]
fn a_second_run_adds_nothing_but_the_notes_that_came_since() {
    let case = odd();
    case.convert().unwrap();
    let (told, records) = (case.told(), case.records());
    let trees = told.1.trees.iter();
    let numbers: Vec<_> = trees.map(|tree| (tree.number, tree.stale)).collect();
    assert_eq!(numbers, [(1, 0), (3, 0), (4, 3)]);
    case.convert().unwrap();
    assert_eq!((case.told(), case.records()), (told, records));

    let notes = case.homes.repo.join("memory/notes.jsonl");
    write_lines(&notes, (0..=NOTES).map(note_line));
    case.convert().unwrap();
    assert_eq!(case.told().0.len(), 10);
    assert_eq!(case.records(), records + 1);
}

/// A run can end at any request: the store then lacks trees, or a part of one. An agent may write a note
/// before the next run, and that must not have a model write what the files have.
#[test]
fn a_run_that_broke_off_is_finished_by_the_next() {
    let whole = odd();
    whole.convert().unwrap();
    for requests in 0..=4 {
        for is_noted in [false, true] {
            let case = odd();
            let files = case.files();
            let change = |change| {
                case.client.change_tree(change, LIMIT).unwrap();
            };
            UnderWay::begin(&case.homes, &case.client, true).unwrap();
            if requests > 0 {
                add_notes(&files, &case.client, 0).unwrap();
            }
            if requests > 1 {
                change(TreeChange::New(files.tree_id(2)));
            }
            if requests > 2 {
                change(TreeChange::Drop(2));
                change(TreeChange::New(files.tree_id(3)));
            }
            if requests > 3 {
                let some = files.new_summaries(3).unwrap()[..2].to_vec();
                case.client.add_summaries(3, some, LIMIT).unwrap();
            }
            drop(files);
            if requests > 0 && is_noted {
                case.add_own_note();
            }
            case.convert().unwrap();
            assert_eq!(case.told(), whole.told(), "after {requests}");
            assert_eq!(case.calls.load(Ordering::SeqCst), 0);
            assert!(!case.client.summarising(None, LIMIT).unwrap().is_paused);
        }
    }
}

/// Else a plain copy of the notes stays on the disk.
#[test]
fn what_a_killed_run_left_of_its_temporary_store_is_removed() {
    let case = odd();
    let machine = &case.homes.machine;
    let left = machine.join("convert-rehearsal-x1");
    fs::create_dir_all(left.join(".ai")).unwrap();
    fs::write(left.join(".ai/store.db"), "notes").unwrap();
    // Of a run that is to be finished, which is no temporary store.
    UnderWay::begin(&case.homes, &case.client, true).unwrap();
    let removed = remove_leftovers(&case.homes, &case.files()).unwrap();
    assert_eq!(removed, std::slice::from_ref(&left));
    assert!(!left.exists() && machine.join("convert.json").exists());
    assert!(machine.join("store.db").exists());
}

/// It tells how to get to a store that can take them.
#[test]
fn a_store_with_other_notes_is_left_alone() {
    let case = odd();
    case.add_own_note();
    let records = case.records();
    let refused = case.convert().unwrap_err().to_string();
    assert!(refused.contains("Move "), "{refused}");
    assert_eq!(case.records(), records);
}

/// The proof is all that tells the user that the files can be put away.
#[test]
fn a_summary_that_differs_fails_the_conversion() {
    let case = odd();
    case.convert().unwrap();
    let summaries = case.files().new_summaries(1).unwrap();
    let over_two = summaries.into_iter().find(|its| its.run.count == 2);
    let mut other = over_two.unwrap();
    other.text = "another".to_owned();
    let add = |other| case.client.add_summaries(1, vec![other], LIMIT);
    add(other.clone()).expect_err("its id is of the one that is there");
    other.id = SummaryId::new();
    add(other).unwrap();
    // As if the run had been cut short before its proof.
    UnderWay::begin(&case.homes, &case.client, true).unwrap();
    let failed = format!("{:#}", case.convert().unwrap_err());
    let what = "The text of 0+2 in tree 1 differs";
    assert!(
        failed.contains(what) && failed.contains("ai memory resume"),
        "{failed}"
    );
    assert!(case.client.summarising(None, LIMIT).unwrap().is_paused);
}
