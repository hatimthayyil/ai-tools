//! What a thread's sessions say, told over a real socket from the database and the archive.

mod common;

use std::{
    fs,
    sync::{atomic::Ordering::SeqCst, mpsc},
    thread,
    time::{Duration, Instant},
};

use ai_server::{
    api::{
        Changes, HarnessOperation, ItemId, Items, NewSession, OnThread, Operation, Point, Portion,
        Says, SegmentId, SessionId, SidethreadId, ThreadId,
    },
    client::{Client, Error},
};
use common::{LIMIT, Place, on, says, time};
use jiff::Timestamp;

/// Everything at an address, in answers of `most` bytes, none of which has more unless it is of one item.
fn all_at(here: &Place, thread: ThreadId, at: &str, most: Option<usize>) -> Vec<(Timestamp, Says)> {
    let mut told = Vec::new();
    let mut from = None;
    loop {
        let portion = Portion { from, most };
        let at = at.parse().unwrap();
        let Items { items, rest } = here.client.items_at(thread, at, portion, LIMIT).unwrap();
        let length = serde_json::to_string(&items).unwrap().len() - items.len() - 1;
        let limit = most.unwrap_or(4 << 20).min(4 << 20);
        assert!(length <= limit || items.len() == 1, "{length} of {limit}");
        told.extend(
            items
                .into_iter()
                .map(|item| (item.time.unwrap(), item.says)),
        );
        if rest.is_none() {
            return told;
        }
        from = rest;
    }
}

/// Lines cross the archive's blocks, and an entry has several parts. An item that was left out or given twice
/// where one answer ends, or told from another's line, would be shown as what was said.
#[test]
fn a_branch_is_told_whole_in_any_number_of_answers_and_each_item_by_its_own_line() {
    let mut here = Place::new();
    let mut lines = Vec::new();
    for nth in 0..45 {
        for session in ["a", "b"] {
            let parts = ["U", "t", "ttt"][nth % 3];
            let line = format!("{session}{nth} {parts} {}", "said ".repeat(nth * 399));
            here.write(session, &format!("{line}\n"));
            lines.push((session, parts, line));
            if nth % 5 == 4 {
                here.ingest(session);
            }
        }
    }
    let of = |session: &str| {
        let mut offset = 3;
        let mut said = Vec::new();
        for (_, parts, line) in lines.iter().filter(|(its, ..)| *its == session) {
            let parts = parts.chars().enumerate();
            said.extend(parts.map(|(nth, part)| (time(offset), says(line, nth, part))));
            offset += line.len() as u64 + 1;
        }
        said
    };
    let threads = ["a", "b"].map(|session| (here.attach(session), of(session)));
    here.restart();
    for (thread, said) in &threads {
        for most in [None, Some(300_000)] {
            assert!(all_at(&here, *thread, "b0", most) == *said, "{most:?}");
        }
        // A turn has an item of its first line, one of its second and three of its third.
        assert!(all_at(&here, *thread, "b0.10", Some(0)) == said[50..55]);
        assert!(all_at(&here, *thread, "b0.3+10", None) == said[15..65]);
    }

    // Of pictures little is told, and all their lines are read.
    for nth in 0..40 {
        here.write("p", &format!("p{nth} U\n"));
        let line = format!("{nth} p {}\n", "said ".repeat(100_000));
        here.write("p", &line);
    }
    here.ingest("p");
    let pictures = here.attach("p");
    let at = "b0".parse().unwrap();
    let first = here
        .client
        .items_at(pictures, at, Portion::default(), LIMIT);
    let first = first.unwrap();
    let length = first.items.len();
    assert!(
        (60..68).contains(&length) && first.rest.is_some(),
        "{length}"
    );
    let told: Vec<_> = all_at(&here, pictures, "b0", None)
        .into_iter()
        .map(|(_, says)| says)
        .collect();
    let said = (0..40).flat_map(|nth| [says(&format!("p{nth} U"), 0, 'U'), says("", 0, 'p')]);
    assert_eq!(told, said.collect::<Vec<_>>());

    let [(one, _), (other, _)] = &threads;
    let first = |thread: &ThreadId| -> ItemId {
        let thread = here.client.thread(*thread, LIMIT).unwrap();
        thread.branches[0].stack[0].turns[0].items[0]
    };
    let portion = Portion {
        from: Some(first(other)),
        most: None,
    };
    let at = "b0".parse().unwrap();
    let refused = here.client.items_at(*one, at, portion, LIMIT).unwrap_err();
    assert!(
        matches!(&refused, Error::Refused { status, .. } if status.as_u16() == 404),
        "{refused}"
    );
}

/// Else one line that the disk lost would hide all that is at an address with it.
#[test]
fn an_item_whose_line_the_archive_lost_is_told_as_unknown_among_the_others() {
    let here = Place::new();
    for line in ["a U\n", "b U\n"] {
        here.write("s", line);
        here.ingest("s");
    }
    let thread = here.attach("s");
    let archive = ai_server::archive_path(here.folder.path());
    let folder = fs::read_dir(archive)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir());
    let file = fs::read_dir(folder.unwrap()).unwrap().next().unwrap();
    let file = fs::File::options()
        .write(true)
        .open(file.unwrap().path())
        .unwrap();
    file.set_len(file.metadata().unwrap().len() - 1).unwrap();
    let at = "b0".parse().unwrap();
    let told = here.client.items_at(thread, at, Portion::default(), LIMIT);
    let [first, second] = &told.unwrap().items[..] else {
        panic!("it has two items");
    };
    assert_eq!(first.says, says("a U", 0, 'U'));
    assert!(
        second.says == Says::Unknown && second.notes[0].contains("lost"),
        "{second:?}"
    );
}

/// Whoever goes on with a thread does so in the folder that is told here. A session or a folder of another
/// thread would have them work in the wrong one, and no fault of the archive may hide the thread, or a folder
/// that is told before the fault.
#[test]
fn a_thread_tells_its_own_latest_session_and_the_folder_that_it_began_in() {
    let mut here = Place::new();
    let long = |length: usize| "said ".repeat(length / 5);
    for (session, before) in [
        ("a", String::new()),
        ("b", String::new()),
        ("c", String::new()),
        ("subagent", String::new()),
        ("long", long(3 << 20)),
        ("too-long", long(5 << 20)),
    ] {
        here.write(session, &format!("{session}1 U {before}\n"));
        here.ingest(session);
        // In another block of the archive.
        let folders = format!("{session}2 t /{session}\n{session}3 t /later\n");
        here.write(session, &folders);
        here.ingest(session);
    }
    let latest = |here: &Place, thread: ThreadId| {
        let latest = here.client.thread(thread, LIMIT).unwrap().latest_session;
        latest.map(|its| {
            let folder = its.folder.map(|folder| folder.to_str().unwrap().to_owned());
            (its.id, its.harness, folder)
        })
    };
    let told = |id: SessionId, folder: Option<&str>| {
        let folder = folder.map(str::to_owned);
        Some((id, "made-up".to_owned(), folder))
    };
    let of = |here: &Place, session: &str| told(here.id_of(session), Some(&format!("/{session}")));

    let [one, other, third, fourth] = ["a", "b", "long", "too-long"].map(|its| here.attach(its));
    assert_eq!(latest(&here, one), of(&here, "a"));
    assert_eq!(latest(&here, third), of(&here, "long"));
    let without = told(here.id_of("too-long"), None);
    assert_eq!(latest(&here, fourth), without);
    here.open(one, here.id_of("c"));
    assert_eq!(latest(&here, one), of(&here, "c"));
    // Nobody goes on in the session of a subagent, though its segment is opened after.
    let branches = here.client.thread(one, LIMIT).unwrap().branches;
    let sidethread = OnThread::StartSidethread {
        session: here.id_of("subagent"),
        sender: branches[0].stack[0].turns[0].items[0],
        sidethread: SidethreadId::new(),
        segment: SegmentId::new(),
    };
    let start = vec![on(one, sidethread)];
    here.client.operate(start, LIMIT).unwrap();
    assert_eq!(latest(&here, one), of(&here, "c"));

    // One that was not read has no folder. With its segment gone it is none of the thread's.
    let id = SessionId::new();
    let unread = Operation::Harness(HarnessOperation::BeginSession(NewSession {
        id,
        harness: "made-up".to_owned(),
        key: "unread".to_owned(),
    }));
    here.client.operate(vec![unread], LIMIT).unwrap();
    let branch = here.open(one, id);
    assert_eq!(latest(&here, one), told(id, None));
    let fold = on(one, OnThread::FoldBranch { branch });
    here.client.operate(vec![fold], LIMIT).unwrap();
    here.restart();
    assert_eq!(latest(&here, one), of(&here, "c"));
    assert_eq!(latest(&here, other), of(&here, "b"));
    assert_eq!(latest(&here, here.new_thread()), None);

    here.write("cut", "cut1 U /cut\n");
    here.ingest("cut");
    here.write("cut", "cut2 t\n");
    here.ingest("cut");
    let cut = here.attach("cut");
    let archive = ai_server::archive_path(here.folder.path());
    let folders = fs::read_dir(archive)
        .unwrap()
        .map(|its| its.unwrap().path());
    let files: Vec<_> = folders
        .filter(|path| path.is_dir())
        .flat_map(|folder| fs::read_dir(folder).unwrap())
        .map(|file| file.unwrap().path())
        .collect();
    // The last block of each is lost, and those before it are sound.
    for file in &files {
        let file = fs::File::options().write(true).open(file).unwrap();
        file.set_len(file.metadata().unwrap().len() - 1).unwrap();
    }
    assert_eq!(latest(&here, cut), of(&here, "cut"));
    assert_eq!(latest(&here, one), told(here.id_of("c"), None));
    // Something is in the way of each, which does not say that it is lost.
    for file in &files {
        fs::remove_file(file).unwrap();
        fs::create_dir(file).unwrap();
    }
    assert_eq!(latest(&here, cut), told(here.id_of("cut"), None));
}

/// The threads that changed, and the point to ask from next.
fn changes(client: &Client, since: Option<&Point>, wait: u64) -> (Vec<ThreadId>, Point) {
    let wait = Duration::from_secs(wait);
    let Changes { point, threads, .. } = client.changes(since, wait, LIMIT).unwrap();
    (threads.into_iter().map(|its| its.id).collect(), point)
}

/// A change that came as a client was about to wait, or between its point and its answer, would stay hidden.
#[test]
fn whoever_waits_for_changes_misses_none_while_a_session_is_read() {
    const LINES: usize = 200;
    let here = Place::new();
    for session in ["s", "other"] {
        here.write(session, "u U\n");
        here.ingest(session);
    }
    let (_, start) = changes(&here.client, None, 0);
    let [thread, other] = ["s", "other"].map(|session| here.attach(session));
    let (told, attached) = changes(&here.client, Some(&start), 0);
    assert_eq!(told, [thread, other]);

    // A reading that fails records nothing, and so no change either.
    here.errs.store(true, SeqCst);
    here.write("s", "x tt\n");
    here.ingest_to("s", None).unwrap_err();
    here.errs.store(false, SeqCst);
    assert_eq!(changes(&here.client, Some(&attached), 0).0, []);

    // The next line is added once the last was told of, as it would make up for a wake-up that was missed.
    // Whoever missed one is told of the change all the same, once the wait is over.
    const WAIT: u64 = 30;
    let (tells, told_of) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(|| {
            let tells = tells;
            let client = Client::new(here.folder.path()).unwrap();
            let mut point = attached.clone();
            for nth in 0..LINES {
                // So that a change comes now before the request, now amid it, and now during the wait.
                thread::sleep(Duration::from_micros(50 * nth as u64));
                let asked = Instant::now();
                let (told, next) = changes(&client, Some(&point), WAIT);
                let waited = asked.elapsed();
                assert_eq!(told, [thread]);
                assert!(waited.as_secs() < WAIT, "change {nth} did not wake it");
                let told = client.thread(thread, LIMIT).unwrap();
                let items = &told.branches[0].stack[0].turns[0].items;
                assert_eq!(items.len(), nth + 4);
                point = next;
                tells.send(()).unwrap();
            }
        });
        for nth in 0..LINES {
            here.write("s", &format!("i{nth} t\n"));
            here.ingest("s");
            told_of.recv().expect("it is told of each change");
        }
    });
}

/// A point that is taken for one of another log would hide what changed in this one, and whoever is not told
/// that it is none of this would go on showing threads that are not there.
#[test]
fn a_point_holds_over_a_restart_and_not_for_another_store() {
    let mut here = Place::new();
    for session in ["s", "t"] {
        here.write(session, "u U\n");
        here.ingest(session);
    }
    here.attach("s");
    let (_, point) = changes(&here.client, None, 0);
    here.restart();
    assert_eq!(
        changes(&here.client, Some(&point), 0),
        (vec![], point.clone())
    );

    here.attach("t");
    let (_, later) = changes(&here.client, None, 0);
    // It has as many operations as this one had at the first point, and fewer than at the later.
    let other = Place::new();
    other.write("s", "u U\n");
    other.ingest("s");
    let second = other.attach("s");
    let empty = Place::new();
    let wait = Duration::from_secs(60);
    for (store, here, threads) in [
        (&other, &point, vec![second]),
        (&other, &later, vec![second]),
        (&empty, &point, vec![]),
    ] {
        let asked = Instant::now();
        let told = store.client.changes(Some(here), wait, LIMIT).unwrap();
        assert!(told.is_whole && asked.elapsed() < wait, "{told:?}");
        let ids: Vec<_> = told.threads.iter().map(|its| its.id).collect();
        assert_eq!(ids, threads);
        let next = store
            .client
            .changes(Some(&told.point), Duration::ZERO, LIMIT);
        let next = next.unwrap();
        assert_eq!((next.is_whole, next.threads), (false, vec![]));
    }
}

/// A server waits for the requests in flight, and is stopped by force if they take long.
#[test]
fn a_server_that_stops_answers_who_waits_for_changes() {
    let mut here = Place::new();
    let (_, point) = changes(&here.client, None, 0);
    let client = Client::new(here.folder.path()).unwrap();
    thread::scope(|scope| {
        let waits = scope.spawn(|| changes(&client, Some(&point), 60));
        thread::sleep(Duration::from_millis(500));
        here.server.take().unwrap().stop().unwrap();
        assert_eq!(waits.join().unwrap(), (vec![], point.clone()));
    });
}
