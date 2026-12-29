// The rules about change for segments: what they take in, how they end, and
// what a session has said when it is closed.
//
// Each compares what was there before an operation with what is there after it.
module segment_change_rules {
  import turn.Ended from "./turn"
  import turn.Open from "./turn"
  import turn.Turn from "./turn"
  import session.Session from "./session"
  import session.sessionById from "./session"
  import segment.turnsOf from "./segment"
  import trunk.tip from "./trunk"
  import thread.Thread from "./thread"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import list.asSet from "./list"
  import list.lastOf from "./list"
  import thread_segments.segmentsOf from "./thread_segments"
  import change_rules.branchesInBoth from "./change_rules"
  import rule_helpers.idsOf from "./rule_helpers"
  import session_change_rules.grewAtTheEnd from "./session_change_rules"

  // The turns of a session that the thread has no copy of, in their order. The
  // operations do not use this one, so a fault in what they ask is seen here.
  pure def turnsWithoutACopy(session: Session, thread: Thread): List[Turn] = {
    pure val copied = idsOf(asSet(turnsOf(segmentsOf(thread))))
    session.turns.select(turn => not(copied.contains(turn.id)))
  }

  // A new segment is open, and holds a whole copy of each turn of its session
  // that no segment had a copy of before.
  pure def aNewSegmentHoldsWhatNoSegmentHeld(before: SessionsAndThread,
      after: SessionsAndThread): bool =
    asSet(segmentsOf(after.thread))
      .filter(segment =>
        not(idsOf(asSet(segmentsOf(before.thread))).contains(segment.id)))
      .forall(segment => and {
        segment.state == Open,
        segment.turns == turnsWithoutACopy(
          after.sessions.sessionById(segment.sessionId), before.thread),
      })

  // A segment keeps its session, and its turns only grow, at the end. One that
  // is taken away was open and held no turn.
  pure def aSegmentGrowsAtItsEnd(before: Thread, after: Thread): bool =
    asSet(segmentsOf(before)).forall(old => {
      pure val now =
        asSet(segmentsOf(after)).filter(segment => segment.id == old.id)
      if (now == Set()) old.state == Open and old.turns.length() == 0
      else now.forall(segment => and {
        segment.sessionId == old.sessionId,
        grewAtTheEnd(old.turns, segment.turns),
      })
    })

  // An ended segment never changes, and never opens again.
  pure def anEndedSegmentNeverChanges(before: Thread, after: Thread): bool =
    asSet(segmentsOf(before)).filter(segment => segment.state == Ended)
      .subseteq(asSet(segmentsOf(after)))

  // When a segment ends, every turn of its session has ended and has a whole
  // copy in the thread.
  //
  // So a segment never ends inside a turn, or behind its session.
  pure def aSegmentEndsWithAllThatWasSaid(before: Thread,
      after: SessionsAndThread): bool = {
    pure val copies = asSet(segmentsOf(after.thread))
      .map(segment => asSet(segment.turns)).flatten()
    asSet(segmentsOf(before)).filter(old => old.state == Open).forall(old =>
      asSet(segmentsOf(after.thread)).forall(now =>
        now.id == old.id and now.state == Ended implies
          asSet(after.sessions.sessionById(now.sessionId).turns).forall(turn =>
            turn.state == Ended and copies.contains(turn))))
  }

  // A segment takes nothing in as it ends: its turns are as they were before
  // the operation. So a sync does not end the segment that it brings up to
  // date.
  pure def aSegmentEndsAsItWas(before: Thread, after: Thread): bool =
    asSet(segmentsOf(before)).filter(old => old.state == Open).forall(old =>
      asSet(segmentsOf(after)).forall(now =>
        now.id == old.id and now.state == Ended implies
          now.turns == old.turns))

  // When a stack lands, every turn of the session that its last segment names
  // has a copy in the thread.
  //
  // Of the sessions before the last one the next rule says it: each had all it
  // had said in the thread when the one after it was let in.
  pure def aStackLandsWithAllThatItsLastSessionSaid(before: Thread,
      after: SessionsAndThread): bool =
    tip(after.thread.trunk) > tip(before.trunk) implies
      branchesInBoth(before, after.thread).forall(((old, now)) =>
        old.stack != List() and now.stack == List() implies
          turnsWithoutACopy(after.sessions.sessionById(
            lastOf(old.stack).sessionId), after.thread) == List())

  // When a newer session is let in on a branch, every turn of the session
  // before it has a copy in the thread.
  pure def aNewerSessionComesInAfterAllOfTheOlder(before: Thread,
      after: SessionsAndThread): bool =
    branchesInBoth(before, after.thread).forall(((old, now)) =>
      old.stack.length() == 0 or now.stack.length() <= old.stack.length()
        or lastOf(now.stack).sessionId == lastOf(old.stack).sessionId
        or turnsWithoutACopy(after.sessions.sessionById(
          lastOf(old.stack).sessionId), after.thread) == List())
}
