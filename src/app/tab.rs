//! What stands around the machine that holds the tabs ([`Machine`]): the streams, the events of the
//! pages, the readings of threads, and the clock. Which stream is told what, and when a tab ends, the
//! machine decides.
//!
//! - `GET /events` is a page's stream. Datastar closes it while the tab is hidden, so that hidden tabs
//!   hold none of the six connections a browser opens to one server, and asks for another when the tab
//!   is shown. The page then names its tab, and the stream attaches to it.
//! - `POST /events` brings one event. It is answered once the core has it, under the machine's lock.
//! - `POST /leave` is the page's goodbye.
//!
//! Threads are read, and their HTML is made, on threads of their own.

use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use app_core::{
    BlockId, Event, Limits, ThreadId, View,
    tabs::{Answer, Drawing, Input, ReadId, StreamId, TabId, TabLimits, Tabs as Machine},
};
use axum::{
    extract::State,
    http::StatusCode,
    response::{
        IntoResponse, Response,
        sse::{Event as Sent, KeepAlive, Sse},
    },
};
use datastar::{
    axum::ReadSignals,
    consts::ElementPatchMode,
    prelude::{PatchElements, PatchSignals},
};
use jiff::Timestamp;
use maud::Html;
use serde::Deserialize;
use serde_json::json;
use tokio::{
    sync::{mpsc, watch},
    task::{AbortHandle, spawn_blocking},
};
use tokio_stream::wrappers::ReceiverStream;

use super::{
    Index, address,
    blocks::{self, List, Text},
    page,
};
use crate::{error, settings_file::Homes};

/// The most blocks a page holds, and the least it keeps on each side of the selected one. Until the
/// window moves, the reader reaches no more than these.
const BOUND: usize = 250;
const MARGIN: usize = 50;

/// How many threads are read at once, and how many tabs go on without a stream, and for how long.
const READS: usize = 4;
const IDLE: usize = 8;
const KEEP: Duration = Duration::from_secs(8 * 60 * 60);

/// How often the machine is told the time.
const TICK: Duration = Duration::from_secs(60);

/// The most events one drawing sends: the sidebar, the title, the thread, and the signals.
const EVENTS: usize = 4;

/// The tabs of all pages, as the server's routes share them.
pub struct Tabs {
    homes: Homes,
    /// When the index was read. The machine has the rest of it.
    read: Timestamp,
    /// A name of this start of the server. A page can be left open from an earlier one, whose tabs had
    /// the same numbers.
    name: String,
    began: Instant,
    state: Mutex<Inner>,
    /// Told of every change to the machine, for each stream to ask whether there is something for it.
    news: watch::Sender<()>,
}

struct Inner {
    machine: Machine<Arc<Read>>,
    /// The task behind each stream.
    streams: HashMap<StreamId, AbortHandle>,
}

/// A thread that was read: what its blocks say, and the HTML of those that were sent.
struct Read {
    texts: HashMap<BlockId, Text>,
    html: Mutex<HashMap<BlockId, Html>>,
}

impl Read {
    /// The HTML of block `id`, made the first time.
    fn html(&self, id: &BlockId) -> Option<Html> {
        let text = self.texts.get(id)?;
        let mut made = self.html.lock().unwrap_or_else(PoisonError::into_inner);
        let html = made.entry(id.clone());
        Some(html.or_insert_with(|| page::block(text)).clone())
    }
}

impl Tabs {
    pub fn new(homes: Homes, index: Index) -> Tabs {
        let limits = TabLimits {
            window: Limits::new(BOUND, MARGIN).expect("the margins fit in the window"),
            reads: READS,
            idle: IDLE,
            keep: KEEP,
        };
        Tabs {
            homes,
            read: index.read,
            name: format!("{:x}", index.read.as_nanosecond()),
            began: Instant::now(),
            state: Mutex::new(Inner {
                machine: Machine::new(index.projects, limits),
                streams: HashMap::new(),
            }),
            news: watch::Sender::new(()),
        }
    }

    pub fn homes(&self) -> &Homes {
        &self.homes
    }

    fn state(&self) -> MutexGuard<'_, Inner> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The tab's id as its page has it.
    fn id(&self, tab: TabId) -> String {
        format!("{}-{}", self.name, tab.0)
    }

    /// The tab that a page names, if it is of this start.
    fn tab(&self, id: &str) -> Option<TabId> {
        let number = id.strip_prefix(&self.name)?.strip_prefix('-')?;
        number.parse().ok().map(TabId)
    }

    /// Tells the machine `input`, and does what comes of it.
    fn take(self: &Arc<Self>, input: Input<Arc<Read>>) -> Option<Answer> {
        self.take_in(&mut self.state(), input)
    }

    fn take_in(self: &Arc<Self>, state: &mut Inner, input: Input<Arc<Read>>) -> Option<Answer> {
        let out = state.machine.take(input);
        for stream in out.ends {
            if let Some(task) = state.streams.remove(&stream) {
                task.abort();
            }
        }
        for (read, thread) in out.reads {
            self.read(read, thread);
        }
        self.news.send_replace(());
        out.answer
    }

    /// Tells the machine the time, for as long as the server runs.
    pub async fn keep_time(self: Arc<Self>) {
        let mut minute = tokio::time::interval(TICK);
        loop {
            minute.tick().await;
            self.take(Input::Clock(self.began.elapsed()));
        }
    }

    /// Reads `thread` and tells the machine, also when that fails or panics.
    fn read(self: &Arc<Self>, read: ReadId, thread: ThreadId) {
        let tabs = self.clone();
        tokio::spawn(async move {
            let homes = tabs.homes.clone();
            let result = match spawn_blocking(move || blocks::read(&homes, &thread)).await {
                Ok(Ok(List { blocks, texts })) => {
                    let html = Mutex::default();
                    Ok((blocks, Arc::new(Read { texts, html })))
                }
                Ok(Err(e)) => Err(error::line(&e)),
                Err(_) => Err(
                    "ai app failed while it read this thread. The terminal it runs in says where."
                        .into(),
                ),
            };
            tabs.take(Input::ReadDone { read, result });
        });
    }

    /// Sends what `stream` is to say, until its page has closed it or the machine ends it.
    async fn say(self: Arc<Self>, stream: StreamId, out: mpsc::Sender<Result<Sent, Infallible>>) {
        let mut news = self.news.subscribe();
        let mut before = None;
        // The page has taken all of the last drawing once there is room for another. One that falls
        // behind is sent the latest view, and not each on the way to it.
        while let Ok(room) = out.reserve_many(EVENTS).await {
            news.mark_unchanged();
            let drawing = self.state().machine.draw(stream);
            let Some(drawing) = drawing else {
                drop(room);
                tokio::select! {
                    _ = news.changed() => continue,
                    () = out.closed() => break,
                }
            };
            let (tabs, last) = (self.clone(), before.take());
            let made = spawn_blocking(move || {
                let events = tabs.events(last.as_ref(), &drawing);
                (events, drawing.view)
            });
            let Ok((events, view)) = made.await else {
                break;
            };
            before = Some(view);
            room.zip(events).for_each(|(place, e)| place.send(Ok(e)));
        }
        let mut state = self.state();
        state.streams.remove(&stream);
        self.take_in(&mut state, Input::StreamEnded(stream));
    }

    /// What brings a page to `drawing`, at most [`EVENTS`]. `before` is the view this stream sent last;
    /// at first it knows nothing of what is on the page.
    fn events(&self, before: Option<&View>, drawing: &Drawing<Arc<Read>>) -> Vec<Sent> {
        let view = &drawing.view;
        let mut events = Vec::new();
        let is_opened = before.is_none_or(|b| b.open != view.open);
        if is_opened || before.is_none_or(|b| b.index != view.index) {
            let sidebar = page::sidebar(view, Some(&self.read));
            events.push(elements(sidebar, ElementPatchMode::Outer));
        }
        if is_opened {
            let title =
                PatchElements::new(one_line(page::title(view.open.as_ref()))).selector("title");
            events.push(title.into());
        }
        let shown = |v: &View| (v.index.clone(), v.missing.clone(), v.list.clone());
        if before.is_none_or(|b| shown(b) != shown(view)) {
            let main = page::main(view, |b| drawing.text.as_ref()?.html(&b.id));
            // A page that comes back has most of this on it, and merging leaves alone what is the same,
            // with the reader's place in it. Later another list takes the place of the last one, and to
            // look for what stays would take about 0.1 s.
            let mode = match before {
                None => ElementPatchMode::Outer,
                Some(_) => ElementPatchMode::Replace,
            };
            events.push(elements(main, mode));
        }
        let mut signals = json!({});
        if let Some(tab) = drawing.tab {
            // With the tab comes what an earlier one may have left there.
            signals = json!({"tab": self.id(tab), "show": {"number": 0, "block": ""}});
        }
        if let Some(show) = &drawing.show {
            signals["show"] = json!({"number": show.number, "block": page::element(&show.block)});
        }
        events.push(PatchSignals::new(signals.to_string()).into());
        events
    }
}

/// What a page says of itself when it asks for a stream.
#[derive(Deserialize)]
pub struct Page {
    /// The id its last stream gave it, or nothing.
    tab: String,
    /// The path in its address.
    address: String,
    /// The number of the last request to bring a block into sight that it carried out.
    shown: u64,
}

/// `GET /events`.
pub async fn stream(
    State(tabs): State<Arc<Tabs>>,
    ReadSignals(page): ReadSignals<Page>,
) -> Response {
    let (out, events) = mpsc::channel(EVENTS);
    let attach = Input::Attach {
        tab: tabs.tab(&page.tab),
        address: address::thread(&page.address),
        shown: page.shown,
    };
    {
        let mut state = tabs.state();
        if let Some(Answer::Attached(stream)) = tabs.take_in(&mut state, attach) {
            let task = tokio::spawn(tabs.clone().say(stream, out));
            state.streams.insert(stream, task.abort_handle());
        }
    }
    Sse::new(ReceiverStream::new(events))
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// An event of the page.
#[derive(Deserialize)]
pub struct Said {
    tab: String,
    number: u64,
    /// The path in the page's address, which has changed.
    open: String,
}

/// `POST /events`.
pub async fn event(
    State(tabs): State<Arc<Tabs>>,
    ReadSignals(said): ReadSignals<Said>,
) -> Response {
    // As for a stream, an address that is no thread's is that of the page without one.
    let thread = address::thread(&said.open);
    let answer = tabs.tab(&said.tab).and_then(|tab| {
        tabs.take(Input::Post {
            tab,
            number: said.number,
            event: Event::Open(thread),
        })
    });
    match answer {
        Some(Answer::Taken) => StatusCode::NO_CONTENT.into_response(),
        Some(Answer::TooEarly) => {
            (StatusCode::CONFLICT, "An earlier event has not come.\n").into_response()
        }
        _ => no_tab(),
    }
}

#[derive(Deserialize)]
pub struct Goodbye {
    tab: String,
}

/// `POST /leave`.
pub async fn leave(
    State(tabs): State<Arc<Tabs>>,
    ReadSignals(page): ReadSignals<Goodbye>,
) -> Response {
    let Some(tab) = tabs.tab(&page.tab) else {
        return no_tab();
    };
    tabs.take(Input::Leave(tab));
    StatusCode::NO_CONTENT.into_response()
}

fn no_tab() -> Response {
    (StatusCode::NOT_FOUND, "There is no such tab.\n").into_response()
}

/// The event that puts `html` in place of the element that has its id.
fn elements(html: Html, mode: ElementPatchMode) -> Sent {
    PatchElements::new(one_line(html)).mode(mode).into()
}

/// `html` without a carriage return, which would end a line of the stream in the middle of a text.
fn one_line(html: Html) -> String {
    html.into_string().replace('\r', "&#13;")
}
