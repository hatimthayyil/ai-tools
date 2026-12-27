//! The segments of a thread, wherever they are: on the trunk, in the stacks of its branches, and in
//! its sidethreads.

use super::{Branch, Id, Segment, State, Thread, Turn, segments_of_trunk};

impl Thread {
    /// The branches, the deleted ones too.
    fn branches_and_deleted(&self) -> impl Iterator<Item = &Branch> {
        let deleted = self.deleted_branches.iter().map(|(_, branch)| branch);
        self.branches.values().chain(deleted)
    }

    pub(super) fn segments(&self) -> impl Iterator<Item = &Segment> {
        let on_stacks = self.branches_and_deleted().flat_map(|branch| &branch.stack);
        let of_sidethreads = self
            .sidethreads
            .iter()
            .map(|sidethread| &sidethread.segment);
        segments_of_trunk(&self.trunk)
            .chain(on_stacks)
            .chain(of_sidethreads)
    }

    /// Whether some segment of the thread names this session.
    pub(super) fn is_session_named(&self, session_id: Id) -> bool {
        self.segments()
            .any(|segment| segment.session_id == session_id)
    }

    /// The turns of a session that are in no segment of the thread, in their order.
    pub(super) fn turns_outside(&self, mut session_turns: Vec<Turn>) -> Vec<Turn> {
        session_turns.retain(|turn| {
            let mut inside = self.segments().flat_map(|segment| &segment.turns);
            !inside.any(|other| other == turn)
        });
        session_turns
    }

    pub(super) fn open_segments(&self) -> impl Iterator<Item = &Segment> {
        self.segments()
            .filter(|segment| segment.state == State::Open)
    }

    /// The ids of the items of the thread, in all its segments.
    pub(super) fn item_ids(&self) -> impl Iterator<Item = Id> {
        self.segments().flat_map(item_ids_of_segment)
    }

    /// The open segment with this id, if the thread has it.
    pub(super) fn open_segment_by_id(&self, id: Id) -> Option<&Segment> {
        self.open_segments().find(|open| open.id == id)
    }

    /// The same, to be changed where it is: in the stack of one of the branches, or in one
    /// of the sidethreads. The trunk and the deleted branches have no open segment.
    pub(super) fn open_segment_by_id_mut(&mut self, id: Id) -> Option<&mut Segment> {
        let on_stacks = self
            .branches
            .values_mut()
            .flat_map(|branch| &mut branch.stack);
        let of_sidethreads = self
            .sidethreads
            .iter_mut()
            .map(|sidethread| &mut sidethread.segment);
        on_stacks
            .chain(of_sidethreads)
            .find(|segment| segment.id == id && segment.state == State::Open)
    }
}

/// The ids of the items of a segment, in all its turns.
pub(super) fn item_ids_of_segment(segment: &Segment) -> impl Iterator<Item = Id> {
    let items = segment.turns.iter().flat_map(|turn| &turn.items);
    items.map(|item| item.id)
}
