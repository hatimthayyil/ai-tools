//! What a thread's sessions say, told over a real socket from the database and the archive.

mod common;

use std::fs;

use ai_server::{
    api::{ItemId, Items, Portion, Says, ThreadId},
    client::Error,
};
use common::{LIMIT, Place, says, time};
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
