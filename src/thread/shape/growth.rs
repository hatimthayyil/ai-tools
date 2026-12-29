//! A thread that was read and then grows: what is new at the end of its files comes into its shape, and the
//! rest is not read again.
//!
//! This is for what a session does while it is at work: it adds items, each after its last one, and so do its
//! subagents. Whatever else has changed, [`Growth::take_in`] says that the thread is to be read anew, and so it
//! does where an item can change what was made of those before it. What it makes is what a new reading makes.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use ai_core::thread_v1::{Id, Refused};
use anyhow::Result;
use jiff::Timestamp;

use super::{
    Report, Shape, StoredItem, calls,
    calls::Reports,
    core, item_id, link_report,
    stream::{At, Moment, Of, Stream, moment},
    turn_of,
};
use crate::thread::{
    model::{Kind, Marker},
    store::{Later, Rows, Snapshot},
};

/// What a reading keeps so that a shape can grow.
pub struct Growth {
    /// The end of each stream.
    ends: Vec<End>,
    /// The sessions among them, by harness and id.
    sessions: HashMap<(String, String), usize>,
    /// The files that hold the streams, as far as they were read: that of all sessions, and after it that of
    /// each subagent, with its stream.
    files: Vec<(Arc<Rows>, Option<usize>)>,
    /// Every item that the store has.
    ids: HashSet<Id>,
    reports: Reports,
    last: Last,
    /// The subagents of which it is not known which call started them, by harness and id.
    orphans: HashSet<(String, String)>,
}

/// The messages that may be reports: the latest time that one has, and the moment of the one that was linked last.
#[derive(Default)]
pub(super) struct Last {
    report: Option<Timestamp>,
    moment: Option<Moment>,
}

impl Last {
    /// Of those `reported`.
    pub(super) fn of(streams: &[Stream], reported: &[At]) -> Last {
        let times = reported.iter();
        let times = times.map(|at| streams[at.stream].said[at.i].item.ts);
        let moments = reported.iter().map(|&At { stream, i }| {
            let (at, clock) = streams[stream].times(i);
            moment(at, clock, streams[stream].depth(), stream)
        });
        Last {
            report: times.max(),
            moment: moments.max(),
        }
    }
}

/// The end of a stream, after which the next item comes.
pub(super) struct End {
    /// The session or the subagent, as a person is told of it.
    of: String,
    /// The session that the harness wrote into its last item.
    session: String,
    is_session: bool,
    /// How many subagents stand between it and the session, itself included.
    depth: usize,
    /// The `at` and the `clock` of its last item.
    at: Timestamp,
    clock: Timestamp,
    has_entered: bool,
    /// Whether a message is in it. The file of a fork can hold copies before the first.
    has_message: bool,
    /// The number of the item that was said last, and of the one that was stored last.
    said: u64,
    stored: u64,
    /// The item that was said last.
    last: Id,
    /// Its segment. None if it has none, and is left out.
    segment: Option<Id>,
    /// The misfit that leaves out whatever still comes.
    rest: Option<usize>,
}

/// The end of each stream, by the segment that it has and the misfit that leaves out its rest.
pub(super) fn ends(
    streams: &[Stream],
    segments: &[Option<Id>],
    rest: &[Option<usize>],
) -> Vec<End> {
    let ends = streams.iter().zip(segments).zip(rest);
    let ends = ends.filter_map(|((stream, &segment), &rest)| {
        // Each stream has an item, so none is passed over.
        let last = stream.said.last()?;
        let (at, clock) = stream.times(stream.said.len() - 1);
        Some(End {
            of: stream.name(),
            session: last.item.id.session.clone(),
            is_session: matches!(stream.of, Of::Session),
            depth: stream.depth(),
            at,
            clock,
            has_entered: stream.has_entered,
            has_message: stream.said.iter().any(|said| said.item.kind.opens()),
            said: last.seq,
            stored: stream.said.iter().map(|said| said.seq).max()?,
            last: item_id(&last.item.id),
            segment,
            rest,
        })
    });
    ends.collect()
}

/// What came into the shape.
#[derive(Default)]
pub struct New {
    pub items: Vec<NewItem>,
    /// Each link that was made, and the sidethread that has it.
    pub links: Vec<(Id, core::Link)>,
}

pub struct NewItem {
    pub id: Id,
    pub item: StoredItem,
    /// The item that it stands after, in the same segment.
    pub after: Id,
}

impl Growth {
    pub(super) fn new(
        snap: &Snapshot,
        streams: &[Stream],
        ends: Vec<End>,
        ids: HashSet<Id>,
        reports: Reports,
        last: Last,
    ) -> Growth {
        let named = streams.iter().enumerate();
        let orphans = streams
            .iter()
            .filter(|s| matches!(s.of, Of::Subagent { caller: None, .. }));
        let sessions = named.clone().filter(|(_, s)| matches!(s.of, Of::Session));
        let sessions: HashMap<_, _> = sessions
            .map(|(s, stream)| ((stream.harness.clone(), stream.name.clone()), s))
            .collect();
        let main = streams.iter().find(|s| matches!(s.of, Of::Session));
        let main = main.map_or_else(|| Arc::new(snap.rows()), |s| s.rows.clone());
        let agents = named.filter(|(_, s)| !matches!(s.of, Of::Session));
        let agents = agents.map(|(s, stream)| (stream.rows.clone(), Some(s)));
        Growth {
            ends,
            sessions,
            files: std::iter::once((main, None)).chain(agents).collect(),
            ids,
            reports,
            last,
            orphans: orphans
                .map(|s| (s.harness.clone(), s.name.clone()))
                .collect(),
        }
    }

    /// Takes in what the files at `longer` have at their ends since they were read, all of which begin as they
    /// did. No other file of the thread has changed. None if `shape` is to be made anew; it is of no use then.
    pub fn take_in(&mut self, shape: &mut Shape, longer: &[PathBuf]) -> Result<Option<New>> {
        let is_known = |path: &PathBuf| self.files.iter().any(|(rows, _)| rows.path() == path);
        if !longer.iter().all(is_known) {
            return Ok(None);
        }
        // The items of subagents are stored before those of their session. So its file is read first, and every
        // report that is in it finds its sender in theirs.
        let mut later = Vec::new();
        for (file, (rows, _)) in self.files.iter().enumerate() {
            if longer.iter().any(|path| path == rows.path()) {
                later.push((file, rows.later()?));
            }
        }
        let mut new = New::default();
        let mut reported = Vec::new();
        for (file, (items, rows)) in later.into_iter().rev() {
            let rows = Arc::new(rows);
            for item in items {
                let Some(stream) = self.stream_of(file, &item) else {
                    return Ok(None);
                };
                let is_message = item.item.kind.opens();
                let is_later_turn =
                    is_message && !self.ends[stream].is_session && self.ends[stream].has_message;
                let is_from_agent = matches!(item.item.kind, Kind::Work { .. });
                let Some(is_held) = self.take(shape, stream, item, &rows, &mut new) else {
                    return Ok(None);
                };
                match is_held && is_from_agent {
                    true => {
                        let end = &self.ends[stream];
                        let moment = moment(end.at, end.clock, end.depth, stream);
                        reported.push((moment, new.items.len() - 1, is_later_turn));
                    }
                    false => shape.seen.unlinked += usize::from(is_held && is_later_turn),
                }
            }
            self.files[file].0 = rows;
        }
        // A new reading links them by when they came, those that are linked already among them.
        reported.sort_unstable();
        if let Some((first, ..)) = reported.first()
            && Some(*first) < self.last.moment
        {
            return Ok(None);
        }
        for (moment, item, is_later_turn) in reported {
            let (.., stream) = moment;
            let StoredItem { item, seq, .. } = &new.items[item].item;
            let report = Report {
                stream,
                of: self.ends[stream].of.clone(),
                seq: *seq,
                item,
                is_later_turn,
            };
            let is_held = |sent: calls::Sent| self.ends[sent.stream].segment.is_some();
            let link = link_report(shape, &self.reports, &report, is_held);
            self.last.report = self.last.report.max(Some(item.ts));
            self.last.moment = Some(moment);
            new.links.extend(link);
        }
        Ok(Some(new))
    }

    fn stream_of(&self, file: usize, Later { item, .. }: &Later) -> Option<usize> {
        let of_session = || {
            let session = (item.id.harness.clone(), item.id.session.clone());
            self.sessions.get(&session).copied()
        };
        self.files[file].1.or_else(of_session)
    }

    /// Takes in one item of `stream`, and says whether it is in the thread. None if the thread is to be read
    /// anew.
    fn take(
        &mut self,
        shape: &mut Shape,
        stream: usize,
        Later { seq, parent, item }: Later,
        rows: &Arc<Rows>,
        new: &mut New,
    ) -> Option<bool> {
        let end = &mut self.ends[stream];
        let id = item_id(&item.id);
        let is_message = item.kind.opens();
        let at = item.ts;
        // It goes on from the last item: none was taken back, and none comes late.
        let goes_on = parent.unwrap_or(end.stored) == end.said && self.ids.insert(id);
        // A session that was silent since it was attached comes into the thread with this item.
        let is_as_before = goes_on && end.has_entered;
        let is_same_agent = end.is_session
            || (end.has_message || !is_message)
                && end.session == item.id.session
                // A report that came after it may be the report of this item.
                && self.last.report.is_none_or(|last| item.ts > last);
        // It may tell the caller of a subagent that has none.
        let named = calls::names_started(&item);
        let named = named.map(|name| (item.id.harness.clone(), name.to_owned()));
        let is_silent_of_others = named.is_none_or(|agent| !self.orphans.contains(&agent));
        if !is_as_before || !is_same_agent || !is_silent_of_others {
            return None;
        }
        let model = core::Item {
            id,
            content: String::new(),
        };
        let thread = &mut shape.thread;
        let is_held = match (end.rest, end.segment) {
            (Some(rest), segment) => {
                shape.misfits[rest].left_out.push(seq);
                if segment.is_none() {
                    self.reports.said(stream, &item);
                }
                false
            }
            (None, Some(segment)) => {
                // The segment has ended if another session has the branch now, and the item is refused.
                let added = match is_message {
                    true => thread.add_turn(segment, turn_of(&item.id), model),
                    false => thread.add_item(segment, model),
                };
                let Ok(()) = added.map_err(|Refused| ()) else {
                    return None;
                };
                self.reports.said(stream, &item);
                let is_compaction = matches!(item.kind, Kind::Marker(Marker::Compaction));
                shape.seen.compactions += usize::from(is_compaction);
                new.items.push(NewItem {
                    id,
                    item: StoredItem {
                        item,
                        rows: rows.clone(),
                        seq,
                    },
                    after: end.last,
                });
                true
            }
            (None, None) => return None,
        };
        shape.stored += 1;
        (end.at, end.clock) = (end.at.max(at), end.clock.max(at));
        end.has_message |= is_message;
        (end.said, end.stored, end.last) = (seq, seq, id);
        Some(is_held)
    }
}
