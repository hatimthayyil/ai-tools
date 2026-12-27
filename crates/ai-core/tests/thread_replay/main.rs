//! Repeats runs of `spec/thread/machine_replay.qnt` on the Rust thread. At each look, which is
//! after every act, it compares:
//!
//! - the whole thread;
//! - the view of each branch, and the number in it of each segment, turn and item;
//! - the number of each turn in a sidethread;
//! - each act's condition, on the names and ids that the look asks about. It also tries the act, on
//!   a copy. An act whose condition does not hold must be refused and change nothing.
//!
//! A run that fails prints a seed. `QUINT_SEED=<seed>` in the environment has it again, and
//! `QUINT_VERBOSE=1` prints each step.
//!
//! Needs `quint` on the PATH.

mod conditions;
mod spec;

use std::collections::BTreeMap;

use ai_core::thread::{Id, Segment, Thread, item_number, segment_number, turn_number, view};
use anyhow::{Context, anyhow, ensure};
use quint_connect::{Config, Driver, Result, Step, quint_run, quint_test, switch};

struct Replay {
    /// The name of the sequence that is repeated.
    sequence: String,
    thread: Thread,
}

impl Replay {
    fn new(sequence: String, id: u64) -> Self {
        Self {
            sequence,
            thread: Thread::new(Id(id)),
        }
    }

    fn compare_thread(&self, spec: spec::Thread) -> Result {
        let spec = Thread::from(spec);
        ensure!(
            self.thread == spec,
            "the thread is {:#?}\nin Rust, and in the specification {spec:#?}",
            self.thread
        );
        Ok(())
    }

    fn compare_seen(&self, name: &str, spec: spec::Seen) -> Result {
        let branch = self.thread.branches.get(name).context("no such branch")?;
        let seen = || view(&self.thread.trunk, branch);

        let spec_view: Vec<Segment> = spec.view.into_iter().map(Segment::from).collect();
        ensure!(
            seen().eq(&spec_view),
            "the view is {:#?}\nin Rust, and in the specification {spec_view:#?}",
            seen().collect::<Vec<_>>()
        );
        for (id, number) in spec.segment_numbers {
            compare_number("segment", id, segment_number(seen(), Id(id)), number)?;
        }
        for (id, number) in spec.turn_numbers {
            compare_number("turn", id, turn_number(seen(), Id(id)), number)?;
        }
        for turn in seen().flat_map(|segment| &segment.turns) {
            for item in &turn.items {
                let number = spec.item_numbers[&item.id.0];
                compare_number("item", item.id.0, item_number(turn, item.id), number)?;
            }
        }
        Ok(())
    }

    fn compare_sidethread_turn_numbers(&self, id: u64, spec: spec::TurnNumbers) -> Result {
        let sidethread = self
            .thread
            .sidethreads
            .iter()
            .find(|sidethread| sidethread.id == Id(id))
            .context("no such sidethread")?;
        for (id, number) in spec {
            let rust = turn_number([&sidethread.segment], Id(id));
            compare_number("turn", id, rust, number)?;
        }
        Ok(())
    }
}

fn compare_number(what: &str, id: u64, rust: Option<usize>, spec: usize) -> Result {
    ensure!(
        rust == Some(spec),
        "the number of {what} {id} is {rust:?} in Rust, and {spec} in the specification"
    );
    Ok(())
}

impl Driver for Replay {
    /// The thread is compared in the step that looks, with what else is seen there.
    type State = ();

    fn config() -> Config {
        Config {
            state: &[],
            nondet: &["lastAction"],
        }
    }

    /// The test prints only the first message of an error, so all of them go into one.
    fn step(&mut self, step: &Step) -> Result {
        self.repeat(step)
            .map_err(|error| anyhow!("{}: {error:#}", self.sequence))
    }
}

impl Replay {
    fn repeat(&mut self, step: &Step) -> Result {
        switch!(step {
            NewThread(id: u64, sequence: String) => *self = Replay::new(sequence, id),
            StartBranch(name: String, id: u64) => self.thread.start_branch(&name, Id(id))?,
            OpenSegment(
                name: String,
                session: u64,
                turns: Vec<spec::Turn>,
                segment: u64,
                turn: u64,
                first: spec::Item
            ) => {
                self.thread.open_segment(
                    &name,
                    Id(session),
                    spec::all(turns),
                    Id(segment),
                    Id(turn),
                    first.into(),
                )?;
            },
            AddTurn(segment: u64, turn: u64, first: spec::Item) => {
                self.thread.add_turn(Id(segment), Id(turn), first.into())?;
            },
            AddItem(segment: u64, added: spec::Item) => {
                self.thread.add_item(Id(segment), added.into())?;
            },
            FoldBranch(name: String) => self.thread.fold_branch(&name)?,
            LandBranch(name: String) => self.thread.land_branch(&name)?,
            DeleteBranch(name: String) => self.thread.delete_branch(&name)?,
            RestoreBranch(had: String, name: String) => self.thread.restore_branch(&had, &name)?,
            StartSidethread(
                sender: u64,
                session: u64,
                sidethread: u64,
                segment: u64,
                turn: u64,
                first: spec::Item
            ) => {
                self.thread.start_sidethread(
                    Id(sender),
                    Id(session),
                    Id(sidethread),
                    Id(segment),
                    Id(turn),
                    first.into(),
                )?;
            },
            AddLink(sidethread: u64, inside: u64, outside: u64) => {
                self.thread.add_link(Id(sidethread), Id(inside), Id(outside))?;
            },
            Look(
                thread: spec::Thread,
                seen: BTreeMap<String, spec::Seen>,
                sidethreads: BTreeMap<u64, spec::TurnNumbers>,
                conditions: spec::Conditions
            ) => {
                self.compare_thread(thread)?;
                for (name, seen) in seen {
                    self.compare_seen(&name, seen)
                        .with_context(|| format!("what branch {name} sees"))?;
                }
                for (id, numbers) in sidethreads {
                    self.compare_sidethread_turn_numbers(id, numbers)
                        .with_context(|| format!("sidethread {id}"))?;
                }
                self.compare_conditions(conditions)?;
            },
        })
    }
}

/// Every known sequence of the specification: each run whose name ends in `Test`.
#[quint_test(
    spec = "../../spec/thread/machine_replay.qnt",
    test = ".*Test",
    max_samples = 1
)]
fn known_sequences() -> impl Driver {
    Replay::new(String::new(), 0)
}

/// Other runs each time, of 20 acts. A look is a step too, and the first is at the new thread.
#[quint_run(
    spec = "../../spec/thread/machine_replay.qnt",
    init = "anyRun",
    step = "anyStep",
    max_samples = 24,
    max_steps = 41
)]
fn any_sequence_of_acts() -> impl Driver {
    Replay::new(String::new(), 0)
}
