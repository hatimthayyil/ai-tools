//! The numbers that people and the assistant read and type, as in `12.3`: turn 12, item 3.
//!
//! Number: Counted from 0. Of a segment in a trunk or in a view: its position among the segments
//! there. Of a turn in a trunk, in a view or in a sidethread: its position among the turns there,
//! taken in order. Of an item: its position in its turn.
//!
//! What is not there has no number.

use super::{Id, Segment, Turn};

/// The number of the segment with this id, among the segments of a trunk or of a view.
pub fn segment_number<'a>(
    segments: impl IntoIterator<Item = &'a Segment>,
    id: Id,
) -> Option<usize> {
    segments.into_iter().position(|segment| segment.id == id)
}

/// The number of the turn with this id, among the turns of a trunk, of a view, or of a sidethread's
/// one segment.
pub fn turn_number<'a>(segments: impl IntoIterator<Item = &'a Segment>, id: Id) -> Option<usize> {
    segments
        .into_iter()
        .flat_map(|segment| &segment.turns)
        .position(|turn| turn.id == id)
}

/// The number of the item with this id, in its turn.
pub fn item_number(turn: &Turn, id: Id) -> Option<usize> {
    turn.items.iter().position(|item| item.id == id)
}
