// A segment: the unit that is placed in a thread.
module segment {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"

  // State: One of two values: open or ended.
  type State = Open | Ended

  // Segment: An id, the id of a session, a state and an ordered list of turns.
  // In that session, these turns stand next to each other, in the same order.
  //
  // The segment holds the turns themselves, as the session does.
  type Segment = { id: Id, sessionId: Id, state: State, turns: List[Turn] }
}
