//! The core inside a plain Rust program: a task holds the core, and other tasks answer its requests.
//! What the core does is checked against the specification, elsewhere.

use app_core::{
    Block, BlockId, BranchKey, Core, Edge, Effect, Event, Kind, Limits, Load, Part, Project,
    ReadIndex, ReadList, Reading, Thread, ThreadKey, Turn, View,
};
use crux_core::{Request, ResolveError};
use jiff::Timestamp;
use tokio::sync::mpsc;

/// What reaches the task that holds the core.
enum Message {
    Event(Event),
    Index(Request<ReadIndex>, Vec<Project>),
    List(Request<ReadList>, Reading),
}

/// Holds a core until a list is on the screen. Gives the view, and the effects in their order.
async fn page(mut inbox: mpsc::Receiver<Message>, server: mpsc::Sender<Message>) -> (View, String) {
    let core = Core::new();
    let mut seen = String::new();
    loop {
        let effects = match inbox.recv().await.unwrap() {
            Message::Event(event) => core.process_event(event),
            Message::Index(mut request, index) => core.resolve(&mut request, Ok(index)).unwrap(),
            Message::List(mut request, reading) => {
                let effects = core.resolve(&mut request, Ok(reading)).unwrap();
                let again = core.resolve(&mut request, Err("a second answer".into()));
                assert!(matches!(again, Err(ResolveError::Never)));
                effects
            }
        };
        for effect in effects {
            let server = server.clone();
            match effect {
                Effect::Render(_) => seen += "render ",
                Effect::BringIntoSight(r) => seen += &format!("show {} ", r.operation.block.0),
                Effect::ReadIndex(request) => {
                    seen += "index ";
                    tokio::spawn(async move {
                        let message = Message::Index(request, index());
                        server.send(message).await.ok().unwrap();
                        let open = Message::Event(Event::Open(Some(thread())));
                        server.send(open).await.ok().unwrap();
                    });
                }
                Effect::ReadList(request) => {
                    seen += "list ";
                    tokio::spawn(async move {
                        server
                            .send(Message::List(request, reading(["question", "answer"])))
                            .await
                            .ok()
                            .unwrap();
                    });
                }
            }
        }
        let view = core.view();
        if view
            .list
            .as_ref()
            .is_some_and(|l| matches!(l.window, Load::Loaded(_)))
        {
            return (view, seen);
        }
    }
}

fn thread() -> ThreadKey {
    ThreadKey("thread_1".into())
}

fn index() -> Vec<Project> {
    vec![Project {
        id: "project_1".into(),
        name: Some("oven".into()),
        folder: None,
        threads: vec![Thread {
            key: thread(),
            name: "main".into(),
            last_active: Some(Timestamp::UNIX_EPOCH),
        }],
    }]
}

fn reading<I: Into<String>>(ids: impl IntoIterator<Item = I>) -> Reading {
    let block = |id: I| Block {
        id: BlockId(id.into()),
        revision: 0,
        kind: Kind::User,
        turn: Turn {
            number: 0,
            time: Some(Timestamp::UNIX_EPOCH),
        },
    };
    Reading {
        blocks: ids.into_iter().map(block).collect(),
        ..Reading::default()
    }
}

/// A core with the thread open, of which the blocks `ids` were read and more stands before them.
fn opened(ids: &str) -> Core {
    let core = Core::new();
    let limits = Limits::new(4, 1).unwrap();
    for effect in core.process_event(Event::Start(limits)) {
        let Effect::ReadIndex(mut request) = effect else {
            panic!("{effect:?}")
        };
        drop(core.resolve(&mut request, Ok(index())).unwrap());
    }
    let asked = reads(core.process_event(Event::Open(Some(thread()))));
    answer(&core, asked, ids, true);
    core
}

fn reads(effects: impl IntoIterator<Item = Effect>) -> Vec<Request<ReadList>> {
    let asked = effects.into_iter().filter_map(|effect| match effect {
        Effect::ReadList(request) => Some(request),
        _ => None,
    });
    asked.collect()
}

/// Answers the one request in `asked`, and gives those that come of it.
fn answer(
    core: &Core,
    mut asked: Vec<Request<ReadList>>,
    ids: &str,
    has_earlier: bool,
) -> Vec<Request<ReadList>> {
    assert_eq!(asked.len(), 1);
    let reading = Reading {
        has_earlier,
        ..reading(ids.chars())
    };
    reads(core.resolve(&mut asked[0], Ok(reading)).unwrap())
}

/// The ids of the blocks in the window.
fn window(core: &Core) -> String {
    let Some(Load::Loaded(window)) = core.view().list.map(|list| list.window) else {
        panic!("no list is shown")
    };
    window.blocks.into_iter().map(|b| b.id.0).collect()
}

/// Earlier blocks are read only once the reader comes near to the start of what was read.
#[test]
fn a_window_moves_through_a_thread_that_is_read_as_it_is_asked_for() {
    let core = opened("klmnop");
    assert_eq!(window(&core), "mnop");
    let reach = |edge, at: &str| reads(core.process_event(Event::Reach(edge, BlockId(at.into()))));
    // Another block stands there by now.
    assert!(reach(Edge::First, "l").is_empty());
    let asked = reach(Edge::First, "m");
    assert_eq!(window(&core), "klmn");
    assert_eq!(asked[0].operation.part, Part::Earlier);
    assert!(reach(Edge::First, "k").is_empty(), "it is being read");
    answer(&core, asked, "ghijklmnop", false);
    assert_eq!(window(&core), "ijkl");
    assert!(reach(Edge::First, "i").is_empty(), "there is no more");
    assert_eq!(window(&core), "ghij");
    for (at, shown) in [("j", "ijkl"), ("l", "klmn"), ("n", "mnop"), ("p", "mnop")] {
        reach(Edge::Last, at);
        assert_eq!(window(&core), shown);
    }
}

/// What a thread gains is shown to a reader at its end, and moves nothing under one who is elsewhere. A
/// change that comes while the thread is read is not lost.
#[test]
fn a_thread_that_grows_is_read_again_and_keeps_the_readers_place() {
    let core = opened("klmnop");
    let change = || reads(core.process_event(Event::Changed(thread())));
    let asked = change();
    assert_eq!(asked[0].operation.part, Part::News);
    assert!(change().is_empty(), "it is being read");
    let again = answer(&core, asked, "klmnopq", true);
    assert_eq!(window(&core), "nopq");
    assert!(answer(&core, again, "klmnopqr", true).is_empty());
    assert_eq!(window(&core), "opqr");
    let up = Event::Reach(Edge::First, BlockId("o".into()));
    let asked = reads(core.process_event(up));
    assert_eq!(window(&core), "mnop");
    answer(&core, asked, "ijklmnopqr", true);
    answer(&core, change(), "ijklmnopqrs", true);
    assert_eq!(window(&core), "mnop");
    drop(core.process_event(Event::ToEnd));
    assert_eq!(window(&core), "pqrs");
}

/// A thread can come after the page that names it, and the server can forget it.
#[test]
fn an_address_is_followed_as_its_thread_comes_and_goes() {
    let core = opened("ab");
    let gone = core.process_event(Event::Listed(Ok(Vec::new())));
    assert!(reads(gone).is_empty());
    let view = core.view();
    assert_eq!((view.open, view.missing), (None, Some(thread())));
    drop(core.process_event(Event::Listed(Ok(index()))));
    assert_eq!(core.view().open, Some(thread()));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_holds_the_core_and_others_answer_it() {
    let (outbox, inbox) = mpsc::channel(4);
    let limits = Limits::new(5, 1).unwrap();
    outbox
        .send(Message::Event(Event::Start(limits)))
        .await
        .ok()
        .unwrap();
    // `spawn` takes what is `Send` alone, and the core lives across the task's awaits.
    let (view, effects) = tokio::spawn(page(inbox, outbox)).await.unwrap();
    assert_eq!(effects, "index render render list render show answer ");
    assert_eq!(view.open, Some(thread()));
}

/// Tasks can also share a core.
const _: () = {
    const fn is_shareable<T: Send + Sync>() {}
    is_shareable::<Core>();
};

/// More of a thread is asked for while what it gained is read: it comes after that, and the window moves.
#[test]
fn earlier_blocks_that_are_asked_for_during_another_reading_come_after_it() {
    let core = opened("mnop");
    let news = reads(core.process_event(Event::Changed(thread())));
    let up = || Event::Reach(Edge::First, BlockId("m".into()));
    assert!(reads(core.process_event(up())).is_empty());
    // It changed once more, which the next reading brings too.
    assert!(reads(core.process_event(Event::Changed(thread()))).is_empty());
    let earlier = answer(&core, news, "mnop", true);
    assert_eq!(earlier[0].operation.part, Part::Earlier);
    assert!(answer(&core, earlier, "ijklmnopq", false).is_empty());
    assert_eq!(window(&core), "klmn");
}

/// That earlier blocks could not be read is shown until the reader asks for them again, whatever else is
/// read meanwhile. A change that the failed reading was to bring is read all the same.
#[test]
fn a_failure_to_read_earlier_blocks_stays_until_it_is_tried_again() {
    let core = opened("mnop");
    let up = || Event::Reach(Edge::First, BlockId("m".into()));
    let trouble = || core.view().list.unwrap().trouble;
    let news = reads(core.process_event(Event::Changed(thread())));
    drop(core.process_event(up()));
    drop(core.process_event(Event::Changed(thread())));
    let mut earlier = answer(&core, news, "mnop", true);
    let failed = core.resolve(&mut earlier[0], Err("It is cut.".into()));
    let news = reads(failed.unwrap());
    assert_eq!(news[0].operation.part, Part::News);
    assert!(answer(&core, news, "mnopq", true).is_empty());
    assert_eq!(trouble().earlier.as_deref(), Some("It is cut."));
    assert_eq!(window(&core), "nopq");
    for at in ["n", "m"] {
        let up = Event::Reach(Edge::First, BlockId(at.into()));
        assert!(reads(core.process_event(up)).is_empty());
    }
    let again = reads(core.process_event(Event::Open(Some(thread()))));
    assert_eq!(again[0].operation.part, Part::Earlier);
    assert_eq!(trouble().earlier, None);
    answer(&core, again, "ijklmnopq", false);
    assert_eq!(window(&core), "klmn");
}

/// Else the gain that could not be read would be missing, and nothing would say so until the next change.
#[test]
fn to_try_again_asks_for_all_that_failed() {
    let core = opened("mnop");
    let fail = |mut asked: Vec<Request<ReadList>>| {
        assert_eq!(asked.len(), 1);
        reads(
            core.resolve(&mut asked[0], Err("It is cut.".into()))
                .unwrap(),
        )
    };
    let trouble = || core.view().list.unwrap().trouble;
    fail(reads(core.process_event(Event::Reach(
        Edge::First,
        BlockId("m".into()),
    ))));
    fail(reads(core.process_event(Event::Changed(thread()))));
    assert!(trouble().news.is_some() && trouble().earlier.is_some());
    let again = reads(core.process_event(Event::Open(Some(thread()))));
    let news = fail(again);
    assert_eq!(news[0].operation.part, Part::News);
    fail(news);
    assert!(trouble().news.is_some() && trouble().earlier.is_some());
}

/// The reader asks for a branch of the thread that he has open, or of one that he opens. One that could not
/// be read is asked for again with the thread.
#[test]
fn a_branch_that_is_asked_for_is_read_once_and_shown_at_its_end() {
    let core = opened("mnop");
    let branch = || BranchKey("branch_1".into());
    let show = || reads(core.process_event(Event::Show(thread(), branch())));
    let mut asked = show();
    assert_eq!(asked[0].operation.branch, Some(branch()));
    drop(
        core.resolve(&mut asked[0], Err("It is cut.".into()))
            .unwrap(),
    );
    let again = reads(core.process_event(Event::Open(Some(thread()))));
    assert_eq!(again[0].operation.branch, Some(branch()));
    answer(&core, again, "mnuvwxyz", false);
    assert_eq!(window(&core), "wxyz");
    let next = reads(core.process_event(Event::Changed(thread())));
    assert_eq!(next[0].operation.branch, None);
}
