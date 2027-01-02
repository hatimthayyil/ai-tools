//! A session that takes the place of the one that is open on a branch.

use super::*;
use crate::{
    api::{
        BranchId, OnThread, OperationId, ProjectId, SegmentId, ThreadId, ThreadOperation,
        conversation::Landing,
    },
    store::model::Model,
};

/// Adds a session of one turn, which goes on, and a thread with it open on a branch. Its id, and where a next
/// one can land.
fn open(store: &Store, name: &str) -> (SessionId, Landing) {
    let session = session_of(&["One.", "Two."]);
    let Operation::Harness(BeginSession(NewSession { id, .. })) = session[0] else {
        unreachable!()
    };
    let (thread, branch) = (ThreadId::new(), BranchId::new());
    let on = |operation| {
        Operation::Thread(ThreadOperation {
            id: OperationId::new(),
            thread,
            operation,
        })
    };
    let rest = [
        on(OnThread::NewThread {
            name: name.to_owned(),
            project: ProjectId::new(),
        }),
        on(OnThread::StartBranch {
            branch,
            name: String::new(),
        }),
        on(OnThread::OpenSegment {
            branch,
            session: id,
            segment: SegmentId::new(),
        }),
    ];
    let all: Vec<_> = session.into_iter().chain(rest).collect();
    store.operate(&all).unwrap().unwrap();
    let segment = SegmentId::new();
    let landing = Landing {
        thread,
        branch,
        segment,
    };
    (id, landing)
}

/// Each segment of the branch: its session, whether it is open, and whether each of its turns is.
fn stack(store: &Store, landing: &Landing) -> Vec<(SessionId, bool, Vec<bool>)> {
    let thread = store.thread(landing.thread).unwrap().unwrap();
    let segments = thread.branches[0].stack.iter();
    let of = |turns: &[crate::api::Turn]| turns.iter().map(|turn| turn.is_open).collect();
    let told = segments.map(|its| (its.session, its.is_open, of(&its.turns)));
    told.collect()
}

#[test]
fn a_session_takes_the_place_of_the_one_that_is_open_or_leaves_all_as_it_was() {
    let place = Place::new();
    let store = place.open("here").unwrap();
    let (first, landing) = open(&store, "one");
    let (other, _) = open(&store, "two");
    let next = session_of(&["Three."]);
    store.operate(&next).unwrap().unwrap();
    let Operation::Harness(BeginSession(NewSession { id: next, .. })) = next[0] else {
        unreachable!()
    };

    let (mut before, records) = (Model::read(&place.connect()).unwrap(), count(&store));
    for (session, in_place_of, why) in [
        // The branch is folded by the time that this one is refused.
        (other, Some(first), "is in the thread"),
        (next, None, "has an open segment"),
        (next, Some(other), "has an open segment"),
    ] {
        let refused = store.land(&landing, session, in_place_of).unwrap();
        assert!(refused.unwrap_err().contains(why));
        assert!(*store.model.read().unwrap() == Some(before), "{why}");
        assert_eq!(count(&store), records);
        before = Model::read(&place.connect()).unwrap();
    }
    assert_eq!(stack(&store, &landing), [(first, true, vec![true])]);

    store.land(&landing, next, Some(first)).unwrap().unwrap();
    let both = [(first, false, vec![false]), (next, true, vec![true])];
    assert_eq!(stack(&store, &landing), both);
    // What is read again from the records is the same.
    let read = Model::read(&place.connect()).unwrap();
    assert!(*store.model.read().unwrap() == Some(read));
}
