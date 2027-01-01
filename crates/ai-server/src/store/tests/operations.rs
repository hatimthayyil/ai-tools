//! The model and the records: whether they agree, whatever operations came before.

use std::{collections::HashMap, fmt::Debug};

use ai_core::thread::RULES_VERSION;
use quint_connect::{Config, Driver, Result, Step, quint_run, quint_test, switch};
use serde::de::IgnoredAny;

use super::{Place, add, item, records, session_of};
use crate::{
    api::{
        AnyId, BranchId, HarnessOperation, NameProject, NewItem, NewSession, NewTurn, OnThread,
        Operation, OperationId, ProjectId, SegmentId, SessionId, SidethreadId, ThreadId,
        ThreadOperation, TurnEnd, TurnId,
    },
    store::{Store, model::Model, record::Wrote},
};

/// Does in a store what a run of `spec/thread/machine_replay.qnt` does. At each look, which is after
/// every operation, the model is read again from the records and compared.
struct Replay {
    place: Place,
    store: Store,
    thread: ThreadId,
    /// The specification's number for the next thing that is made.
    next: u64,
    /// The permanent ids of the specification's things.
    ids: HashMap<u64, AnyId>,
}

impl Replay {
    fn new() -> Replay {
        let place = Place::new();
        let store = place.open("here").unwrap();
        let replay = Replay {
            place,
            store,
            thread: ThreadId::new(),
            next: 1,
            ids: HashMap::new(),
        };
        replay.on_thread(named("main", ProjectId::new()));
        replay
    }

    fn make<T: Copy + Into<AnyId>>(&mut self, id: T) -> T {
        self.ids.insert(self.next, id.into());
        self.next += 1;
        id
    }

    fn id<T: TryFrom<AnyId, Error: Debug>>(&self, number: u64) -> T {
        self.ids[&number].try_into().unwrap()
    }

    fn harness(&self, operation: HarnessOperation<String>) {
        self.store.operate(&[operation.into()]).unwrap().unwrap();
    }

    fn on_thread(&self, operation: OnThread) {
        self.store
            .operate(&[on(self.thread, operation)])
            .unwrap()
            .unwrap();
    }

    /// The turn that a session is in, for the record of its end to name.
    fn open_turn(&self, session: SessionId) -> TurnId {
        let last = records(&self.place.connect())
            .into_iter()
            .filter(|(_, _, kind, ..)| kind == "turn")
            .map(|(.., body)| {
                serde_json::from_str::<Wrote<NewTurn<IgnoredAny>>>(&body)
                    .unwrap()
                    .wrote
            })
            .rfind(|turn| turn.session == session);
        last.unwrap().id
    }
}

fn named(name: &str, project: ProjectId) -> OnThread {
    let name = name.to_owned();
    OnThread::NewThread { name, project }
}

fn renamed(name: &str) -> OnThread {
    let name = name.to_owned();
    OnThread::RenameThread { name }
}

fn moved(project: ProjectId) -> OnThread {
    OnThread::MoveThread { project }
}

fn names(project: ProjectId, name: &str) -> Operation {
    let (id, name) = (OperationId::new(), name.to_owned());
    NameProject { id, project, name }.into()
}

fn on(thread: ThreadId, operation: OnThread) -> Operation {
    let id = OperationId::new();
    ThreadOperation {
        id,
        thread,
        operation,
    }
    .into()
}

impl Driver for Replay {
    type State = ();

    fn config() -> Config {
        Config {
            state: &[],
            nondet: &["lastAction"],
        }
    }

    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            NewThread => *self = Replay::new(),
            BeginSession(harness: String, key: String) => {
                let id = self.make(SessionId::new());
                self.harness(HarnessOperation::BeginSession(NewSession { id, harness, key }));
            },
            BeginTurn(session: u64) => {
                let id = self.make(TurnId::new());
                let mut first_item = item("said");
                first_item.id = self.make(first_item.id);
                let session = self.id(session);
                self.harness(HarnessOperation::BeginTurn(NewTurn { id, session, first_item }));
            },
            AddItem(session: u64) => {
                let mut item = item("said");
                item.id = self.make(item.id);
                let session = self.id(session);
                self.harness(HarnessOperation::AddItem(NewItem { session, item }));
            },
            EndTurn(session: u64) => {
                let session = self.id(session);
                let turn = self.open_turn(session);
                self.harness(HarnessOperation::EndTurn(TurnEnd { session, turn }));
            },
            StartBranch(name: String) => {
                let branch = self.make(BranchId::new());
                self.on_thread(OnThread::StartBranch { branch, name });
            },
            RenameBranch(branch: u64, name: String) => {
                self.on_thread(OnThread::RenameBranch { branch: self.id(branch), name });
            },
            OpenSegment(branch: u64, session: u64) => {
                let segment = self.make(SegmentId::new());
                let (branch, session) = (self.id(branch), self.id(session));
                self.on_thread(OnThread::OpenSegment { branch, session, segment });
            },
            Sync(segment: u64) => self.on_thread(OnThread::Sync { segment: self.id(segment) }),
            FoldBranch(branch: u64) => {
                self.on_thread(OnThread::FoldBranch { branch: self.id(branch) });
            },
            LandBranch(branch: u64) => {
                self.on_thread(OnThread::LandBranch { branch: self.id(branch) });
            },
            DeleteBranch(branch: u64) => {
                self.on_thread(OnThread::DeleteBranch { branch: self.id(branch) });
            },
            RestoreBranch(branch: u64) => {
                self.on_thread(OnThread::RestoreBranch { branch: self.id(branch) });
            },
            StartSidethread(session: u64, sender: u64) => {
                let sidethread = self.make(SidethreadId::new());
                let segment = self.make(SegmentId::new());
                let (session, sender) = (self.id(session), self.id(sender));
                self.on_thread(OnThread::StartSidethread { session, sender, sidethread, segment });
            },
            AddLink(sidethread: u64, inside: u64, outside: u64) => {
                self.on_thread(OnThread::AddLink {
                    sidethread: self.id(sidethread),
                    inside: self.id(inside),
                    outside: self.id(outside),
                });
            },
            Look => compare(&self.store, &self.place),
        })
    }
}

/// Whether the model is what the records say.
fn compare(store: &Store, place: &Place) {
    let held = store.model.read().unwrap();
    let again = Model::read(&place.connect()).unwrap();
    assert_eq!(held.as_ref().unwrap(), &again);
}

#[quint_test(
    spec = "../../spec/thread/machine_replay.qnt",
    test = ".*Test",
    max_samples = 1
)]
fn known_sequences() -> impl Driver {
    Replay::new()
}

#[quint_run(
    spec = "../../spec/thread/machine_replay.qnt",
    init = "anyRun",
    step = "anyStep",
    max_samples = 8,
    max_steps = 101
)]
fn any_sequence_of_operations() -> impl Driver {
    Replay::new()
}

/// A store that goes on as another device holds the operations of both in one log.
#[test]
fn a_store_opened_again_elsewhere_has_the_same_threads_and_goes_on() {
    let here = Place::new();
    let store = here.open("here").unwrap();
    let thread = ThreadId::new();
    let branch = BranchId::new();
    let start = |name: &str| OnThread::StartBranch {
        branch: BranchId::new(),
        name: name.to_owned(),
    };
    let first = OnThread::StartBranch {
        branch,
        name: "first".to_owned(),
    };
    let new = named("main", ProjectId::new());
    let operations = [on(thread, new), on(thread, first)];
    store.operate(&operations).unwrap().unwrap();
    let before = store.thread(thread).unwrap();
    drop(store);

    let store = here.open("there").unwrap();
    assert_eq!(store.thread(thread).unwrap(), before);
    store
        .operate(&[on(thread, start("second"))])
        .unwrap()
        .unwrap();
    let before = store.thread(thread).unwrap();
    assert_eq!(before.as_ref().unwrap().branches[1].address, "b1");
    drop(store);
    assert_eq!(here.open("there").unwrap().thread(thread).unwrap(), before);
}

#[test]
fn a_refused_operation_and_a_repeated_one_add_no_record() {
    let here = Place::new();
    let store = here.open("here").unwrap();
    let thread = ThreadId::new();
    let branch = BranchId::new();
    let name = String::new();
    let sync = |segment| on(thread, OnThread::Sync { segment });
    let nothing = SegmentId::new();
    let done = [
        on(thread, named("main", ProjectId::new())),
        on(thread, OnThread::StartBranch { branch, name }),
    ];
    let wanted = [&done[..], &[sync(nothing), sync(nothing)]].concat();
    let refusal = store.operate(&wanted).unwrap().unwrap_err();
    assert_eq!(refusal.done, 2);
    assert_eq!(
        refusal.error,
        format!("the thread has no open segment {nothing}")
    );
    compare(&store, &here);
    // The device, and each operation with its place in the log.
    let recorded = records(&here.connect());
    assert_eq!(recorded.len(), 5);
    assert!(
        recorded[1]
            .4
            .contains(&format!(r#""rules":{RULES_VERSION}"#))
    );

    store.operate(&done).unwrap().unwrap();
    assert_eq!(records(&here.connect()), recorded);
    let mut other = session_of(&["a"]);
    store.operate(&other).unwrap().unwrap();
    let Operation::Harness(HarnessOperation::BeginTurn(turn)) = &mut other[1] else {
        unreachable!()
    };
    turn.first_item.content = "b".to_owned();
    let why = format!("the id {} is taken", turn.id);
    let refusal = store.operate(&other).unwrap().unwrap_err();
    assert_eq!((refusal.done, refusal.error), (1, why));
    compare(&store, &here);
    add(&store, &["after the refusals"]);
    compare(&store, &here);
}

/// Something wrote to the store past the server, which the lock is to prevent.
#[test]
fn records_that_the_model_has_not_seen_are_read_before_more_are_added() {
    let here = Place::new();
    let store = here.open("here").unwrap();
    let first = session_of(&["a"]);
    let old = Model::read(&here.connect()).unwrap();
    store.operate(&first).unwrap().unwrap();
    *store.model.write().unwrap() = Some(old);
    let before = records(&here.connect());
    store.operate(&first).unwrap().unwrap();
    assert_eq!(records(&here.connect()), before);
    compare(&store, &here);
}

/// Of two threads of a project with one name, whoever asks by name finds one, and the other is hidden.
#[test]
fn no_two_threads_of_a_project_have_one_name_also_once_the_records_are_read_again() {
    let here = Place::new();
    let store = here.open("here").unwrap();
    let [project, other] = [ProjectId::new(), ProjectId::new()];
    let [first, second, third] = [(); 3].map(|()| ThreadId::new());
    let done = [
        on(first, named("main", project)),
        on(second, named("coding", project)),
        on(third, named("main", other)),
        on(first, renamed("old")),
        on(third, moved(project)),
        // The name and the project that it has are no other thread's.
        on(third, renamed("main")),
        on(third, moved(project)),
        on(first, moved(other)),
        on(first, renamed("main")),
    ];
    store.operate(&done).unwrap().unwrap();
    let recorded = records(&here.connect());

    let taken = |thread| format!("the project {project} has a thread named 'main', {thread}");
    let not_a_name = "'a b' is not a thread name";
    for (operation, why) in [
        (on(ThreadId::new(), named("main", project)), taken(third)),
        (on(second, renamed("main")), taken(third)),
        (on(first, moved(project)), taken(third)),
        (
            on(ThreadId::new(), named("a b", project)),
            not_a_name.to_owned(),
        ),
        (on(second, renamed("a b")), not_a_name.to_owned()),
    ] {
        let refusal = store.operate(&[operation]).unwrap().unwrap_err();
        assert!(refusal.error.starts_with(&why), "{}", refusal.error);
    }
    assert_eq!(records(&here.connect()), recorded);
    compare(&store, &here);
    drop(store);

    let store = here.open("there").unwrap();
    store.operate(&done).unwrap().unwrap();
    let refusal = store.operate(&[on(second, renamed("main"))]).unwrap();
    assert_eq!(refusal.unwrap_err().error, taken(third));
    store
        .operate(&[on(second, renamed("old"))])
        .unwrap()
        .unwrap();
    compare(&store, &here);
}

/// A child thread is looked for under its parent, so one without it is hidden.
#[test]
fn a_child_thread_always_has_its_parent_in_its_project() {
    let here = Place::new();
    let store = here.open("here").unwrap();
    let [project, other] = [ProjectId::new(), ProjectId::new()];
    let [main, pair, far] = [(); 3].map(|()| ThreadId::new());
    let done = [
        on(main, named("main", project)),
        on(far, named("main", other)),
        on(pair, named("main.pair", project)),
        // Only the children in its own project hold a thread.
        on(far, renamed("coding")),
    ];
    store.operate(&done).unwrap().unwrap();
    let recorded = records(&here.connect());

    let no_parent = |name: &str, parent: &str, project| {
        format!(
            "'{name}' names a child thread, and no other thread of the project {project} is named \
             '{parent}'"
        )
    };
    let has_children =
        "the thread 'main' has child threads, which would be left without it: main.pair";
    for (operation, why) in [
        (
            on(ThreadId::new(), named("old.pair", project)),
            no_parent("old.pair", "old", project),
        ),
        (
            on(pair, renamed("old.pair")),
            no_parent("old.pair", "old", project),
        ),
        (
            on(pair, moved(other)),
            no_parent("main.pair", "main", other),
        ),
        (
            on(far, renamed("coding.pair")),
            no_parent("coding.pair", "coding", other),
        ),
        (on(main, renamed("old")), has_children.to_owned()),
        (on(main, moved(other)), has_children.to_owned()),
    ] {
        let refusal = store.operate(&[operation]).unwrap().unwrap_err();
        assert_eq!(refusal.error, why);
    }
    assert_eq!(records(&here.connect()), recorded);

    let apart = [on(pair, renamed("pair")), on(main, moved(other))];
    store.operate(&apart).unwrap().unwrap();
    compare(&store, &here);
}

/// A person tells a project by its name. If two had one, or an old naming that is sent again undid a later
/// one, threads would be shown under a project that is not theirs.
#[test]
fn no_two_projects_have_one_name_and_a_thread_is_listed_with_the_last_of_its_own() {
    let here = Place::new();
    let store = here.open("here").unwrap();
    let [project, other] = [ProjectId::new(), ProjectId::new()];
    let [first, second] = [ThreadId::new(), ThreadId::new()];
    let done = [
        names(project, "app"),
        on(first, named("main", project)),
        on(second, named("main", other)),
        names(project, "old"),
        names(other, "app"),
        names(other, "app"),
    ];
    store.operate(&done).unwrap().unwrap();
    let recorded = records(&here.connect());
    let listed = |store: &Store| {
        let threads = store.threads(None).unwrap().into_iter();
        threads
            .map(|its| (its.id, its.project_name))
            .collect::<Vec<_>>()
    };
    let name = |name: &str| Some(name.to_owned());

    let taken = format!("the project {other} has the name 'app'");
    let long = "a".repeat(256);
    for (name, why) in [
        (&*long, "'aaaaaaaaaaaaaaaaaaaa…' is too long"),
        ("app", &*taken),
        ("my.app", "'my.app' is not a project name"),
        ("my app", "'my app' is not a project name"),
        ("", "'' is not a project name"),
    ] {
        let refusal = store.operate(&[names(project, name)]).unwrap();
        let why_not = refusal.unwrap_err().error;
        assert!(why_not.starts_with(why), "{why_not}");
    }
    store.operate(&done).unwrap().unwrap();
    assert_eq!(records(&here.connect()), recorded);
    compare(&store, &here);
    let before = [(first, name("old")), (second, name("app"))];
    assert_eq!(listed(&store), before);
    drop(store);

    let store = here.open("there").unwrap();
    assert_eq!(listed(&store), before);
    let refusal = store.operate(&[names(project, "app")]).unwrap();
    assert_eq!(refusal.unwrap_err().error, taken);

    // Whoever shows threads is told of those that have another name for their project now.
    let point = store.changes(None).unwrap().point;
    store.operate(&[names(other, "new")]).unwrap().unwrap();
    let changed = store.changes(Some(&point)).unwrap().threads;
    let [only] = &changed[..] else {
        panic!("{changed:?}");
    };
    assert_eq!((only.id, &only.project_name), (second, &name("new")));
    let left = [names(project, "app"), on(second, moved(ProjectId::new()))];
    store.operate(&left).unwrap().unwrap();
    assert_eq!(listed(&store), [(first, name("app")), (second, None)]);
    compare(&store, &here);
}
