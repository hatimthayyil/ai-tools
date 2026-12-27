// The acts that add to an open segment: Add a turn and Add an item.
//
// The open segment is a branch's or a sidethread's. Both acts name it by its
// id, and do not ask which it is.
//
// Each act has a condition, `can...`, which says when it is possible, and a
// change, which gives the sessions and the thread after it.
module turn_acts {
  import turn.Id from "./turn"
  import turn.Item from "./turn"
  import turn.withItem from "./turn"
  import thread.Thread from "./thread"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import sessions_and_thread.sessionById from "./sessions_and_thread"
  import sessions_and_thread.withTurns from "./sessions_and_thread"
  import thread_segments.openSegmentById from "./thread_segments"
  import thread_segments.openSegmentsOf from "./thread_segments"
  import thread_segments.withSegment from "./thread_segments"

  // Add a turn: Adds a turn to the end of an open segment. The turn holds one
  // item. In the segment's session, the turn comes directly after the segment's
  // last turn.
  //
  // The turn goes to the end of the session. The segment's last turn is there:
  // the rule `aSessionEndsWhereItsOpenSegmentEnds` says so.
  pure def canAddTurn(thread: Thread, segmentId: Id): bool =
    openSegmentsOf(thread).exists(open => open.id == segmentId)

  pure def addTurn(before: SessionsAndThread, segmentId: Id,
      turnId: Id, first: Item): SessionsAndThread = {
    pure val turn = { id: turnId, items: List(first) }
    pure val open = openSegmentById(before.thread, segmentId)
    pure val session = before.sessions.sessionById(open.sessionId)
    {
      sessions:
        before.sessions.withTurns(session, session.turns.append(turn)),
      thread: before.thread.withSegment(
        { ...open, turns: open.turns.append(turn) }),
    }
  }

  // Add an item: Adds an item to the end of the last turn of an open segment.
  //
  // The turn is held in the segment and in its session, and gets the item in
  // both. By the same rule, it is the last turn of the session too.
  pure def canAddItem(thread: Thread, segmentId: Id): bool =
    openSegmentsOf(thread).exists(open => open.id == segmentId)

  pure def addItem(before: SessionsAndThread, segmentId: Id,
      added: Item): SessionsAndThread = {
    pure val open = openSegmentById(before.thread, segmentId)
    pure val session = before.sessions.sessionById(open.sessionId)
    {
      sessions:
        before.sessions.withTurns(session, session.turns.withItem(added)),
      thread: before.thread.withSegment(
        { ...open, turns: open.turns.withItem(added) }),
    }
  }
}
