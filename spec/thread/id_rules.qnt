// The rules about ids, keys and counts.
module id_rules {
  import turn.Id from "./turn"
  import session.Session from "./session"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import thread_segments.branchesOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import rule_helpers.idsOf from "./rule_helpers"
  import rule_helpers.itemsOf from "./rule_helpers"
  import rule_helpers.turnsOfSessions from "./rule_helpers"

  // Every id in the sessions and the thread.
  //
  // The turns are taken from the sessions only. A segment holds copies, which
  // have the ids of the turns: `aSegmentIsAPartOfItsSession` says so.
  pure def allIdsOf(held: SessionsAndThread): Set[Id] = Set(
    Set(held.thread.id),
    idsOf(branchesOf(held.thread)),
    idsOf(held.thread.sidethreads),
    idsOf(asSet(segmentsOf(held.thread))),
    idsOf(held.sessions),
    idsOf(turnsOfSessions(held.sessions)),
    idsOf(asSet(itemsOf(turnsOfSessions(held.sessions)))),
  ).flatten()

  // No two things have the same id. A thing and its copy are one thing here.
  //
  // So there are as many ids as things. The 1 is the thread.
  pure def noTwoThingsShareAnId(held: SessionsAndThread): bool =
    allIdsOf(held).size() == 1
      + branchesOf(held.thread).size()
      + held.thread.sidethreads.size()
      + asSet(segmentsOf(held.thread)).size()
      + held.sessions.size()
      + turnsOfSessions(held.sessions).size()
      + asSet(itemsOf(turnsOfSessions(held.sessions))).size()

  // No two sessions have the same harness and key.
  pure def noTwoSessionsShareAKey(sessions: Set[Session]): bool =
    sessions.map(session => (session.harness, session.key)).size()
      == sessions.size()

  // No two of a thread's branches and deleted branches have the same count.
  pure def noTwoBranchesShareACount(thread: Thread): bool =
    branchesOf(thread).map(branch => branch.count).size()
      == branchesOf(thread).size()

  // No two of a thread's sidethreads have the same count.
  pure def noTwoSidethreadsShareACount(thread: Thread): bool =
    thread.sidethreads.map(sidethread => sidethread.count).size()
      == thread.sidethreads.size()
}
