//! The tabs: what stands on the server between each page and its core.
//!
//! A page has one tab, and the tab holds the page's core. A stream is only the way a page is told things:
//! it ends when the page is hidden, and when the page is shown another attaches, and everything is as it
//! was. A tab ends when its page says goodbye, or when it was long without a stream; a page that comes
//! back after that gets a new one.
//!
//! [`Tabs`] is one machine for all tabs, without a stream, thread, file or clock of its own. The
//! program around it says what happens ([`Input`]) and does what comes back ([`Output`]). Its rules
//! are the properties of `spec/app_tab.qnt`.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    time::Duration,
};

use crux_core::Request;

use crate::{
    Core,
    index::{Project, ThreadKey},
    list::{BranchKey, Reading},
    request::{BringIntoSight, Effect, ReadList},
    state::{Event, Limits},
    view::View,
};

/// A tab. The number of an ended one is not given again.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TabId(pub u64);

/// A stream of what a page shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StreamId(pub u64);

/// A reading of a thread for one tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReadId(pub u64);

/// How much the tabs may hold and do.
#[derive(Clone, Copy, Debug)]
pub struct TabLimits {
    /// Of each core's windows.
    pub window: Limits,
    /// The most threads that are read at once.
    pub reads: usize,
    /// The most tabs that go on without a stream.
    pub idle: usize,
    /// How long a tab goes on without one.
    pub keep: Duration,
}

/// What happens to the tabs. `T` is what is read of a thread beside its blocks; the machine keeps it
/// with the tab and does not look into it.
#[derive(Debug)]
pub enum Input<T> {
    /// A page asks for a stream. It names the tab it has, the thread in its address, and the number of
    /// the last request to bring a block into sight that it carried out, or 0.
    Attach {
        tab: Option<TabId>,
        address: Option<ThreadKey>,
        /// The branch of it that the address names, if it does.
        branch: Option<BranchKey>,
        shown: u64,
    },
    /// The connection closed, whoever closed it.
    StreamEnded(StreamId),
    /// An event of the page. It numbers them from 1.
    Post {
        tab: TabId,
        number: u64,
        event: Event,
    },
    ReadDone {
        read: ReadId,
        result: Result<(Reading, T), String>,
    },
    /// The projects and threads that there are now, or why that is not known, and those of the threads that
    /// have changed.
    Listed {
        projects: Result<Vec<Project>, String>,
        changed: Vec<ThreadKey>,
    },
    /// The page is unloaded.
    Leave(TabId),
    /// The time since the program started. It is said now and then, and a tab's time without a stream is
    /// counted from the last that was said.
    Clock(Duration),
}

/// What the program around the machine is to do.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Output {
    /// To [`Input::Attach`] and [`Input::Post`].
    pub answer: Option<Answer>,
    /// The streams to close.
    pub ends: Vec<StreamId>,
    /// The threads to begin to read now. Each is to come back as [`Input::ReadDone`], with an error if
    /// it fails, also when its tab has ended.
    pub reads: Vec<(ReadId, ReadList)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Attached(StreamId),
    /// The core has the event, from now or from before.
    Taken,
    /// An event before this one has not come.
    TooEarly,
    NoTab,
}

/// What a stream says.
#[derive(Clone, Debug)]
pub struct Drawing<T> {
    /// The stream's tab, in its first drawing only.
    pub tab: Option<TabId>,
    pub view: View,
    /// Carried out once the view is on the page.
    pub show: Option<BringIntoSight>,
    /// What was read beside the blocks of the thread shown, once they are loaded.
    pub text: Option<T>,
}

/// The tabs of all pages.
#[derive(Debug)]
pub struct Tabs<T> {
    index: Result<Vec<Project>, String>,
    limits: TabLimits,
    held: BTreeMap<TabId, Tab<T>>,
    /// The tabs without a stream, and since when. The one longest without comes first.
    idle: VecDeque<(TabId, Duration)>,
    /// What is being read, also for tabs that have ended.
    reading: HashMap<ReadId, Asked>,
    /// What is still to be read, in the order it was asked for.
    queue: VecDeque<(ReadId, Asked)>,
    now: Duration,
    /// How many tabs, streams and reads there have been.
    tabs: u64,
    streams: u64,
    reads: u64,
}

/// A core's request for a thread.
#[derive(Debug)]
struct Asked {
    tab: TabId,
    request: Request<ReadList>,
}

struct Tab<T> {
    core: Core,
    /// The number of the page's last event.
    last: u64,
    /// The core's latest request to bring a block into sight.
    sight: Option<BringIntoSight>,
    read: HashMap<ThreadKey, T>,
    stream: Option<Stream>,
}

impl<T> std::fmt::Debug for Tab<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tab")
            .field("last", &self.last)
            .field("stream", &self.stream)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct Stream {
    id: StreamId,
    /// The view of its last drawing.
    drew: Option<View>,
    /// The number of the last request for sight that its page has.
    shown: u64,
}

impl<T: Clone> Tabs<T> {
    /// No tab yet. Every core gets `index` as it starts.
    pub fn new(index: Result<Vec<Project>, String>, limits: TabLimits) -> Tabs<T> {
        Tabs {
            index,
            limits,
            held: BTreeMap::new(),
            idle: VecDeque::new(),
            reading: HashMap::new(),
            queue: VecDeque::new(),
            now: Duration::ZERO,
            tabs: 0,
            streams: 0,
            reads: 0,
        }
    }

    pub fn take(&mut self, input: Input<T>) -> Output {
        let mut out = Output::default();
        match input {
            Input::Attach {
                tab,
                address,
                branch,
                shown,
            } => {
                self.streams += 1;
                let id = StreamId(self.streams);
                let stream = |shown| {
                    Some(Stream {
                        id,
                        drew: None,
                        shown,
                    })
                };
                match tab.and_then(|t| Some((t, self.held.get_mut(&t)?))) {
                    Some((name, tab)) => {
                        out.ends.extend(tab.stream.take().map(|s| s.id));
                        tab.stream = stream(shown);
                        self.idle.retain(|(t, _)| *t != name);
                    }
                    // The page's number was of another core.
                    None => self.begin_tab(
                        stream(0),
                        match (address, branch) {
                            (Some(thread), Some(branch)) => Event::Show(thread, branch),
                            (address, _) => Event::Open(address),
                        },
                    ),
                }
                out.answer = Some(Answer::Attached(id));
            }
            Input::StreamEnded(stream) => self.stream_ended(stream),
            Input::Post { tab, number, event } => {
                out.answer = Some(match self.held.get_mut(&tab) {
                    None => Answer::NoTab,
                    Some(t) if number > t.last + 1 => Answer::TooEarly,
                    Some(t) if number <= t.last => Answer::Taken,
                    Some(t) => {
                        t.last = number;
                        self.give(tab, event);
                        Answer::Taken
                    }
                });
            }
            Input::ReadDone { read, result } => self.read_done(read, result),
            Input::Listed { projects, changed } => {
                self.index = projects;
                for tab in self.held.keys().copied().collect::<Vec<_>>() {
                    self.give(tab, Event::Listed(self.index.clone()));
                    for thread in &changed {
                        self.give(tab, Event::Changed(thread.clone()));
                    }
                }
            }
            Input::Leave(tab) => out.ends.extend(self.end(tab)),
            Input::Clock(now) => {
                self.now = now;
                while let Some(&(tab, since)) = self.idle.front()
                    && now.saturating_sub(since) >= self.limits.keep
                {
                    self.end(tab);
                }
            }
        }
        out.reads = self.begin_reads();
        out
    }

    /// What `stream` is to say now that it has room; `None` when its page has all there is, or when it
    /// is no tab's stream any more. Its first drawing is the whole view, and so is each after it: what
    /// of it is new to the page is for the caller to find.
    pub fn draw(&mut self, stream: StreamId) -> Option<Drawing<T>> {
        let (&id, tab) = self.held.iter_mut().find(|(_, t)| t.has(stream))?;
        let stream = tab.stream.as_mut()?;
        let view = tab.core.view();
        let show = tab.sight.clone().filter(|s| s.number > stream.shown);
        if stream.drew.as_ref() == Some(&view) && show.is_none() {
            return None;
        }
        if let Some(s) = &show {
            stream.shown = s.number;
        }
        let is_first = stream.drew.replace(view.clone()).is_none();
        Some(Drawing {
            tab: is_first.then_some(id),
            text: view.open.as_ref().and_then(|t| tab.read.get(t)).cloned(),
            view,
            show,
        })
    }

    /// The projects and threads that every core has, or why there are none to have.
    pub fn index(&self) -> &Result<Vec<Project>, String> {
        &self.index
    }

    /// What the tab that `read` is for has read of the same thread before.
    pub fn before(&self, read: ReadId) -> Option<&T> {
        let Asked { tab, request } = self.reading.get(&read)?;
        self.held.get(tab)?.read.get(&request.operation.thread)
    }

    /// What was read beside the blocks of the thread that the tab of `stream` has open.
    pub fn read_by(&self, stream: StreamId) -> Option<&T> {
        let tab = self.held.values().find(|t| t.has(stream))?;
        tab.read.get(tab.core.view().open.as_ref()?)
    }

    /// What was read beside the blocks of `thread`, where `tab` has that open.
    pub fn read_of(&self, tab: TabId, thread: &ThreadKey) -> Option<&T> {
        let tab = self.held.get(&tab)?;
        let is_open = tab.core.view().open.as_ref() == Some(thread);
        tab.read.get(thread).filter(|_| is_open)
    }

    /// Whether a tab has `thread` open.
    pub fn is_open(&self, thread: &ThreadKey) -> bool {
        let mut tabs = self.held.values();
        tabs.any(|t| t.core.view().open.as_ref() == Some(thread))
    }

    /// A new tab, whose core has the index and follows the page's address.
    fn begin_tab(&mut self, stream: Option<Stream>, opens: Event) {
        self.tabs += 1;
        let id = TabId(self.tabs);
        let tab = Tab {
            core: Core::new(),
            last: 0,
            sight: None,
            read: HashMap::new(),
            stream,
        };
        self.held.insert(id, tab);
        self.give(id, Event::Start(self.limits.window));
        self.give(id, opens);
    }

    /// Its tab goes on without it.
    fn stream_ended(&mut self, stream: StreamId) {
        let Some((&id, tab)) = self.held.iter_mut().find(|(_, t)| t.has(stream)) else {
            return;
        };
        tab.stream = None;
        self.idle.push_back((id, self.now));
        if self.idle.len() > self.limits.idle
            && let Some(&(longest, _)) = self.idle.front()
        {
            self.end(longest);
        }
    }

    /// Ends `tab` and gives the stream it had. What is being read for it is still read, and dropped.
    fn end(&mut self, tab: TabId) -> Option<StreamId> {
        self.idle.retain(|(t, _)| *t != tab);
        self.queue.retain(|(_, asked)| asked.tab != tab);
        Some(self.held.remove(&tab)?.stream?.id)
    }

    fn give(&mut self, id: TabId, event: Event) {
        if let Some(tab) = self.held.get(&id) {
            let effects = tab.core.process_event(event);
            self.carry_out(id, effects);
        }
    }

    fn read_done(&mut self, read: ReadId, result: Result<(Reading, T), String>) {
        let Some(Asked {
            tab: id,
            mut request,
        }) = self.reading.remove(&read)
        else {
            return;
        };
        let Some(tab) = self.held.get_mut(&id) else {
            return;
        };
        let reading = result.map(|(reading, text)| {
            tab.read.insert(request.operation.thread.clone(), text);
            reading
        });
        let effects = tab.core.resolve(&mut request, reading);
        self.carry_out(id, effects.expect("a read is done once"));
    }

    /// Does what the core of `id` asks for, in order. Its view is read when it is drawn.
    fn carry_out(&mut self, id: TabId, effects: Vec<Effect>) {
        for effect in effects {
            let Some(tab) = self.held.get_mut(&id) else {
                return;
            };
            match effect {
                Effect::Render(_) => {}
                Effect::BringIntoSight(request) => tab.sight = Some(request.operation),
                Effect::ReadIndex(mut request) => {
                    let effects = tab.core.resolve(&mut request, self.index.clone());
                    self.carry_out(id, effects.expect("the index is answered once"));
                }
                Effect::ReadList(request) => {
                    self.reads += 1;
                    let asked = Asked { tab: id, request };
                    self.queue.push_back((ReadId(self.reads), asked));
                }
            }
        }
    }

    /// Begins to read what waits for it, while there is room.
    fn begin_reads(&mut self) -> Vec<(ReadId, ReadList)> {
        let mut begun = Vec::new();
        while self.reading.len() < self.limits.reads
            && let Some((id, asked)) = self.queue.pop_front()
        {
            begun.push((id, asked.request.operation.clone()));
            self.reading.insert(id, asked);
        }
        begun
    }
}

impl<T> Tab<T> {
    fn has(&self, stream: StreamId) -> bool {
        self.stream.as_ref().is_some_and(|s| s.id == stream)
    }
}
