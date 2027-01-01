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
//! Threads are read, and their HTML is made, on threads of their own. What a page has of a thread is brought
//! on block by block: to merge all of it anew would take longer than a key may.

use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
    mem,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use app_core::{
    BlockId, BlockView, Edge, Event, Limits, ListView, Load, Part, Project, ReadList, ThreadId,
    ThreadKey, View, WindowView, find,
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
use maud::{Html, html};
use serde::Deserialize;
use serde_json::json;
use tokio::{
    sync::{mpsc, watch},
    task::{AbortHandle, spawn_blocking},
};
use tokio_stream::wrappers::ReceiverStream;

use super::{
    address,
    conversation::{self, Conversations, Field},
    list::Brought,
    page::{self, Foot},
    reading::{Read, Readings},
};
use crate::{error, harness::Harness, settings_file::Homes};

/// The most blocks a page holds, and the least that the core keeps on each side of a selected one. As the
/// reader comes near to an edge, the window moves on by two margins.
const BOUND: usize = 250;
const MARGIN: usize = 50;

/// How many threads are read at once, and how many tabs go on without a stream, and for how long.
const READS: usize = 4;
const IDLE: usize = 8;
const KEEP: Duration = Duration::from_secs(8 * 60 * 60);

/// How often the machine is told the time.
const TICK: Duration = Duration::from_secs(60);

/// The most events one drawing sends: whether `ai`'s server answers, the sidebar, the title, at most 4 for the
/// thread, 3 for its conversation, and the signals.
const EVENTS: usize = 11;

/// How long a stream waits after it has sent something of a conversation, before it sends more of it. A
/// reply comes in many small pieces, and each time the page takes in the whole of it.
const PACE: Duration = Duration::from_millis(50);

/// The tabs of all pages, as the server's routes share them.
pub struct Tabs {
    homes: Homes,
    /// A name of this start of the server. A page can be left open from an earlier one, whose tabs had
    /// the same numbers.
    name: String,
    began: Instant,
    state: Mutex<Inner>,
    conversations: Arc<Conversations>,
    readings: Readings,
    /// Why `ai`'s server does not answer, while it does not.
    lost: Mutex<Option<String>>,
    /// Told of every change to the machine and to a conversation, for each stream to ask whether there is
    /// something for it.
    news: watch::Sender<()>,
}

/// What a page has, beside the view.
#[derive(Default)]
struct Has {
    /// Whether it says why `ai`'s server does not answer, and what it says; `None` at first.
    lost: Option<Option<String>>,
    /// Of the conversation of its open thread; `None` while no thread stands on the page.
    talk: Option<Talk>,
}

#[derive(Default)]
struct Talk {
    /// Its message field; `None` before it is known where the conversation works.
    field: Option<Field>,
    /// How many parts of the exchange it has, and up to which revision.
    len: usize,
    revision: u64,
}

struct Inner {
    machine: Machine<Arc<Read>>,
    /// The task behind each stream.
    streams: HashMap<StreamId, AbortHandle>,
}

impl Tabs {
    /// `projects` are what the pages list at first, or why there is nothing to list.
    pub fn new(homes: Homes, projects: Result<Vec<Project>, String>) -> Tabs {
        let limits = TabLimits {
            window: Limits::new(BOUND, MARGIN).expect("the margins fit in the window"),
            reads: READS,
            idle: IDLE,
            keep: KEEP,
        };
        let news = watch::Sender::new(());
        Tabs {
            conversations: Arc::new(Conversations::new(homes.clone(), news.clone(), None)),
            readings: Readings::new(homes.clone()),
            lost: Mutex::default(),
            homes,
            name: format!("{:x}", Timestamp::now().as_nanosecond()),
            began: Instant::now(),
            state: Mutex::new(Inner {
                machine: Machine::new(projects, limits),
                streams: HashMap::new(),
            }),
            news,
        }
    }

    /// The same of an `ai app` that runs inside a session of `harness`, if it does: then it only reads.
    pub fn within(mut self, harness: Option<Harness>) -> Tabs {
        let (homes, news) = (self.homes.clone(), self.news.clone());
        self.conversations = Arc::new(Conversations::new(homes, news, harness));
        self
    }

    pub fn homes(&self) -> &Homes {
        &self.homes
    }

    pub fn conversations(&self) -> &Arc<Conversations> {
        &self.conversations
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
        for (read, asked) in out.reads {
            let before = state.machine.before(read).cloned();
            self.read(read, asked, before);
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

    /// Tells the pages which threads there are now, and what `brought` says of them.
    pub fn listed(self: &Arc<Self>, projects: Vec<Project>, brought: Brought) {
        let Brought { changed, is_whole } = brought;
        *self.lost() = None;
        if is_whole {
            self.readings.forget();
        }
        // Whoever reads one from now on reads it as it is.
        {
            let state = self.state();
            for thread in &changed {
                self.readings.changed(thread, state.machine.is_open(thread));
            }
        }
        self.take(Input::Listed {
            projects: Ok(projects),
            changed,
        });
    }

    /// Tells the pages why `ai`'s server does not answer. They keep the list, if they have one.
    pub fn lost_server(self: &Arc<Self>, why: &str, has_list: bool) {
        if has_list {
            *self.lost() = Some(why.to_owned());
            self.news.send_replace(());
            return;
        }
        self.take(Input::Listed {
            projects: Err(why.to_owned()),
            changed: Vec::new(),
        });
    }

    fn lost(&self) -> MutexGuard<'_, Option<String>> {
        self.lost.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The page at `thread`'s address, before its stream has said anything.
    pub fn blank(&self, thread: Option<&ThreadKey>) -> Html {
        let state = self.state();
        let projects = state.machine.index().as_deref().unwrap_or_default();
        page::whole(thread.and_then(|thread| find(projects, thread)))
    }

    /// The thread of this name in the project of this folder.
    pub fn named(&self, of: &ThreadId) -> Option<ThreadKey> {
        let state = self.state();
        let projects = state.machine.index().as_ref().ok()?;
        let mut threads = projects
            .iter()
            .filter(|p| p.folder.as_ref() == Some(&of.project))
            .flat_map(|p| &p.threads);
        threads.find(|t| t.name == of.name).map(|t| t.key.clone())
    }

    /// Reads what is `asked` for and tells the machine, also when that fails or panics. Where a conversation
    /// of the thread works is looked up beside that, since that can take longer. `before` is what the tab has
    /// of it.
    fn read(self: &Arc<Self>, read: ReadId, asked: ReadList, before: Option<Arc<Read>>) {
        if asked.part == Part::End {
            let (tabs, thread) = (self.clone(), asked.thread.clone());
            spawn_blocking(move || {
                let of = tabs.in_folder(&thread);
                tabs.conversations.look_up(&thread, of.as_ref());
            });
        }
        let tabs = self.clone();
        tokio::spawn(async move {
            let own = tabs.clone();
            let reads = move || own.readings.read(&asked, before.as_deref());
            let result = match spawn_blocking(reads).await {
                Ok(Ok(read)) => Ok(read),
                Ok(Err(e)) => Err(error::line(&e)),
                Err(_) => Err(
                    "ai app failed while it read this thread. The terminal it runs in says where."
                        .into(),
                ),
            };
            tabs.take(Input::ReadDone { read, result });
        });
    }

    /// The thread of the folders under `~/ai/projects` that has the name of `thread`.
    fn in_folder(&self, thread: &ThreadKey) -> Option<ThreadId> {
        let state = self.state();
        let (project, thread) = find(state.machine.index().as_ref().ok()?, thread)?;
        page::in_folder(project, thread)
    }

    /// Sends what `stream` is to say, until its page has closed it or the machine ends it.
    async fn say(self: Arc<Self>, stream: StreamId, out: mpsc::Sender<Result<Sent, Infallible>>) {
        let mut news = self.news.subscribe();
        let mut before: Option<View> = None;
        let mut has = Has::default();
        // When it may send more of a conversation.
        let mut from = tokio::time::Instant::now();
        // The page has taken all of the last drawing once there is room for another. One that falls
        // behind is sent the latest view, and not each on the way to it.
        while let Ok(room) = out.reserve_many(EVENTS).await {
            news.mark_unchanged();
            let drawing = self.state().machine.draw(stream);
            let open = before.as_ref().and_then(|view| view.open.as_ref());
            if drawing.is_none() && !self.has_more(open, &has) {
                drop(room);
                tokio::select! {
                    _ = news.changed() => continue,
                    () = out.closed() => break,
                }
            }
            if drawing.is_none() && tokio::time::Instant::now() < from {
                drop(room);
                tokio::select! {
                    () = tokio::time::sleep_until(from) => continue,
                    _ = news.changed() => continue,
                    () = out.closed() => break,
                }
            }
            let (tabs, last, mut had) = (self.clone(), before.take(), mem::take(&mut has));
            let made = spawn_blocking(move || match drawing {
                Some(drawing) => {
                    let events = tabs.events(last.as_ref(), &drawing, &mut had);
                    (events, Some(drawing.view), had)
                }
                None => {
                    let mut events = tabs.server_lost(&mut had);
                    if let Some(thread) = last.as_ref().and_then(|view| view.open.as_ref()) {
                        events.extend(tabs.more(thread, &mut had));
                    }
                    (events, last, had)
                }
            });
            let Ok((events, view, now)) = made.await else {
                break;
            };
            (before, has) = (view, now);
            from = tokio::time::Instant::now() + PACE;
            room.zip(events).for_each(|(place, e)| place.send(Ok(e)));
        }
        let mut state = self.state();
        state.streams.remove(&stream);
        self.take_in(&mut state, Input::StreamEnded(stream));
    }

    /// What brings a page to `drawing`, at most [`EVENTS`]. `before` is the view this stream sent last;
    /// at first it knows nothing of what is on the page.
    fn events(
        &self,
        before: Option<&View>,
        drawing: &Drawing<Arc<Read>>,
        has: &mut Has,
    ) -> Vec<Sent> {
        let view = &drawing.view;
        let mut events = self.server_lost(has);
        let is_listed_anew = before.is_none_or(|b| b.index != view.index);
        if is_listed_anew || before.is_none_or(|b| b.open != view.open) {
            let sidebar = page::sidebar(view);
            events.push(elements(sidebar, ElementPatchMode::Outer));
            let title = PatchElements::new(one_line(page::title(page::opened(view))));
            events.push(title.selector("title").into());
        }
        let html = |b: &BlockView| drawing.text.as_ref()?.html(&b.id);
        if let Some(brought) = before.and_then(|b| brought(b, view, html)) {
            events.extend(brought);
            if let Some(thread) = &view.open {
                events.extend(self.more(thread, has));
            }
        } else if let Some(before) = before.filter(|b| stands(b) == stands(view)) {
            let heading = one_line(page::heading(view));
            if one_line(page::heading(before)) != heading {
                events.push(PatchElements::new(heading).into());
            }
        } else {
            let foot = self.foot(view, has);
            let main = page::main(view, foot.as_ref(), html);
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

    /// That `ai`'s server does not answer, or does again, where the page does not say so.
    fn server_lost(&self, has: &mut Has) -> Vec<Sent> {
        let now = self.lost().clone();
        if has.lost.as_ref() == Some(&now) {
            return Vec::new();
        }
        let says = page::server_lost(now.as_deref());
        has.lost = Some(now);
        vec![elements(says, ElementPatchMode::Outer)]
    }

    /// The whole of the conversation of the thread that `view` shows, once its blocks are there, and its
    /// message field. `has` is then what the page has.
    fn foot(&self, view: &View, has: &mut Has) -> Option<Foot> {
        has.talk = None;
        let list = view.list.as_ref()?;
        let Load::Loaded(_) = &list.window else {
            return None;
        };
        let talk = has.talk.insert(Talk::default());
        let now = self.conversations.drawing(&list.thread, 0)?;
        let foot = Foot {
            exchange: conversation::parts(&now.parts),
            field: Some(self.field(&list.thread, &now.field)),
        };
        *talk = Talk {
            field: Some(now.field),
            len: now.len,
            revision: now.revision,
        };
        Some(foot)
    }

    fn field(&self, thread: &ThreadKey, field: &Field) -> Html {
        let state = self.state();
        let projects = state.machine.index().as_deref().unwrap_or_default();
        let name = find(projects, thread).map_or("", |(_, t)| &t.name);
        conversation::field(thread, name, field)
    }

    /// Whether there is more than the page has, beside the view: of the conversation of its `open` thread,
    /// or of whether `ai`'s server answers.
    fn has_more(&self, open: Option<&ThreadKey>, has: &Has) -> bool {
        let has_more_said = open.zip(has.talk.as_ref()).is_some_and(|(thread, talk)| {
            self.conversations
                .has_more(thread, talk.revision, talk.field.as_ref())
        });
        has_more_said || has.lost.as_ref() != Some(&self.lost())
    }

    /// What of the conversation of `thread` the page does not have yet: what has changed of it, and the
    /// parts that are new, which go at its end.
    fn more(&self, thread: &ThreadKey, has: &mut Has) -> Vec<Sent> {
        let Some(talk) = &mut has.talk else {
            return Vec::new();
        };
        let Some(now) = self.conversations.drawing(thread, talk.revision) else {
            return Vec::new();
        };
        let (new, changed): (Vec<_>, Vec<_>) =
            now.parts.into_iter().partition(|(at, _)| *at >= talk.len);
        let mut events = Vec::new();
        let is_other = talk.field.as_ref().is_some_and(|had| *had != now.field);
        if !changed.is_empty() || is_other {
            let html = html! {
                (conversation::parts(&changed))
                @if is_other { (conversation::pieces(thread, &now.field)) }
            };
            events.push(elements(html, ElementPatchMode::Outer));
        }
        let mut append = |html, to: &str| {
            let new = PatchElements::new(one_line(html)).selector(to);
            events.push(new.mode(ElementPatchMode::Append).into());
        };
        if !new.is_empty() {
            append(conversation::parts(&new), "#live");
        }
        if talk.field.is_none() {
            append(self.field(thread, &now.field), "#thread");
        }
        *talk = Talk {
            field: Some(now.field),
            len: now.len,
            revision: now.revision,
        };
        events
    }
}

/// What the thread's part of the page is made from, but for its title bar.
fn stands(view: &View) -> (Load<()>, Option<&ThreadKey>, Option<&ListView>) {
    let index = match &view.index {
        Load::Waiting => Load::Waiting,
        Load::Failed(e) => Load::Failed(e.clone()),
        Load::Loaded(_) => Load::Loaded(()),
    };
    (index, view.missing.as_ref(), view.list.as_ref())
}

/// What brings a page that shows the blocks of a thread from `before` to `now`, where it shows the same
/// thread still, at most 4 events; `None` elsewhere. What stands around the blocks stays, with the reader's
/// focus in the message field.
fn brought(
    before: &View,
    now: &View,
    html: impl Fn(&BlockView) -> Option<Html>,
) -> Option<Vec<Sent>> {
    let (Load::Loaded(_), Load::Loaded(_)) = (&before.index, &now.index) else {
        return None;
    };
    let (old, new) = (before.list.as_ref()?, now.list.as_ref()?);
    let (Load::Loaded(was), Load::Loaded(is)) = (&old.window, &new.window) else {
        return None;
    };
    if old.thread != new.thread {
        return None;
    }
    let Moved {
        gone,
        above,
        changed,
        below,
    } = moved(was, is).unwrap_or_else(|| Moved {
        gone: was.blocks.iter().collect(),
        above: &[],
        changed: Vec::new(),
        below: &is.blocks,
    });
    let mut events = Vec::new();
    if !gone.is_empty() {
        let bars = gone.iter().filter_map(|b| Some(page::bar(&b.starts?)));
        let ids = gone.iter().map(|b| page::element(&b.id)).chain(bars);
        let all: Vec<String> = ids.map(|id| format!("#{id}")).collect();
        events.push(PatchElements::new_remove(all.join(",")).into());
    }
    let mut put = |blocks: &[BlockView], at: &str, mode| {
        if !blocks.is_empty() {
            let blocks = PatchElements::new(one_line(page::blocks(blocks, &html)));
            events.push(blocks.selector(at).mode(mode).into());
        }
    };
    put(above, "#continued", ElementPatchMode::After);
    put(below, "#later", ElementPatchMode::Before);
    let mut merged: String = changed
        .into_iter()
        .map(|b| one_line(page::article(b, html(b))))
        .collect();
    for (was, is) in [
        (page::heading(before), page::heading(now)),
        (page::before(old, was), page::before(new, is)),
        (page::after(was), page::after(is)),
        (page::trouble(old), page::trouble(new)),
        (page::others(old), page::others(new)),
    ] {
        let is = one_line(is);
        if one_line(was) != is {
            merged += &is;
        }
    }
    if !merged.is_empty() {
        events.push(PatchElements::new(merged).into());
    }
    Some(events)
}

/// How a window came from another.
struct Moved<'a> {
    gone: Vec<&'a BlockView>,
    above: &'a [BlockView],
    changed: Vec<&'a BlockView>,
    below: &'a [BlockView],
}

/// `None` where nothing of the one is in the other, or the bars of the turns stand otherwise among what is.
fn moved<'a>(was: &'a WindowView, is: &'a WindowView) -> Option<Moved<'a>> {
    let old: HashMap<&BlockId, &BlockView> = was.blocks.iter().map(|b| (&b.id, b)).collect();
    let new: HashSet<&BlockId> = is.blocks.iter().map(|b| &b.id).collect();
    let is_old = |b: &BlockView| old.contains_key(&b.id);
    let first = is.blocks.iter().position(is_old)?;
    let last = is.blocks.iter().rposition(is_old)?;
    let mut changed = Vec::new();
    for b in &is.blocks[first..=last] {
        let was = old.get(&b.id)?;
        if was.starts != b.starts {
            return None;
        }
        if *was != b {
            changed.push(b);
        }
    }
    let gone = was.blocks.iter().filter(|b| !new.contains(&b.id));
    Some(Moved {
        gone: gone.collect(),
        above: &is.blocks[..first],
        changed,
        below: &is.blocks[last + 1..],
    })
}

/// What a page says of itself when it asks for a stream.
#[derive(Deserialize)]
pub struct Page {
    /// The id its last stream gave it, or nothing.
    tab: String,
    /// The path in its address, and the query.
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
        branch: address::branch(&page.address),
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
    #[serde(flatten)]
    what: What,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
enum What {
    /// The path in the page's address, which has changed, or the whole address of a branch that the reader
    /// asks for.
    Open(String),
    /// The reader has come near to the first or the last block on the page, of which this is the element's id.
    Earlier(String),
    Later(String),
    /// The reader goes to the end of the thread: to what he wrote there.
    End(()),
}

/// `POST /events`.
pub async fn event(
    State(tabs): State<Arc<Tabs>>,
    ReadSignals(said): ReadSignals<Said>,
) -> Response {
    let reach = |edge, element: &str| Event::Reach(edge, page::block_of(element));
    let event = match said.what {
        // As for a stream, an address that is no thread's is that of the page without one.
        What::Open(address) => match (address::thread(&address), address::branch(&address)) {
            (Some(thread), Some(branch)) => Event::Show(thread, branch),
            (thread, _) => Event::Open(thread),
        },
        What::Earlier(at) => reach(Edge::First, &at),
        What::Later(at) => reach(Edge::Last, &at),
        What::End(_) => Event::ToEnd,
    };
    let answer = tabs.tab(&said.tab).and_then(|tab| {
        tabs.take(Input::Post {
            tab,
            number: said.number,
            event,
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
