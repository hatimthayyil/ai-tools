//! Repeats runs of `spec/thread/machine_replay.qnt` in Rust: the harness's operations on the
//! sessions, and the thread's operations on the thread. At each look, which is after every
//! operation, it compares:
//!
//! - all the sessions and the whole thread;
//! - the view of each branch;
//! - the addresses of all branches, sidethreads, turns and items, which are made of their numbers;
//! - which operations are possible, of every operation with every id. It also tries each, on a
//!   copy. An operation that is not possible must be refused and change nothing.
//!
//! A run that fails prints a seed. `QUINT_SEED=<seed>` in the environment has it again, and
//! `QUINT_VERBOSE=1` prints each step.
//!
//! Needs `quint` on the PATH.

mod possible;
mod spec;

use std::collections::{BTreeMap, BTreeSet};

use ai_core::thread::{
    Address, Branch, Id, Item, Session, Sessions, Thread, Turn, TurnAddress, address_in_sidethread,
    address_of_branch, address_of_item, address_of_sidethread, address_on_branch, address_on_trunk,
    own_turns_of, turns_on_trunk, view,
};
use anyhow::{Context, anyhow, ensure};
use quint_connect::{Config, Driver, Result, Step, quint_run, quint_test, switch};

struct Replay {
    /// The name of the sequence that is repeated.
    sequence: String,
    /// The id for the next thing that is made, as the last look told it.
    next_id: u64,
    both: SessionsAndThread,
}

#[derive(Clone, Debug, PartialEq)]
struct SessionsAndThread {
    sessions: Sessions,
    thread: Thread,
}

impl Replay {
    fn new(sequence: String) -> Self {
        Self {
            sequence,
            next_id: 1,
            both: SessionsAndThread {
                sessions: Sessions::new(),
                thread: Thread::new(Id(0)),
            },
        }
    }

    fn compare_all(&self, sessions: Vec<spec::Session>, thread: spec::Thread) -> Result {
        let mut spec_sessions: Vec<Session> = spec::all(sessions);
        spec_sessions.sort_by_key(|session| session.id);
        ensure!(
            self.both.sessions.iter().eq(&spec_sessions),
            "the sessions are {:#?}\nin Rust, and in the specification {spec_sessions:#?}",
            self.both.sessions
        );
        let spec_thread = Thread::from(thread);
        ensure!(
            self.both.thread == spec_thread,
            "the thread is {:#?}\nin Rust, and in the specification {spec_thread:#?}",
            self.both.thread
        );
        Ok(())
    }

    fn branches(&self) -> impl Iterator<Item = &Branch> {
        let thread = &self.both.thread;
        thread.branches.values().chain(&thread.deleted_branches)
    }

    fn compare_views(&self, spec: &BTreeMap<u64, Vec<u64>>) -> Result {
        let seen = |branch| view(&self.both.thread.trunk, branch).map(|segment| segment.id.0);
        let rust: BTreeMap<u64, Vec<u64>> = self
            .branches()
            .map(|branch| (branch.id.0, seen(branch).collect()))
            .collect();
        ensure!(
            rust == *spec,
            "the views are {rust:?} in Rust, and {spec:?} in the specification"
        );
        Ok(())
    }

    /// Each address is compared as text, and must give itself back from it.
    fn compare_addresses(&self, spec: &[(u64, spec::Address)]) -> Result {
        let spec: BTreeSet<(u64, String)> =
            spec.iter().map(|(id, its)| (*id, its.text())).collect();
        let mut rust = BTreeSet::new();
        for (id, address) in self.addresses()? {
            let text = address.to_string();
            ensure!(
                text.parse() == Ok(address),
                "{text} is the address {address:?}, and is read as {:?}",
                text.parse::<Address>()
            );
            rust.insert((id.0, text));
        }
        ensure!(
            rust == spec,
            "only in Rust are the addresses {:?}, and only in the specification {:?}",
            rust.difference(&spec),
            spec.difference(&rust)
        );
        Ok(())
    }

    fn addresses(&self) -> Result<Vec<(Id, Address)>> {
        let thread = &self.both.thread;
        let mut addresses = Vec::new();
        for turn in turns_on_trunk(&thread.trunk) {
            add_turn(
                &mut addresses,
                turn,
                address_on_trunk(&thread.trunk, turn.id),
            )?;
        }
        for branch in self.branches() {
            addresses.push((branch.id, address_of_branch(branch)));
            for turn in own_turns_of(&thread.trunk, branch) {
                let address = address_on_branch(&thread.trunk, branch, turn.id);
                add_turn(&mut addresses, turn, address)?;
            }
        }
        for sidethread in thread.sidethreads.values() {
            addresses.push((sidethread.id, address_of_sidethread(sidethread)));
            for turn in &sidethread.segment.turns {
                add_turn(
                    &mut addresses,
                    turn,
                    address_in_sidethread(sidethread, turn.id),
                )?;
            }
        }
        Ok(addresses)
    }
}

/// Adds the address of a turn, and those of its items.
fn add_turn(
    addresses: &mut Vec<(Id, Address)>,
    turn: &Turn,
    address: Option<TurnAddress>,
) -> Result {
    let address = address.with_context(|| format!("turn {:?} has no address", turn.id))?;
    addresses.push((turn.id, Address::Turn(address)));
    for item in &turn.items {
        let address = address_of_item(address, turn, item.id)
            .with_context(|| format!("item {:?} has no address", item.id))?;
        addresses.push((item.id, Address::Item(address)));
    }
    Ok(())
}

/// An item as the specification's machine makes it.
fn said(id: Id) -> Item {
    Item {
        id,
        content: "said".to_owned(),
    }
}

impl Driver for Replay {
    /// All is compared in the step that looks.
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
        // The ids that an operation gives, in the order that the specification's machine gives
        // them.
        let [new, new2] = [0, 1].map(|n| Id(self.next_id + n));
        let SessionsAndThread { sessions, thread } = &mut self.both;

        switch!(step {
            NewThread(sequence: String) => *self = Replay::new(sequence),
            BeginSession(harness: String, key: String) => {
                sessions.begin_session(new, &harness, &key)?;
            },
            BeginTurn(session: u64) => sessions.begin_turn(Id(session), new, said(new2))?,
            AddItem(session: u64) => sessions.add_item(Id(session), said(new))?,
            EndTurn(session: u64) => sessions.end_turn(Id(session))?,
            StartBranch(name: String) => thread.start_branch(new, name)?,
            RenameBranch(branch: u64, name: String) => thread.rename_branch(Id(branch), name)?,
            OpenSegment(branch: u64, session: u64) => {
                thread.open_segment(sessions, Id(branch), Id(session), new)?;
            },
            Sync(segment: u64) => thread.sync(sessions, Id(segment))?,
            FoldBranch(branch: u64) => thread.fold_branch(sessions, Id(branch))?,
            LandBranch(branch: u64) => thread.land_branch(sessions, Id(branch))?,
            DeleteBranch(branch: u64) => thread.delete_branch(sessions, Id(branch))?,
            RestoreBranch(branch: u64) => thread.restore_branch(Id(branch))?,
            StartSidethread(session: u64, sender: u64) => {
                thread.start_sidethread(sessions, Id(session), Id(sender), new, new2)?;
            },
            AddLink(sidethread: u64, inside: u64, outside: u64) => {
                thread.add_link(Id(sidethread), Id(inside), Id(outside))?;
            },
            Look(
                sessions: Vec<spec::Session>,
                thread: spec::Thread,
                free: u64,
                views: BTreeMap<u64, Vec<u64>>,
                addresses: Vec<(u64, spec::Address)>,
                possible: spec::Possible
            ) => {
                self.next_id = free;
                self.compare_all(sessions, thread)?;
                self.compare_views(&views)?;
                self.compare_addresses(&addresses)?;
                self.compare_possible(&possible)?;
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
    Replay::new(String::new())
}

/// Other runs each time, of 50 operations. A look is a step too, and the first is at the new
/// thread.
#[quint_run(
    spec = "../../spec/thread/machine_replay.qnt",
    init = "anyRun",
    step = "anyStep",
    max_samples = 24,
    max_steps = 101
)]
fn any_sequence_of_operations() -> impl Driver {
    Replay::new(String::new())
}
