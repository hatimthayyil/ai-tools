//! Repeats the sequences of `spec/app_core_replay.qnt` on the core, and compares the view and the
//! effects of every step with those that the specification gives.
//!
//! The specification's answer to a request is [`Core::resolve`] on the request that the core made
//! with that number. Crux refuses to resolve one a second time. There the specification must have a
//! step that changes nothing and asks for nothing.
//!
//! The specification names a thread by its project and its name, and the core by an id, which holds both
//! here. What the specification has in a row and `ai`'s server does not tell, its turns and its error, the
//! core does not hold, so both sides have none of it.
//!
//! [`tabs`] does the same for the machine that holds the tabs.
//!
//! Needs `quint` on the PATH.

mod tabs;

use std::collections::BTreeMap;

use anyhow::{Context, bail, ensure};
use app_core::{
    BlockId, Core, Effect, Limits, Load, Part, ReadIndex, ReadList, Reading, ThreadKey,
};
use crux_core::ResolveError;
use jiff::Timestamp;
use quint_connect::{Config, Driver, Result, Step, quint_test, switch};
use serde::Deserialize;

// The specification's types, as it writes them.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Number {
    None,
    Some(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    name: String,
    turns: Number,
    last_active: Number,
    has_error: bool,
}

/// It has an id too, which the core is not given.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    folder: String,
    has_error: bool,
    threads: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
struct Thread {
    project: String,
    name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Kind {
    User,
    Agent,
    Assistant,
    Tools,
    Marker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
struct Turn {
    number: u64,
    time: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
struct Block {
    id: u64,
    revision: u64,
    kind: Kind,
    turn: Turn,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum SomeTurn {
    NoTurn,
    TurnOf(Turn),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Shown {
    id: u64,
    revision: u64,
    kind: Kind,
    is_selected: bool,
    starts: SomeTurn,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct Feed {
    above: usize,
    window: Vec<Shown>,
    below: usize,
    turn: SomeTurn,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Loading<T> {
    Waiting,
    Failed(String),
    Loaded(T),
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Screen {
    NoThread,
    NotFound(Thread),
    Showing { thread: Thread, list: Loading<Feed> },
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct View {
    index: Loading<Vec<Project>>,
    screen: Screen,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Request {
    ForIndex { number: u64 },
    ForList { number: u64, thread: Thread },
    IntoSight { number: u64, block: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Said {
    Projects(Vec<Project>),
    Blocks(Vec<Block>),
    Failure(String),
}

/// What the address of a page names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Address {
    Nowhere,
    At(Thread),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Event {
    Start(usize),
    Open(Address),
    Answer { to: Request, said: Said },
}

#[derive(Debug, Deserialize)]
struct Outcome {
    view: View,
    asks: Vec<Request>,
}

/// A request to the server, kept to be answered.
enum Asked {
    Index(crux_core::Request<ReadIndex>),
    List(crux_core::Request<ReadList>),
}

/// A core, and what a sequence has done to it.
struct Replay {
    /// The name of the sequence.
    name: String,
    core: Core,
    /// By its number, each request to the server with whether it was answered.
    asked: BTreeMap<u64, (Asked, bool)>,
    /// What came to the core so far, to make another one like it.
    events: Vec<Event>,
}

impl Replay {
    fn new(name: String) -> Replay {
        Replay {
            name,
            core: Core::new(),
            asked: BTreeMap::new(),
            events: Vec::new(),
        }
    }

    /// A new core to which the same has come.
    fn again(&self) -> Result<Replay> {
        let mut replay = Replay::new(self.name.clone());
        for event in &self.events {
            replay.take(event)?;
        }
        Ok(replay)
    }

    /// Gives `event` to the core. An error unless it leads to `spec`.
    fn compare(&mut self, event: &Event, spec: &Outcome) -> Result<()> {
        let before = self.core.view();
        let (renders, asks) = self.take(event)?;
        let after = self.core.view();
        let view = told(&after)?;
        ensure!(
            view == without_what_the_core_lacks(&spec.view) && asks == spec.asks,
            "In the sequence '{}', after {:#?}\ncomes: {event:#?}\nThe specification has: {spec:#?}\n\
             The core has: {view:#?}\nand asks: {asks:#?}",
            self.name,
            &self.events[..self.events.len() - 1],
        );
        ensure!(
            renders == (before != after),
            "In the sequence '{}', {event:?} comes. Render: {renders}. The view before: {before:#?}\n\
             The view after: {after:#?}",
            self.name
        );
        Ok(())
    }

    /// Gives `event` to the core. What comes out: whether the view is said to have changed, and the
    /// requests.
    fn take(&mut self, event: &Event) -> Result<(bool, Vec<Request>)> {
        self.events.push(event.clone());
        let effects = match event {
            Event::Start(bound) => {
                // The greatest margin that fits.
                let limits = Limits::new(*bound, (bound - 1) / 2).context("no such limits")?;
                self.core.process_event(app_core::Event::Start(limits))
            }
            Event::Open(a) => self.core.process_event(app_core::Event::Open(named(a))),
            Event::Answer { to, said } => self.answer(to, said)?,
        };
        let mut renders = false;
        let mut asks = Vec::new();
        for effect in effects {
            match effect {
                Effect::Render(_) => {
                    ensure!(!renders, "It says twice that the view changed.");
                    ensure!(
                        asks.is_empty(),
                        "It asks before it says that the view changed."
                    );
                    renders = true;
                }
                Effect::ReadIndex(request) => {
                    let number = request.operation.number;
                    asks.push(Request::ForIndex { number });
                    self.asked.insert(number, (Asked::Index(request), false));
                }
                Effect::ReadList(request) => {
                    let ReadList {
                        number,
                        thread,
                        part,
                        branch: _,
                    } = request.operation.clone();
                    ensure!(part == Part::End, "It asks for {part:?}.");
                    let thread = thread_of(&thread);
                    asks.push(Request::ForList { number, thread });
                    self.asked.insert(number, (Asked::List(request), false));
                }
                Effect::BringIntoSight(request) => asks.push(Request::IntoSight {
                    number: request.operation.number,
                    block: id_of(&request.operation.block)?,
                }),
            }
        }
        Ok((renders, asks))
    }

    /// Answers the request `to`. What Crux refuses has no effects, and must be a second answer.
    fn answer(&mut self, to: &Request, said: &Said) -> Result<Vec<Effect>> {
        let (Request::ForIndex { number } | Request::ForList { number, .. }) = to else {
            bail!("{to:?} has no answer.");
        };
        let (asked, was_answered) = self.asked.get_mut(number).context("not asked")?;
        let resolved = match (asked, said) {
            (Asked::Index(r), Said::Projects(ps)) => {
                self.core.resolve(r, Ok(ps.iter().map(project).collect()))
            }
            (Asked::Index(r), Said::Failure(e)) => self.core.resolve(r, Err(e.clone())),
            (Asked::List(r), Said::Blocks(blocks)) => self.core.resolve(r, Ok(reading(blocks))),
            (Asked::List(r), Said::Failure(e)) => self.core.resolve(r, Err(e.clone())),
            _ => bail!("{said:?} is no answer to {to:?}."),
        };
        match (resolved, std::mem::replace(was_answered, true)) {
            (Ok(effects), false) => Ok(effects.into_iter().collect()),
            (Err(ResolveError::Never), true) => Ok(Vec::new()),
            (Ok(_), true) => bail!("Crux took a second answer to {to:?}."),
            (Err(e), _) => bail!("Crux refused an answer to {to:?}: {e}"),
        }
    }
}

// From the specification to the core.

fn project(p: &Project) -> app_core::Project {
    let thread = |t: &Row| app_core::Thread {
        key: thread_key(&Thread {
            project: p.folder.clone(),
            name: t.name.clone(),
        }),
        name: t.name.clone(),
        last_active: match t.last_active {
            Number::None => None,
            Number::Some(n) => Some(time(n)),
        },
    };
    app_core::Project {
        id: p.folder.clone(),
        name: Some(p.folder.clone()),
        folder: None,
        threads: p.threads.iter().map(thread).collect(),
    }
}

fn named(address: &Address) -> Option<ThreadKey> {
    match address {
        Address::Nowhere => None,
        Address::At(t) => Some(thread_key(t)),
    }
}

fn thread_key(t: &Thread) -> ThreadKey {
    ThreadKey(format!("{}\n{}", t.project, t.name))
}

fn reading(blocks: &[Block]) -> Reading {
    Reading {
        blocks: blocks.iter().map(block).collect(),
        ..Reading::default()
    }
}

fn block(b: &Block) -> app_core::Block {
    app_core::Block {
        id: BlockId(format!("b{}", b.id)),
        revision: b.revision,
        kind: match b.kind {
            Kind::User => app_core::Kind::User,
            Kind::Agent => app_core::Kind::Agent,
            Kind::Assistant => app_core::Kind::Assistant,
            Kind::Tools => app_core::Kind::Tools,
            Kind::Marker => app_core::Kind::Marker,
        },
        turn: app_core::Turn {
            number: b.turn.number,
            time: Some(time(b.turn.time)),
        },
    }
}

/// The time that the specification writes `n`: `n` seconds after the epoch.
fn time(n: usize) -> Timestamp {
    Timestamp::from_second(i64::try_from(n).unwrap()).unwrap()
}

// From the core to the specification.

fn without_what_the_core_lacks(view: &View) -> View {
    let mut view = view.clone();
    if let Loading::Loaded(projects) = &mut view.index {
        for p in projects {
            p.has_error = false;
            for t in &mut p.threads {
                (t.turns, t.has_error) = (Number::None, false);
            }
        }
    }
    view
}

fn told(view: &app_core::View) -> Result<View> {
    let screen = match (&view.open, &view.missing, &view.list) {
        (None, None, None) => Screen::NoThread,
        (None, Some(missing), None) => Screen::NotFound(thread_of(missing)),
        (Some(open), None, Some(list)) if *open == list.thread => Screen::Showing {
            thread: thread_of(open),
            list: loading(&list.window, feed)?,
        },
        (open, missing, list) => {
            bail!("{open:?} is open, {missing:?} is missing, and the list shown is {list:?}.")
        }
    };
    let index = loading(&view.index, |ps| Ok(ps.iter().map(sidebar).collect()))?;
    Ok(View { index, screen })
}

fn loading<T, U>(load: &Load<T>, f: impl Fn(&T) -> Result<U>) -> Result<Loading<U>> {
    Ok(match load {
        Load::Waiting => Loading::Waiting,
        Load::Failed(e) => Loading::Failed(e.clone()),
        Load::Loaded(t) => Loading::Loaded(f(t)?),
    })
}

fn sidebar(p: &app_core::Project) -> Project {
    let row = |t: &app_core::Thread| Row {
        name: t.name.clone(),
        turns: Number::None,
        last_active: t
            .last_active
            .map_or(Number::None, |at| Number::Some(seconds(at))),
        has_error: false,
    };
    Project {
        folder: p.name().to_owned(),
        has_error: false,
        threads: p.threads.iter().map(row).collect(),
    }
}

fn feed(window: &app_core::WindowView) -> Result<Feed> {
    let turn = |t: Option<app_core::Turn>| {
        t.map_or(SomeTurn::NoTurn, |t| {
            SomeTurn::TurnOf(Turn {
                number: t.number,
                time: t.time.map(seconds).expect("each turn has a time"),
            })
        })
    };
    let shown = |b: &app_core::BlockView| {
        Ok(Shown {
            id: id_of(&b.id)?,
            revision: b.revision,
            kind: match b.kind {
                app_core::Kind::User => Kind::User,
                app_core::Kind::Agent => Kind::Agent,
                app_core::Kind::Assistant => Kind::Assistant,
                app_core::Kind::Tools => Kind::Tools,
                app_core::Kind::Marker => Kind::Marker,
            },
            is_selected: b.selected,
            starts: turn(b.starts),
        })
    };
    Ok(Feed {
        above: window.above,
        window: window.blocks.iter().map(shown).collect::<Result<_>>()?,
        below: window.below,
        turn: turn(window.turn),
    })
}

fn thread_of(ThreadKey(key): &ThreadKey) -> Thread {
    let (project, name) = key.split_once('\n').expect("a key of the test");
    Thread {
        project: project.to_owned(),
        name: name.to_owned(),
    }
}

fn id_of(id: &BlockId) -> Result<u64> {
    let n = id.0.strip_prefix('b').context("not an id of the test")?;
    Ok(n.parse()?)
}

fn seconds(at: Timestamp) -> usize {
    usize::try_from(at.as_second()).unwrap()
}

impl Driver for Replay {
    /// A view is compared in the step that gives it, so that the error can say what came.
    type State = ();

    fn config() -> Config {
        Config {
            state: &[],
            nondet: &["lastAction"],
        }
    }

    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            Begun(name: String) => *self = Replay::new(name),
            Happened(event: Event, view: View, asks: Vec<Request>) => {
                self.compare(&event, &Outcome { view, asks })?;
            },
            Tried(outcomes: BTreeMap<Event, Outcome>) => {
                for (event, spec) in &outcomes {
                    self.again()?.compare(event, spec)?;
                }
            },
        })
    }
}

#[quint_test(
    spec = "../../spec/app_core_replay.qnt",
    test = ".*Test",
    max_samples = 1
)]
fn the_core_does_as_specified() -> impl Driver {
    Replay::new(String::new())
}
