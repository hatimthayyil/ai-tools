//! The core inside a plain Rust program: a task holds the core, and other tasks answer its requests.
//! What the core does is checked against the specification, elsewhere.

use app_core::{
    Block, BlockId, Core, Effect, Event, Kind, Limits, Load, Project, ReadIndex, ReadList, Thread,
    ThreadId, Turn, View,
};
use crux_core::{Request, ResolveError};
use jiff::Timestamp;
use tokio::sync::mpsc;

/// What reaches the task that holds the core.
enum Message {
    Event(Event),
    Index(Request<ReadIndex>, Vec<Project>),
    List(Request<ReadList>, Vec<Block>),
}

/// Holds a core until a list is on the screen. Gives the view, and the effects in their order.
async fn page(mut inbox: mpsc::Receiver<Message>, server: mpsc::Sender<Message>) -> (View, String) {
    let core = Core::new();
    let mut seen = String::new();
    loop {
        let effects = match inbox.recv().await.unwrap() {
            Message::Event(event) => core.process_event(event),
            Message::Index(mut request, index) => core.resolve(&mut request, Ok(index)).unwrap(),
            Message::List(mut request, blocks) => {
                let effects = core.resolve(&mut request, Ok(blocks)).unwrap();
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
                            .send(Message::List(request, blocks()))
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

fn thread() -> ThreadId {
    ThreadId {
        project: "oven".into(),
        name: "main".into(),
    }
}

fn index() -> Vec<Project> {
    vec![Project {
        folder: "oven".into(),
        error: None,
        threads: vec![Thread {
            name: "main".into(),
            turns: Some(1),
            last_active: Some(Timestamp::UNIX_EPOCH),
            error: None,
        }],
    }]
}

fn blocks() -> Vec<Block> {
    ["question", "answer"]
        .map(|id| Block {
            id: BlockId(id.into()),
            revision: 0,
            kind: Kind::User,
            turn: Turn {
                number: 0,
                time: Timestamp::UNIX_EPOCH,
            },
        })
        .into()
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
