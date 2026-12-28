// The rules about items and turns, and about the copies that segments hold of
// them.
module turn_rules {
  import turn.Ended from "./turn"
  import turn.Open from "./turn"
  import turn.Turn from "./turn"
  import copy.haveACopyOf from "./copy"
  import copy.isCopyOf from "./copy"
  import copy.isWholeCopyOf from "./copy"
  import session.Session from "./session"
  import segment.turnsOf from "./segment"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import thread_segments.openSegmentsOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import rule_helpers.eachOnce from "./rule_helpers"
  import rule_helpers.idsOf from "./rule_helpers"
  import rule_helpers.itemsOf from "./rule_helpers"
  import rule_helpers.turnsOfSessions from "./rule_helpers"

  // Only the last turn of a session may be open.
  pure def onlyTheLastTurnOfASessionMayBeOpen(sessions: Set[Session]): bool =
    sessions.forall(session => session.turns.indices().forall(i =>
      i < session.turns.length() - 1 implies session.turns[i].state == Ended))

  // A turn has at least one item, in its session and in a segment.
  pure def aTurnHasAnItem(sessions: Set[Session], thread: Thread): bool =
    turnsOfSessions(sessions).union(asSet(turnsOf(segmentsOf(thread))))
      .forall(turn => turn.items.length() > 0)

  // An item is in one turn of one session, and there only once.
  //
  // So a session holds only what was said in it: this is the first of the three
  // things assumed of every harness.
  pure def anItemIsInOneTurn(sessions: Set[Session]): bool =
    eachOnce(itemsOf(turnsOfSessions(sessions)))

  // A segment names a session that is there. Each turn of the segment is a copy
  // of a turn of that session. In that session, these turns stand next to each
  // other, in the same order.
  pure def aSegmentIsAPartOfItsSession(sessions: Set[Session],
      thread: Thread): bool =
    asSet(segmentsOf(thread)).forall(segment => sessions.exists(session => and {
      session.id == segment.sessionId,
      segment.turns.length() == 0 or session.turns.indices().exists(first =>
        and {
          first + segment.turns.length() <= session.turns.length(),
          segment.turns.indices().forall(i =>
            isCopyOf(segment.turns[i], session.turns[first + i])),
        }),
    }))

  // Only the last turn of an open segment may be other than a whole copy of an
  // ended turn.
  pure def onlyTheLastOfAnOpenSegmentMayBeBehind(sessions: Set[Session],
      thread: Thread): bool = {
    pure val written = turnsOfSessions(sessions)
    asSet(segmentsOf(thread)).forall(segment =>
      segment.turns.indices().forall(i => or {
        segment.state == Open and i == segment.turns.length() - 1,
        written.exists(turn =>
          isWholeCopyOf(segment.turns[i], turn) and turn.state == Ended),
      }))
  }

  // What the thread has of a session is its first turns, with none left out in
  // between.
  //
  // So what it does not have yet, or never will, is what the session said last.
  pure def aSessionIsCopiedFromItsStart(sessions: Set[Session],
      thread: Thread): bool = {
    pure val copies = turnsOf(segmentsOf(thread))
    sessions.forall(session => session.turns.indices().forall(i =>
      i > 0 and copies.haveACopyOf(session.turns[i])
        implies copies.haveACopyOf(session.turns[i - 1])))
  }

  // No turn has a copy in two segments of a thread, or two in one.
  pure def aTurnIsCopiedOnce(thread: Thread): bool =
    eachOnce(turnsOf(segmentsOf(thread)))

  // No turn is cut across two segments: those that hold items of one turn are
  // one segment.
  pure def noTurnIsCutAcrossTwoSegments(sessions: Set[Session],
      thread: Thread): bool =
    turnsOfSessions(sessions).forall(turn => {
      pure val itemIds = idsOf(asSet(turn.items))
      asSet(segmentsOf(thread)).filter(segment =>
        itemIdsOfSegment(segment).intersect(itemIds) != Set()).size() <= 1
    })

  // An ended segment has at least one turn. So a session that said nothing
  // leaves no trace.
  pure def anEndedSegmentHasATurn(thread: Thread): bool =
    asSet(segmentsOf(thread)).forall(segment =>
      segment.state == Ended implies segment.turns.length() > 0)

  // No two open segments name the same session. So a session goes on in one
  // segment at a time.
  pure def noTwoOpenSegmentsNameOneSession(thread: Thread): bool =
    openSegmentsOf(thread).map(open => open.sessionId).size()
      == openSegmentsOf(thread).size()
}
