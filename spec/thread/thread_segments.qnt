// The segments of a thread, wherever they are: on the trunk, in the stacks of
// its branches and deleted branches, and in its sidethreads. And what they hold
// of a session.
module thread_segments {
  import turn.Id from "./turn"
  import turn.Open from "./turn"
  import turn.Turn from "./turn"
  import copy.haveACopyOf from "./copy"
  import session.Session from "./session"
  import session.sessionById from "./session"
  import segment.Segment from "./segment"
  import segment.turnsOf from "./segment"
  import trunk.segmentsOfTrunk from "./trunk"
  import branch.Branch from "./branch"
  import branch.hasOpenSegment from "./branch"
  import branch.withOpenSegment from "./branch"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import list.lastOf from "./list"

  // The branches and the deleted branches of a thread.
  pure def branchesOf(thread: Thread): Set[Branch] =
    thread.branches.union(asSet(thread.deletedBranches))

  // The segments of a thread. A segment in two places is in the list twice. A
  // branch in two places is looked through once: `aDeletedBranchIsInOnePlace`
  // is about that.
  pure def segmentsOf(thread: Thread): List[Segment] =
    segmentsOfTrunk(thread.trunk)
      .concat(branchesOf(thread).fold(List(), (segments, branch) =>
        segments.concat(branch.stack)))
      .concat(thread.sidethreads.fold(List(), (segments, sidethread) =>
        segments.append(sidethread.segment)))

  // Whether some segment of the thread names the session with this id.
  pure def isNamedIn(sessionId: Id, thread: Thread): bool =
    asSet(segmentsOf(thread)).exists(segment => segment.sessionId == sessionId)

  // Whether every turn of a session has a copy in the thread.
  pure def isAllIn(session: Session, thread: Thread): bool = {
    pure val copies = turnsOf(segmentsOf(thread))
    asSet(session.turns).forall(turn => copies.haveACopyOf(turn))
  }

  // Whole copies of the turns of a session that none of these segments has a
  // copy of, in the session's order.
  pure def copiesOfTheRest(session: Session,
      segments: List[Segment]): List[Turn] = {
    pure val copies = turnsOf(segments)
    session.turns.select(turn => not(copies.haveACopyOf(turn)))
  }

  // An open segment of the thread as Sync would make it.
  pure def asSyncWouldMakeIt(open: Segment, sessions: Set[Session],
      thread: Thread): Segment = {
    pure val others = segmentsOf(thread).select(other => other.id != open.id)
    { ...open, turns: copiesOfTheRest(
      sessions.sessionById(open.sessionId), others) }
  }

  pure def openSegmentsOf(thread: Thread): Set[Segment] =
    asSet(segmentsOf(thread)).filter(segment => segment.state == Open)

  // The open segment with this id. The thread must have it.
  pure def openSegmentById(thread: Thread, id: Id): Segment =
    openSegmentsOf(thread).filter(open => open.id == id).getOnlyElement()

  // The ids of the items of a segment, in all its turns.
  pure def itemIdsOfSegment(segment: Segment): Set[Id] =
    asSet(segment.turns).map(turn => asSet(turn.items).map(held => held.id))
      .flatten()

  // The ids of the items of a thread, in all its segments.
  pure def itemIdsOfThread(thread: Thread): Set[Id] =
    asSet(segmentsOf(thread)).map(segment => itemIdsOfSegment(segment))
      .flatten()

  // The thread with an open segment changed, where it is: in the stack of one
  // of its branches, or in one of its sidethreads. The trunk and the deleted
  // branches have no open segment, so they stay as they are.
  pure def withSegment(thread: Thread, changed: Segment): Thread = {
    ...thread,
    branches: thread.branches.map(branch =>
      if (hasOpenSegment(branch.stack)
          and lastOf(branch.stack).id == changed.id)
        { ...branch, stack: branch.stack.withOpenSegment(changed) }
      else branch),
    sidethreads: thread.sidethreads.map(sidethread =>
      if (sidethread.segment.id == changed.id)
        { ...sidethread, segment: changed }
      else sidethread),
  }
}
