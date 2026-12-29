// A segment: the unit that is placed in a thread.
module segment {
  import turn.Id from "./turn"
  import turn.State from "./turn"
  import turn.Turn from "./turn"

  // Segment: An id, the id of a session, a state and an ordered list of turns.
  // Each is a copy of a turn of that session. In that session, these turns
  // stand next to each other, in the same order. Only the last turn of an open
  // segment may be other than a whole copy of an ended turn.
  type Segment = { id: Id, sessionId: Id, state: State, turns: List[Turn] }

  // The turns of some segments, taken in order.
  pure def turnsOf(segments: List[Segment]): List[Turn] =
    segments.foldl(List(), (turns, segment) => turns.concat(segment.turns))
}
