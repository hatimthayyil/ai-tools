// The rules about ids and names.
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
  // The turns are taken from the sessions only. A segment's turns are in a
  // session too: `aSegmentIsAPartOfItsSession` says so.
  pure def allIdsOf(held: SessionsAndThread): Set[Id] = Set(
    Set(held.thread.id),
    idsOf(branchesOf(held.thread)),
    idsOf(held.thread.sidethreads),
    idsOf(asSet(segmentsOf(held.thread))),
    idsOf(held.sessions),
    idsOf(turnsOfSessions(held.sessions)),
    idsOf(asSet(itemsOf(turnsOfSessions(held.sessions)))),
  ).flatten()

  // No two things have the same id.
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

  // No two sessions have the same harness and name.
  pure def noTwoSessionsShareAName(sessions: Set[Session]): bool =
    sessions.map(session => (session.harness, session.name)).size()
      == sessions.size()

  // Each of a thread's branches has its own name: no branch has two.
  //
  // That no name has two branches is in the type.
  pure def noBranchHasTwoNames(thread: Thread): bool =
    thread.branches.keys().map(name => thread.branches.get(name).id).size()
      == thread.branches.keys().size()
}
