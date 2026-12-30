//! The user's memory, as clients of a server add to it and read it.

use std::{path::Path, thread, time::Duration};

use ai_server::{
    Snapshots,
    api::{NewNote, NoteId, Place, Run, Writer},
    client::{Client, Error},
    server::{self, Server},
    summaries::Setup,
};
use tempfile::TempDir;

const LIMIT: Duration = Duration::from_secs(30);

fn start(folder: &Path) -> Server {
    let snapshots = Snapshots {
        folder: folder.join("export"),
        every: Duration::from_secs(60 * 60),
    };
    server::start(folder, "1.0.0", snapshots, Setup::none()).unwrap()
}

fn note(text: impl Into<String>) -> NewNote {
    NewNote {
        id: NoteId::new(),
        text: text.into(),
        writer: Writer::default(),
        place: Place::default(),
        time: None,
        origin: None,
    }
}

/// Two notes that got one number would hide one of them, and a number that changed would lead an agent to
/// another note.
#[test]
fn notes_of_several_clients_each_have_a_number_that_stays() {
    let folder = TempDir::new().unwrap();
    let server = start(folder.path());
    let add = |client: usize| {
        let its = Client::new(folder.path()).unwrap();
        let add = |k: usize| {
            let new = note(format!("note {k} of {client}"));
            let numbers = its.add_notes(vec![new.clone()], LIMIT).unwrap();
            (numbers[0], new)
        };
        (0..10).map(add).collect::<Vec<_>>()
    };
    let mut added: Vec<_> = thread::scope(|scope| {
        let clients: Vec<_> = (0..6)
            .map(|client| scope.spawn(move || add(client)))
            .collect();
        let of = clients.into_iter().flat_map(|its| its.join().unwrap());
        of.collect()
    });
    added.sort_by_key(|(number, _)| *number);

    let client = Client::new(folder.path()).unwrap();
    let kept = client.notes(LIMIT).unwrap();
    let told: Vec<_> = added
        .iter()
        .map(|(n, new)| (*n, new.text.clone()))
        .collect();
    let read: Vec<_> = kept
        .iter()
        .map(|note| (note.number, note.text.clone()))
        .collect();
    assert_eq!(read, told);
    assert!((0..60).eq(kept.iter().map(|note| note.number)));
    assert!(kept.is_sorted_by_key(|note| note.time));

    // The answer to a note got lost, and its client sends it again.
    let (number, new) = &added[7];
    let again = client.add_notes(vec![new.clone(), note("one more")], LIMIT);
    assert_eq!(again.unwrap(), [*number, 60]);
    let other = NewNote {
        text: "another".to_owned(),
        ..new.clone()
    };
    let refused = client.add_notes(vec![note("with it"), other], LIMIT);
    assert!(matches!(refused, Err(Error::Refused { .. })), "{refused:?}");
    // A note of another has come first.
    client
        .add_notes_from(60, vec![note("late")], LIMIT)
        .unwrap_err();

    let all = || {
        let runs =
            (0..7).flat_map(|power| (0..61 >> power).map(move |at| (at << power, 1 << power)));
        let runs = runs.map(|(first, count)| Run { first, count }).collect();
        let lines = client.lines(None, runs, LIMIT).unwrap();
        (
            client.memory(None, LIMIT).unwrap(),
            client.notes(LIMIT).unwrap(),
            lines,
        )
    };
    let before = all();
    assert_eq!(before.0.notes, 61);
    server.stop().unwrap();
    let _server = start(folder.path());
    assert_eq!(all(), before);
}
