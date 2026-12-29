//! What the caller of an operation can give, and the specification cannot: a session that is not as
//! the thread copied it, or is not there, and an id that is taken. The operation is refused and
//! nothing changes, so that nothing is lost or held twice without an error. And the reason that a
//! refusal gives, as the specification has none.

use ai_core::thread::{Id, Item, Refused, Sessions, State, Thread};

const ONE: Id = Id(1);
const TWO: Id = Id(2);
const BRANCH: Id = Id(3);
const OTHER_BRANCH: Id = Id(4);
const SEGMENT: Id = Id(5);
const SEGMENT_2: Id = Id(6);
const SEGMENT_3: Id = Id(7);
const THREE: Id = Id(8);
const NEW: Id = Id(9);

fn item(id: u64, words: &str) -> Item {
    Item {
        id: Id(id),
        content: words.to_owned(),
    }
}

/// A session as its harness wrote it: the id of each turn, its state and the ids of its items.
fn say(sessions: &mut Sessions, session: Id, turns: &[(u64, State, &[u64])]) {
    say_in_words(sessions, session, turns, "said");
}

/// The same, with these words in each item.
fn say_in_words(sessions: &mut Sessions, session: Id, turns: &[(u64, State, &[u64])], words: &str) {
    let key = format!("{session:?}");
    sessions.begin_session(session, "claude", &key).unwrap();
    for (turn, state, items) in turns {
        let mut items = items.iter().map(|&id| item(id, words));
        let first = items.next().unwrap();
        sessions.begin_turn(session, Id(*turn), first).unwrap();
        for item in items {
            sessions.add_item(session, item).unwrap();
        }
        if *state == State::Ended {
            sessions.end_turn(session).unwrap();
        }
    }
}

fn session_one(turns: &[(u64, State, &[u64])]) -> Sessions {
    let mut sessions = Sessions::new();
    say(&mut sessions, ONE, turns);
    sessions
}

use State::{Ended, Open};

/// Session one is open on the branch, with turn 10 ended and turn 20 open.
fn open_on_a_branch() -> Thread {
    let sessions = session_one(&[(10, Ended, &[11, 12]), (20, Open, &[21, 22])]);
    let mut thread = Thread::new(Id(0));
    thread.start_branch(BRANCH, String::new()).unwrap();
    thread
        .open_segment(&sessions, BRANCH, ONE, SEGMENT)
        .unwrap();
    thread
}

/// Session one has folded on the branch, with turns 10 and 20 ended.
fn folded_on_a_branch() -> Thread {
    let sessions = session_one(&[(10, Ended, &[11, 12]), (20, Ended, &[21, 22])]);
    let mut thread = open_on_a_branch();
    thread.sync(&sessions, SEGMENT).unwrap();
    thread.fold_branch(&sessions, BRANCH).unwrap();
    thread
}

/// Every operation that reads session one is refused, for this reason.
fn is_refused(thread: &Thread, sessions: &Sessions, reason: Refused) {
    let mut tried = thread.clone();
    let has_open = thread.branches[&BRANCH].stack[0].state == State::Open;
    let refused = if has_open {
        vec![
            tried.sync(sessions, SEGMENT),
            tried.fold_branch(sessions, BRANCH),
            tried.delete_branch(sessions, BRANCH),
        ]
    } else {
        vec![
            tried.open_segment(sessions, BRANCH, ONE, SEGMENT_2),
            tried.land_branch(sessions, BRANCH),
        ]
    };
    assert!(
        refused.iter().all(|operation| *operation == Err(reason)),
        "{refused:?}, and not {reason:?}"
    );
    assert_eq!(tried, *thread);
}

#[test]
fn a_session_that_has_lost_or_changed_turns_or_items_is_refused() {
    let changed: [&[(u64, State, &[u64])]; 8] = [
        // The file is gone, or cut short, by a turn or by an item.
        &[],
        &[(10, Ended, &[11, 12])],
        &[(10, Ended, &[11, 12]), (20, Ended, &[21])],
        // An earlier turn is missing.
        &[(20, Ended, &[21, 22])],
        // Another item stands in the place of one.
        &[(10, Ended, &[11, 12]), (20, Ended, &[23, 22])],
        // The turns have other ids, or stand in another order.
        &[(10, Ended, &[11, 12]), (30, Ended, &[21, 22])],
        &[(20, Ended, &[21, 22]), (10, Ended, &[11, 12])],
        // A turn that had ended has grown.
        &[(10, Ended, &[11, 12, 13]), (20, Ended, &[21, 22])],
    ];
    for thread in [open_on_a_branch(), folded_on_a_branch()] {
        for turns in changed {
            is_refused(
                &thread,
                &session_one(turns),
                Refused::SessionHasChanged(ONE),
            );
        }
    }
}

/// Each turn and item has the id that it had.
#[test]
fn a_session_with_other_words_is_refused() {
    let mut edited = Sessions::new();
    let turns: &[(u64, State, &[u64])] = &[(10, Ended, &[11, 12]), (20, Ended, &[21, 22])];
    say_in_words(&mut edited, ONE, turns, "edited");
    for thread in [open_on_a_branch(), folded_on_a_branch()] {
        is_refused(&thread, &edited, Refused::SessionHasChanged(ONE));
    }
}

#[test]
fn a_turn_that_is_open_again_is_refused() {
    let open_again = session_one(&[(10, Ended, &[11, 12]), (20, Open, &[21, 22])]);
    is_refused(
        &folded_on_a_branch(),
        &open_again,
        Refused::SessionHasChanged(ONE),
    );
}

/// What came after a fold is outside the thread, so a turn that grew then must not pass for a turn
/// that is in.
#[test]
fn a_turn_that_grows_after_a_fold_is_refused() {
    let grown = session_one(&[(10, Ended, &[11, 12]), (20, Ended, &[21, 22, 23])]);
    is_refused(
        &folded_on_a_branch(),
        &grown,
        Refused::SessionHasChanged(ONE),
    );
}

/// The older session is read too when a newer one comes after it. If it were not, the item 23 would
/// be shut out without an error.
#[test]
fn a_newer_session_is_refused_when_the_older_has_changed() {
    let mut sessions = session_one(&[(10, Ended, &[11, 12]), (20, Ended, &[21, 22, 23])]);
    say(&mut sessions, TWO, &[]);
    let mut thread = folded_on_a_branch();
    let before = thread.clone();
    assert_eq!(
        thread.open_segment(&sessions, BRANCH, TWO, SEGMENT_2),
        Err(Refused::SessionHasChanged(ONE))
    );
    assert_eq!(thread, before);
}

#[test]
fn a_session_that_is_not_given_is_refused() {
    let mut others = Sessions::new();
    say(&mut others, TWO, &[]);
    for thread in [open_on_a_branch(), folded_on_a_branch()] {
        is_refused(&thread, &others, Refused::NoSession(ONE));
    }
}

/// A harness may copy the turns of a session into the file of a fork of it. The reader of the file
/// leaves them out: Claude Code gives the copies ids of their own, and nothing here can know those.
/// This is for a reader that leaves them in with the ids they had. They would be passed over as if
/// the fork had not said them.
#[test]
fn a_turn_of_another_session_is_refused() {
    let mut sessions = session_one(&[(10, Ended, &[11, 12]), (20, Ended, &[21, 22])]);
    say(
        &mut sessions,
        TWO,
        &[(10, Ended, &[11, 12]), (30, Open, &[31])],
    );
    let mut thread = folded_on_a_branch();
    let before = thread.clone();
    let reason = Err(Refused::TurnIsInTwoSessions(Id(10)));
    assert_eq!(
        thread.open_segment(&sessions, BRANCH, TWO, SEGMENT_2),
        reason
    );
    assert_eq!(
        thread.start_sidethread(&sessions, TWO, Id(21), NEW, SEGMENT_2),
        reason
    );
    assert_eq!(thread, before);
}

/// Items of another session, in a turn that has an id of its own. They would be held twice.
#[test]
fn an_item_of_another_session_is_refused() {
    let turns_of_one: &[(u64, State, &[u64])] = &[(10, Ended, &[11, 12]), (20, Ended, &[21, 22])];
    let reason = Err(Refused::ItemIsInTwoSessions(Id(11)));

    let mut sessions = session_one(turns_of_one);
    say(&mut sessions, TWO, &[(30, Ended, &[31, 11])]);
    let mut thread = folded_on_a_branch();
    let before = thread.clone();
    assert_eq!(
        thread.open_segment(&sessions, BRANCH, TWO, SEGMENT_2),
        reason
    );
    assert_eq!(
        thread.start_sidethread(&sessions, TWO, Id(21), NEW, SEGMENT_2),
        reason
    );
    assert_eq!(thread, before);

    // The item comes later, in a turn that the thread has already.
    let mut sessions = session_one(turns_of_one);
    say(&mut sessions, TWO, &[(30, Open, &[31])]);
    thread
        .open_segment(&sessions, BRANCH, TWO, SEGMENT_2)
        .unwrap();
    let before = thread.clone();
    sessions.add_item(TWO, item(11, "said")).unwrap();
    assert_eq!(thread.sync(&sessions, SEGMENT_2), reason);
    assert_eq!(thread, before);
}

/// Read twice, a turn or an item would be held twice, and the second could not be reached: both
/// would have one address.
#[test]
fn a_turn_or_an_item_that_the_session_has_is_refused() {
    let mut sessions = session_one(&[(10, Ended, &[11, 12])]);
    let before = sessions.clone();
    assert_eq!(
        sessions.begin_turn(ONE, Id(10), item(21, "said")),
        Err(Refused::IdIsTaken(Id(10)))
    );
    assert_eq!(
        sessions.begin_turn(ONE, Id(20), item(11, "said")),
        Err(Refused::IdIsTaken(Id(11)))
    );
    assert_eq!(sessions, before);

    let mut sessions = session_one(&[(10, Ended, &[11, 12]), (20, Open, &[21])]);
    let before = sessions.clone();
    for id in [11, 12, 21] {
        assert_eq!(
            sessions.add_item(ONE, item(id, "said")),
            Err(Refused::IdIsTaken(Id(id)))
        );
    }
    assert_eq!(sessions, before);
}

#[test]
fn an_id_that_is_taken_is_refused() {
    let mut sessions = session_one(&[(10, Ended, &[11, 12]), (20, Ended, &[21, 22])]);
    say(&mut sessions, TWO, &[(30, Open, &[31])]);
    let sessions_before = sessions.clone();
    assert_eq!(
        sessions.begin_session(ONE, "codex", "new"),
        Err(Refused::IdIsTaken(ONE))
    );
    assert_eq!(sessions, sessions_before);

    let mut thread = folded_on_a_branch();
    thread.start_branch(OTHER_BRANCH, String::new()).unwrap();
    thread.delete_branch(&sessions, OTHER_BRANCH).unwrap();
    let before = thread.clone();
    for id in [BRANCH, OTHER_BRANCH] {
        assert_eq!(
            thread.start_branch(id, String::new()),
            Err(Refused::IdIsTaken(id))
        );
    }
    assert_eq!(
        thread.open_segment(&sessions, BRANCH, TWO, SEGMENT),
        Err(Refused::IdIsTaken(SEGMENT))
    );
    assert_eq!(
        thread.start_sidethread(&sessions, TWO, Id(21), NEW, SEGMENT),
        Err(Refused::IdIsTaken(SEGMENT))
    );
    assert_eq!(thread, before);
}

/// The segment that has the id is on the trunk, or in a sidethread.
#[test]
fn a_segment_id_that_is_taken_off_the_stacks_is_refused() {
    let mut sessions = session_one(&[(10, Ended, &[11, 12]), (20, Ended, &[21, 22])]);
    say(&mut sessions, TWO, &[(30, Open, &[31])]);
    say(&mut sessions, THREE, &[(40, Open, &[41])]);
    let mut thread = folded_on_a_branch();
    thread.land_branch(&sessions, BRANCH).unwrap();
    thread
        .start_sidethread(&sessions, TWO, Id(21), NEW, SEGMENT_2)
        .unwrap();
    let before = thread.clone();
    for id in [SEGMENT, SEGMENT_2] {
        assert_eq!(
            thread.open_segment(&sessions, BRANCH, THREE, id),
            Err(Refused::IdIsTaken(id))
        );
    }
    assert_eq!(thread, before);
}

#[test]
fn a_sidethread_id_that_is_taken_is_refused() {
    let mut sessions = session_one(&[(10, Ended, &[11, 12]), (20, Ended, &[21, 22])]);
    say(&mut sessions, TWO, &[(30, Open, &[31])]);
    say(&mut sessions, THREE, &[(40, Open, &[41])]);
    let mut thread = folded_on_a_branch();
    thread
        .start_sidethread(&sessions, TWO, Id(21), NEW, SEGMENT_2)
        .unwrap();
    let before = thread.clone();
    assert_eq!(
        thread.start_sidethread(&sessions, THREE, Id(21), NEW, SEGMENT_3),
        Err(Refused::IdIsTaken(NEW))
    );
    assert_eq!(thread, before);
}

/// The caller waits for the turn's end, or syncs, by the reason.
#[test]
fn a_fold_tells_an_open_turn_from_a_segment_that_is_behind() {
    let turn_is_open = session_one(&[(10, Ended, &[11, 12]), (20, Open, &[21, 22])]);
    let is_behind = session_one(&[(10, Ended, &[11, 12]), (20, Ended, &[21, 22])]);
    let mut thread = open_on_a_branch();
    for (sessions, reason) in [
        (turn_is_open, Refused::TurnIsOpen(ONE)),
        (is_behind, Refused::SegmentIsBehind(SEGMENT)),
    ] {
        assert_eq!(thread.fold_branch(&sessions, BRANCH), Err(reason));
        assert_eq!(thread.delete_branch(&sessions, BRANCH), Err(reason));
    }
}

#[test]
fn a_link_that_is_refused_tells_which_item_is_wrong() {
    let mut sessions = session_one(&[(10, Ended, &[11, 12]), (20, Ended, &[21, 22])]);
    say(&mut sessions, TWO, &[(30, Open, &[31, 32])]);
    let mut thread = folded_on_a_branch();
    thread
        .start_sidethread(&sessions, TWO, Id(21), NEW, SEGMENT_2)
        .unwrap();
    for (inside, outside, reason) in [
        (11, 12, Refused::NotInTheSidethread(Id(11))),
        (31, 32, Refused::NoOtherItem(Id(32))),
        (31, 21, Refused::AlreadyLinked(Id(31), Id(21))),
    ] {
        assert_eq!(thread.add_link(NEW, Id(inside), Id(outside)), Err(reason));
    }
}
