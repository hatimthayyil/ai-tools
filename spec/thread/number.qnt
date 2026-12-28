// The numbers that people and the assistant read and type, as in `12.3`: turn
// 12, item 3.
//
// Number: Counted from 0. Of a segment in a trunk or in a view: its position
// among the segments there. Of a turn in a trunk, in a view or in a sidethread:
// its position among the turns there, taken in order. Of an item: its position
// in its turn.
module number {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"
  import segment.Segment from "./segment"

  // The number of the segment with this id, among the segments of a trunk or of
  // a view.
  pure def segmentNumber(segments: List[Segment], id: Id): int =
    positionIn(segments, id)

  // The number of the turn with this id, among the turns of a trunk, of a view,
  // or of a sidethread's one segment.
  pure def turnNumber(segments: List[Segment], id: Id): int =
    positionIn(turnsOf(segments), id)

  // The number of the item with this id, in its turn.
  pure def itemNumber(turn: Turn, id: Id): int =
    positionIn(turn.items, id)

  // The turns of some segments, taken in order.
  pure def turnsOf(segments: List[Segment]): List[Turn] =
    segments.foldl(List(), (turns, segment) => turns.concat(segment.turns))

  // The position, counted from 0, of the one thing in a list that has this id.
  // It can only be asked of a thing that is in the list.
  pure def positionIn(things: List[{ id: Id | rest }], id: Id): int =
    things.indices().filter(i => things[i].id == id).getOnlyElement()
}
