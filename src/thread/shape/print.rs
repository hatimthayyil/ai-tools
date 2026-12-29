//! A thread's shape in plain text, for a terminal.

use std::{collections::HashMap, fmt};

use ai_core::thread_v1::{
    Branch, Id, Segment, Sidethread, State, segment_number, segments_of_trunk, turn_number, view,
};

use super::{Holder, Misfit, Place, Shape, Why};
use crate::text::plural;

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let thread = &self.thread;
        let places = self.places();
        let left_out: usize = self.misfits.iter().map(|m| m.left_out.len()).sum();
        writeln!(
            f,
            "Items: {} in the store, {} in the thread, {left_out} left out\n",
            self.stored,
            places.len(),
        )?;
        writeln!(f, "Trunk: {}", count(thread.trunk.len(), "segment"))?;
        let trunk: Vec<&Segment> = segments_of_trunk(&thread.trunk).collect();
        self.segments(f, Holder::Trunk, &trunk, &trunk)?;
        writeln!(f, "\nBranches: {}", thread.branches.len())?;
        for (name, branch) in &thread.branches {
            self.branch(f, name, branch)?;
        }
        writeln!(f, "\nDeleted branches: {}", thread.deleted_branches.len())?;
        for (name, branch) in &thread.deleted_branches {
            self.branch(f, name, branch)?;
        }
        writeln!(f, "\nSidethreads: {}", thread.sidethreads.len())?;
        for sidethread in &thread.sidethreads {
            self.sidethread(f, sidethread, &places)?;
        }
        self.seen(f)?;
        self.misfits(f)
    }
}

impl Shape {
    fn branch(&self, f: &mut fmt::Formatter<'_>, name: &str, branch: &Branch) -> fmt::Result {
        let base = branch.base;
        let stack = count(branch.stack.len(), "segment");
        let holder = Holder::Branch(branch.id);
        let address = self.holder(holder);
        writeln!(f, "  {address}  {name}: base {base}, a stack of {stack}")?;
        let view: Vec<&Segment> = view(&self.thread.trunk, branch).collect();
        self.segments(f, holder, &view, &branch.stack.iter().collect::<Vec<_>>())
    }

    /// Some of the segments of a trunk or a view, by their numbers in all of it.
    fn segments(
        &self,
        f: &mut fmt::Formatter<'_>,
        holder: Holder,
        all: &[&Segment],
        some: &[&Segment],
    ) -> fmt::Result {
        for segment in some {
            let number = segment_number(all.iter().copied(), segment.id);
            let number = number.map_or("?".into(), |n| n.to_string());
            let session = self.name(segment.session_id);
            let turns = self.turns(holder, all, segment);
            writeln!(f, "    segment {number:>2}  {session}  {turns}")?;
        }
        Ok(())
    }

    fn sidethread(
        &self,
        f: &mut fmt::Formatter<'_>,
        sidethread: &Sidethread,
        places: &HashMap<Id, Place>,
    ) -> fmt::Result {
        let segment = &sidethread.segment;
        let session = segment.session_id;
        let own = self.name(session);
        let holder = Holder::Sidethread(sidethread.id);
        let address = self.holder(holder);
        let turns = self.turns(holder, &[segment], segment);
        let task = self.tasks.get(&session).map_or("", String::as_str);
        writeln!(f, "  {address}  {own}  {turns}  {task}")?;
        let place = |id| {
            let place = places.get(&id);
            place.map_or("?".into(), |place| self.address(place))
        };
        let links = sidethread.links.iter();
        let links: Vec<String> = links
            .map(|&(one, other)| format!("{} with {}", place(one), place(other)))
            .collect();
        writeln!(f, "    links: {}", links.join(", "))
    }

    /// The state of a segment, how much it holds, and its turns' addresses. `all` are the segments among which
    /// `holder` numbers them.
    fn turns(&self, holder: Holder, all: &[&Segment], segment: &Segment) -> String {
        let address = |turn: Option<&ai_core::thread_v1::Turn>| {
            let number = turn_number(all.iter().copied(), turn?.id)?;
            Some(self.turn(holder, number))
        };
        let items: usize = segment.turns.iter().map(|turn| turn.items.len()).sum();
        let state = match segment.state {
            State::Open => "open",
            State::Ended => "ended",
        };
        let ends = address(segment.turns.first()).zip(address(segment.turns.last()));
        let turns = match ends {
            Some((first, last)) if first == last => format!("turn {first}"),
            Some((first, last)) => format!("turns {first} to {last}"),
            None => "no turns".into(),
        };
        format!("{state}  {turns}, {}", count(items, "item"))
    }

    fn seen(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let seen = &self.seen;
        let links: usize = (self.thread.sidethreads.iter())
            .map(|sidethread| sidethread.links.len())
            .sum();
        writeln!(f, "\nFits, and worth knowing")?;
        for (n, what) in [
            (links, "links, the first of each sidethread included"),
            (
                seen.without_brief,
                "sidethreads without a brief: their first item is no message",
            ),
            (
                seen.without_message,
                "sessions whose first message the store does not hold: they begin with another item",
            ),
            (
                seen.apart,
                "sessions whose first item follows an earlier item than the one it is put after",
            ),
            (
                seen.silent,
                "sessions and subagents of which the store has no item, so they are not in the thread",
            ),
            (
                seen.of_several_sessions,
                "sidethreads whose items carry several session ids",
            ),
            (
                seen.unlinked,
                "later turns of sidethreads whose message has no link to its sender",
            ),
            (
                seen.from_elsewhere,
                "messages in sessions from an agent that is no subagent of this thread",
            ),
            (
                seen.compactions,
                "times the harness compacted its context inside a segment, which is not taken for a fold",
            ),
        ] {
            writeln!(f, "  {n:>5}  {what}")?;
        }
        Ok(())
    }

    fn misfits(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "\nDid not fit: {}",
            totals(&self.misfits.iter().collect::<Vec<_>>())
        )?;
        let mut kinds: Vec<Why> = self.misfits.iter().map(|misfit| misfit.why).collect();
        kinds.sort_unstable();
        kinds.dedup();
        for why in kinds {
            let of: Vec<&Misfit> = self.misfits.iter().filter(|m| m.why == why).collect();
            let (name, says, by) = why.says();
            writeln!(f, "\n  {name}: {}", totals(&of))?;
            writeln!(f, "    {says} Refused by {by}.")?;
            for misfit in of {
                let Misfit {
                    act,
                    of,
                    item,
                    entry,
                    left_out,
                    ..
                } = misfit;
                write!(f, "    {act}: {of}, item {item} ({entry})")?;
                match &left_out[..] {
                    [] => writeln!(f)?,
                    left_out => writeln!(f, "; left out: {}", ranges(left_out))?,
                }
            }
        }
        Ok(())
    }
}

impl Why {
    /// Its name, what it means, and what refuses the act.
    pub fn says(self) -> (&'static str, &'static str, &'static str) {
        const MODEL: &str = "ai-core";
        const READER: &str = "this reader: ai-core leaves the condition to its caller";
        const UNASKED: &str = "this reader: there is no item to give to ai-core";
        match self {
            Why::Rewind => (
                "rewind",
                "The session went back, and went on from an earlier item. No act takes away what it left behind, \
                 so that is left out.",
                READER,
            ),
            Why::Late => (
                "late item",
                "It follows an earlier item, and the session had gone on from that when it was said. Acts add at the \
                 end only.",
                READER,
            ),
            Why::TwoSessions => (
                "turn of two sessions",
                "A session begins with an item that is no message, and the turn of the session before it had not \
                 ended. A turn is in one session, so a new turn begins there.",
                READER,
            ),
            Why::Closed => (
                "closed session",
                "It went on after a newer session had spoken on the branch.",
                MODEL,
            ),
            Why::NoCaller => (
                "no caller",
                "No item is known that started the subagent, so there is none for its first link.",
                UNASKED,
            ),
            Why::CallerLeftOut => (
                "caller left out",
                "The item that started the subagent is not in the thread.",
                MODEL,
            ),
            Why::CallerEnded => (
                "caller ended",
                "The segment of the item that started the subagent had ended when the subagent began.",
                MODEL,
            ),
            Why::ReporterLeftOut => (
                "report of one left out",
                "The subagent that sent it is known, and is not in the thread. The report is, without a link.",
                MODEL,
            ),
            Why::NoReporter => (
                "report of no one",
                "It is from a subagent, by its description or type, and what it says does not tell which one sent it. \
                 It is in the thread, without a link.",
                UNASKED,
            ),
            Why::Copied => (
                "copy of the call",
                "Before the brief, the subagent's file holds a copy of the call that started it, and a line of the \
                 harness's own in the place of the call's output. A sidethread's session holds only its own turns, so it starts with the brief.",
                READER,
            ),
            Why::Repeated => (
                "repeated item",
                "An item with the same id is in the thread already.",
                READER,
            ),
            Why::Unforeseen => ("unforeseen", "This reader does not know why.", MODEL),
        }
    }
}

fn totals(misfits: &[&Misfit]) -> String {
    let left_out: usize = misfits.iter().map(|misfit| misfit.left_out.len()).sum();
    let times = count(misfits.len(), "time");
    format!("{times}, {} left out", count(left_out, "item"))
}

fn count(n: usize, what: &str) -> String {
    plural(n as u64, what)
}

/// Numbers in order, each run of them as its two ends.
pub fn ranges(numbers: &[u64]) -> String {
    let runs = numbers.chunk_by(|one, next| *next == one + 1);
    let runs: Vec<String> = runs
        .map(|run| match run {
            [first, .., last] => format!("{first} to {last}"),
            one => one.iter().map(u64::to_string).collect(),
        })
        .collect();
    runs.join(", ")
}
