// The rules about items, turns, and the sessions and segments that hold them.
module turn_rules {
  import turn.lastTurnOf from "./turn"
  import session.Session from "./session"
  import thread.Thread from "./thread"
  import number.turnsOf from "./number"
  import list.asSet from "./list"
  import list.beginsWith from "./list"
  import thread_segments.openSegmentsOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import rule_helpers.eachOnce from "./rule_helpers"
  import rule_helpers.itemsOf from "./rule_helpers"
  import rule_helpers.turnsOfSessions from "./rule_helpers"

  // The session that an open segment names ends with that segment's last turn.
  //
  // Add a turn and Add an item rely on this: they add at the end of both.
  pure def aSessionEndsWhereItsOpenSegmentEnds(sessions: Set[Session],
      thread: Thread): bool =
    openSegmentsOf(thread).forall(open => sessions.exists(session => and {
      session.id == open.sessionId,
      session.turns.length() > 0,
      open.turns.length() > 0,
      lastTurnOf(session.turns) == lastTurnOf(open.turns),
    }))

  // A segment names a session that is there. The segment's turns stand next to
  // each other in that session, in the same order.
  pure def aSegmentIsAPartOfItsSession(sessions: Set[Session],
      thread: Thread): bool =
    asSet(segmentsOf(thread)).forall(segment => sessions.exists(session =>
      session.id == segment.sessionId and session.turns.indices().exists(i =>
        session.turns.slice(i, session.turns.length())
          .beginsWith(segment.turns))))

  // No two open segments name the same session.
  //
  // This follows from `aSessionEndsWhereItsOpenSegmentEnds`, with
  // `aTurnIsInAtMostOneSegment` and `noTwoThingsShareAnId`. It is kept because
  // it says plainly that a session goes on in one segment at a time.
  pure def noTwoOpenSegmentsNameOneSession(thread: Thread): bool =
    openSegmentsOf(thread).map(open => open.sessionId).size()
      == openSegmentsOf(thread).size()

  // The segments that name one session together hold all its turns.
  //
  // No two of them share a turn: `aTurnIsInAtMostOneSegment` says so.
  //
  // Open a segment takes in every turn of the session that is in no segment
  // yet, and an act that adds a turn to a session adds it to a segment too.
  pure def aSessionIsWhollyInItsSegments(sessions: Set[Session],
      thread: Thread): bool =
    sessions.forall(session => asSet(session.turns).forall(turn =>
      asSet(segmentsOf(thread)).exists(segment =>
        segment.sessionId == session.id
          and asSet(segment.turns).contains(turn))))

  // A segment has at least one turn.
  //
  // This follows from `aNewSegmentHoldsWhatNoSegmentHeld`, with
  // `aSegmentGrowsAtItsEnd` and `noTwoThingsShareAnId`, as a thread begins with
  // no segments. It is kept because Add an item relies on it: it adds to the
  // last turn.
  pure def aSegmentHasATurn(thread: Thread): bool =
    asSet(segmentsOf(thread)).forall(segment => segment.turns.length() > 0)

  // A turn has at least one item.
  pure def aTurnHasAnItem(sessions: Set[Session]): bool =
    turnsOfSessions(sessions).forall(turn => turn.items.length() > 0)

  // A turn is in at most one segment, and there only once.
  pure def aTurnIsInAtMostOneSegment(thread: Thread): bool =
    eachOnce(turnsOf(segmentsOf(thread)))

  // An item is in one turn, and there only once.
  pure def anItemIsInOneTurn(sessions: Set[Session]): bool =
    eachOnce(itemsOf(turnsOfSessions(sessions)))
}
