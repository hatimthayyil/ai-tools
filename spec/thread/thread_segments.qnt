// The segments of a thread, wherever they are: on the trunk, in the stacks of
// its branches, and in its sidethreads.
module thread_segments {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"
  import session.Session from "./session"
  import segment.Open from "./segment"
  import segment.Segment from "./segment"
  import trunk.segmentsOfTrunk from "./trunk"
  import branch.Branch from "./branch"
  import branch.hasOpenSegment from "./branch"
  import branch.openSegmentOf from "./branch"
  import branch.withOpenSegment from "./branch"
  import number.turnsOf from "./number"
  import thread.Thread from "./thread"
  import list.asSet from "./list"

  // A thread's branches, without the deleted ones.
  pure def notDeletedOf(thread: Thread): Set[Branch] =
    thread.branches.keys().map(name => thread.branches.get(name))

  // A thread's deleted branches, in their order, without their names.
  pure def deletedOf(thread: Thread): List[Branch] =
    thread.deletedBranches.foldl(List(), (done, named) =>
      done.append(named._2))

  // The branches of a thread, the deleted ones too.
  pure def branchesOf(thread: Thread): Set[Branch] =
    notDeletedOf(thread).union(asSet(deletedOf(thread)))

  // The segments of a thread: on the trunk, in the stacks, in the sidethreads.
  // A segment in two places is in the list twice. A branch in two places is
  // looked through once: `noBranchHasTwoNames` and `aDeletedBranchIsInOnePlace`
  // are about that.
  pure def segmentsOf(thread: Thread): List[Segment] =
    segmentsOfTrunk(thread.trunk)
      .concat(branchesOf(thread).fold(List(), (segments, branch) =>
        segments.concat(branch.stack)))
      .concat(thread.sidethreads.fold(List(), (segments, sidethread) =>
        segments.append(sidethread.segment)))

  // Whether some segment of the thread names this session.
  pure def isNamedIn(session: Session, thread: Thread): bool =
    asSet(segmentsOf(thread)).exists(segment => segment.sessionId == session.id)

  // The turns of a session that are in no segment of the thread, in their
  // order.
  pure def turnsOutside(session: Session, thread: Thread): List[Turn] = {
    pure val inside = asSet(turnsOf(segmentsOf(thread)))
    session.turns.select(turn => not(inside.contains(turn)))
  }

  pure def openSegmentsOf(thread: Thread): Set[Segment] =
    asSet(segmentsOf(thread)).filter(segment => segment.state == Open)

  // The ids of the items of a segment, in all its turns.
  pure def itemIdsOfSegment(segment: Segment): Set[Id] =
    asSet(segment.turns).map(turn => asSet(turn.items).map(held => held.id))
      .flatten()

  // The ids of the items of a thread, in all its segments.
  pure def itemIdsOfThread(thread: Thread): Set[Id] =
    asSet(segmentsOf(thread)).map(segment => itemIdsOfSegment(segment))
      .flatten()

  // The open segment with this id. The thread must have it.
  pure def openSegmentById(thread: Thread, id: Id): Segment =
    openSegmentsOf(thread).filter(open => open.id == id).getOnlyElement()

  // The thread with an open segment changed, where it is: in the stack of one
  // of its branches, or in one of its sidethreads. The trunk and the deleted
  // branches have no open segment, so they stay as they are.
  pure def withSegment(thread: Thread, changed: Segment): Thread = {
    ...thread,
    branches: thread.branches.keys().mapBy(name => {
      pure val branch = thread.branches.get(name)
      if (hasOpenSegment(branch.stack)
          and openSegmentOf(branch.stack).id == changed.id)
        { ...branch, stack: branch.stack.withOpenSegment(changed) }
      else branch
    }),
    sidethreads: thread.sidethreads.map(sidethread =>
      if (sidethread.segment.id == changed.id)
        { ...sidethread, segment: changed }
      else sidethread),
  }
}
