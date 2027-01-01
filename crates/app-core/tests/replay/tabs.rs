//! Repeats the sequences of `spec/app_tab_replay.qnt` on [`Tabs`], and compares what every input
//! gives with what the specification says.
//!
//! The specification says which view a drawing has by what the tab's core was given. The test gives
//! the same to a core of its own, as [`Replay`] does, and compares the two views.

use std::{collections::BTreeMap, time::Duration};

use anyhow::ensure;
use app_core::{
    Limits, Load, Part, ReadList, ThreadKey,
    tabs::{self, ReadId, StreamId, TabId, TabLimits, Tabs},
};
use quint_connect::{Config, Driver, Result, Step, quint_test, switch};
use serde::Deserialize;

use super::{Address, Event, Replay, Request, Said, id_of, named, project, reading, thread_key};

// The specification's types, as it writes them.

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum SomeTab {
    NotSaid,
    IsTab(u64),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
struct Read {
    number: u64,
    tab: u64,
    request: Request,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Input {
    Attach {
        tab: SomeTab,
        address: Address,
        shown: u64,
    },
    StreamEnded(u64),
    Post {
        tab: u64,
        number: u64,
        event: Event,
    },
    ReadDone {
        read: Read,
        said: Said,
    },
    Leave(u64),
    Clock(u64),
    Draw(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(tag = "tag", content = "value")]
#[expect(clippy::enum_variant_names)] // This is the specification's name.
enum Answer {
    NoAnswer,
    Attached(u64),
    Taken,
    TooEarly,
    NoTab,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Sight {
    NoBlock,
    Block { number: u64, block: u64 },
}

#[derive(Debug, Deserialize)]
#[serde(tag = "tag", content = "value")]
enum Sent {
    Nothing,
    Drew {
        tab: SomeTab,
        took: Vec<Event>,
        show: Sight,
    },
}

#[derive(Debug, Deserialize)]
struct Told {
    answer: Answer,
    ends: Vec<u64>,
    reads: Vec<Read>,
    drawing: Sent,
}

/// How a sequence begins.
#[derive(Clone, Debug)]
struct Begun {
    name: String,
    limits: TabLimits,
    index: Vec<app_core::Project>,
}

/// The tabs, and what a sequence has done to them. What is read of a thread beside its blocks is the
/// thread's id here.
struct TabsReplay {
    begun: Begun,
    tabs: Tabs<ThreadKey>,
    inputs: Vec<Input>,
}

impl TabsReplay {
    fn new(begun: Begun) -> TabsReplay {
        TabsReplay {
            tabs: Tabs::new(Ok(begun.index.clone()), begun.limits),
            begun,
            inputs: Vec::new(),
        }
    }

    /// New tabs to which the same has happened.
    fn again(&self) -> TabsReplay {
        let mut replay = TabsReplay::new(self.begun.clone());
        for input in &self.inputs {
            replay.take(input);
        }
        replay
    }

    /// What the tabs do with `input`.
    fn take(&mut self, input: &Input) -> (tabs::Output, Option<tabs::Drawing<ThreadKey>>) {
        self.inputs.push(input.clone());
        let input = match input {
            Input::Draw(stream) => {
                return (tabs::Output::default(), self.tabs.draw(StreamId(*stream)));
            }
            Input::Attach {
                tab,
                address,
                shown,
            } => tabs::Input::Attach {
                tab: tab_id(*tab),
                address: named(address),
                branch: None,
                shown: *shown,
            },
            Input::StreamEnded(stream) => tabs::Input::StreamEnded(StreamId(*stream)),
            Input::Post { tab, number, event } => tabs::Input::Post {
                tab: TabId(*tab),
                number: *number,
                event: match event {
                    Event::Open(a) => app_core::Event::Open(named(a)),
                    other => unreachable!("{other:?} is no event of a page"),
                },
            },
            Input::ReadDone { read, said } => tabs::Input::ReadDone {
                read: ReadId(read.number),
                result: match said {
                    Said::Blocks(blocks) => Ok((reading(blocks), thread_read(read))),
                    Said::Failure(e) => Err(e.clone()),
                    Said::Projects(_) => unreachable!("the index is not read"),
                },
            },
            Input::Leave(tab) => tabs::Input::Leave(TabId(*tab)),
            Input::Clock(now) => tabs::Input::Clock(hours(*now)),
        };
        (self.tabs.take(input), None)
    }

    /// Gives `input` to the tabs. An error unless they do as `spec` says.
    fn compare(&mut self, input: &Input, spec: &Told) -> Result<()> {
        let (out, drawing) = self.take(input);
        let about = format!(
            "In the sequence '{}', after {:#?}\ncomes: {input:#?}\nThe specification has: {spec:#?}",
            self.begun.name,
            &self.inputs[..self.inputs.len() - 1],
        );
        let expected = tabs::Output {
            answer: match spec.answer {
                Answer::NoAnswer => None,
                Answer::Attached(stream) => Some(tabs::Answer::Attached(StreamId(stream))),
                Answer::Taken => Some(tabs::Answer::Taken),
                Answer::TooEarly => Some(tabs::Answer::TooEarly),
                Answer::NoTab => Some(tabs::Answer::NoTab),
            },
            ends: spec.ends.iter().map(|s| StreamId(*s)).collect(),
            reads: spec
                .reads
                .iter()
                .map(|r| (ReadId(r.number), list_read(r)))
                .collect(),
        };
        ensure!(out == expected, "{about}\nThe tabs give: {out:#?}");
        match (&spec.drawing, drawing) {
            (Sent::Nothing, None) => Ok(()),
            (Sent::Drew { tab, took, show }, Some(drawing)) => {
                let mut core = Replay::new(self.begun.name.clone());
                for event in took {
                    core.take(event)?;
                }
                let sight = match &drawing.show {
                    None => Sight::NoBlock,
                    Some(s) => Sight::Block {
                        number: s.number,
                        block: id_of(&s.block)?,
                    },
                };
                ensure!(
                    drawing.tab == tab_id(*tab)
                        && drawing.view == core.core.view()
                        && sight == *show,
                    "{about}\nThe tabs draw: {drawing:#?}\nA core that was given that has: {:#?}",
                    core.core.view()
                );
                // What was read beside the blocks comes with the thread that it is of.
                let loaded = drawing.view.list.as_ref().and_then(|l| match l.window {
                    Load::Loaded(_) => Some(&l.thread),
                    _ => None,
                });
                ensure!(
                    loaded.is_none() || loaded == drawing.text.as_ref(),
                    "{about}\nThe text is of {:?}, the thread is {loaded:?}.",
                    drawing.text
                );
                Ok(())
            }
            (_, drawing) => anyhow::bail!("{about}\nThe tabs draw: {drawing:#?}"),
        }
    }
}

fn tab_id(tab: SomeTab) -> Option<TabId> {
    match tab {
        SomeTab::NotSaid => None,
        SomeTab::IsTab(n) => Some(TabId(n)),
    }
}

/// The thread that `read` is of.
fn thread_read(read: &Read) -> ThreadKey {
    match &read.request {
        Request::ForList { thread, .. } => thread_key(thread),
        other => unreachable!("{other:?} asks for no thread"),
    }
}

/// What `read` asks for.
fn list_read(read: &Read) -> ReadList {
    let Request::ForList { number, .. } = &read.request else {
        unreachable!("{:?} asks for no thread", read.request);
    };
    ReadList {
        number: *number,
        thread: thread_read(read),
        part: Part::End,
        branch: None,
    }
}

/// A time of the specification, which counts in hours.
fn hours(n: u64) -> Duration {
    Duration::from_secs(n * 3600)
}

impl Driver for TabsReplay {
    /// What an input gives is compared in its step, so that the error can say what came before.
    type State = ();

    fn config() -> Config {
        Config {
            state: &[],
            nondet: &["lastAction"],
        }
    }

    fn step(&mut self, step: &Step) -> Result {
        switch!(step {
            Begun(name: String, reads: usize, idle: usize, hours: u64, bound: usize, index: Event) => {
                let Event::Answer { said: Said::Projects(index), .. } = index else {
                    anyhow::bail!("{index:?} is no index.");
                };
                *self = TabsReplay::new(Begun {
                    name,
                    limits: TabLimits {
                        window: Limits::new(bound, (bound - 1) / 2).expect("the limits fit"),
                        reads,
                        idle,
                        keep: self::hours(hours),
                    },
                    index: index.iter().map(project).collect(),
                });
            },
            Happened(input: Input, told: Told) => self.compare(&input, &told)?,
            Tried(told: BTreeMap<Input, Told>) => {
                for (input, spec) in &told {
                    self.again().compare(input, spec)?;
                }
            },
        })
    }
}

#[quint_test(
    spec = "../../spec/app_tab_replay.qnt",
    test = ".*Test",
    max_samples = 1
)]
fn the_tabs_do_as_specified() -> impl Driver {
    TabsReplay::new(Begun {
        name: String::new(),
        limits: TabLimits {
            window: Limits::new(3, 1).unwrap(),
            reads: 0,
            idle: 0,
            keep: Duration::ZERO,
        },
        index: Vec::new(),
    })
}
