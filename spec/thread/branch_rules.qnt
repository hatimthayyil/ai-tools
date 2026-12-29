// The rules about where segments and sessions are, and about the trunk, stacks,
// bases and deleted branches.
module branch_rules {
  import turn.Ended from "./turn"
  import turn.Id from "./turn"
  import session.Session from "./session"
  import trunk.segmentsOfTrunk from "./trunk"
  import trunk.tip from "./trunk"
  import branch.branchById from "./branch"
  import branch.hasOpenSegment from "./branch"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import thread_segments.branchesOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import branch_operations.canFoldBranch from "./branch_operations"
  import branch_operations.canLandBranch from "./branch_operations"
  import branch_operations.foldBranch from "./branch_operations"
  import branch_operations.landBranch from "./branch_operations"
  import rule_helpers.eachOnce from "./rule_helpers"
  import rule_helpers.idsOf from "./rule_helpers"

  // A segment is in one place: on the trunk, in one stack, or in one
  // sidethread. So Land moves segments and leaves none behind.
  pure def aSegmentIsInOnePlace(thread: Thread): bool =
    eachOnce(segmentsOf(thread))

  // Where a session can be: on the trunk, landed by the branch with this id, in
  // the stack of the branch with this id, or in the sidethread with this id.
  type Place = OnTrunk(Id) | InStack(Id) | InSidethread(Id)

  // For each segment of a thread, its place and the id of the session that it
  // names. Those of the trunk are in their order, and so are those of a stack.
  pure def placesOf(thread: Thread): List[(Place, Id)] =
    thread.trunk
      .foldl(List(), (places, landed) => places.append(
        (OnTrunk(landed.branchId), landed.segment.sessionId)))
      .concat(branchesOf(thread).fold(List(), (places, branch) =>
        places.concat(branch.stack.foldl(List(), (stacked, segment) =>
          stacked.append((InStack(branch.id), segment.sessionId))))))
      .concat(thread.sidethreads.fold(List(), (places, sidethread) =>
        places.append(
          (InSidethread(sidethread.id), sidethread.segment.sessionId))))

  // A session is in one place: on one branch, deleted or not, or in one
  // sidethread. The segments that name it are next to each other in the stack
  // of that branch, or are next to each other on the trunk under its id, or are
  // the one segment of a sidethread.
  //
  // So of any two segments that name it, the later one has the place of the
  // earlier one, and comes directly after a segment that names it there too.
  pure def aSessionIsInOnePlace(thread: Thread): bool = {
    pure val places = placesOf(thread)
    places.indices().forall(later =>
      places.indices().filter(earlier => earlier < later).forall(earlier =>
        places[earlier]._2 == places[later]._2 implies and {
          places[later] == places[earlier],
          places[later - 1] == places[earlier],
        }))
  }

  // A session that has a segment on the trunk has none in a stack.
  //
  // This follows from `aSessionIsInOnePlace`. It is kept because it says
  // plainly that Land closes the sessions of a stack: none of them opens a
  // segment again.
  pure def aLandedSessionIsInNoStack(thread: Thread): bool =
    asSet(segmentsOfTrunk(thread.trunk)).forall(landed =>
      branchesOf(thread).forall(branch =>
        asSet(branch.stack).forall(stacked =>
          stacked.sessionId != landed.sessionId)))

  // Each segment on the trunk has the id of a branch of the thread, deleted or
  // not.
  //
  // That this branch landed it is in `theTrunkGainsAWholeStack`, and that the
  // segment keeps the id is in `theTrunkGrowsAtItsEnd`.
  pure def aLandedSegmentHasItsBranch(thread: Thread): bool =
    asSet(thread.trunk).forall(landed =>
      branchesOf(thread).exists(branch => branch.id == landed.branchId))

  // Every segment on the trunk is ended.
  pure def everyTrunkSegmentIsEnded(thread: Thread): bool =
    asSet(segmentsOfTrunk(thread.trunk))
      .forall(segment => segment.state == Ended)

  // Only the last segment of a stack may be open.
  pure def onlyTheLastOfAStackMayBeOpen(thread: Thread): bool =
    branchesOf(thread).forall(branch => branch.stack.indices().forall(i =>
      i < branch.stack.length() - 1 implies branch.stack[i].state == Ended))

  // A base is from 0 to the trunk's tip.
  //
  // This follows from `aBaseMovesOnlyToTheTip`, with `aNewBranchStartsAtTheTip`
  // and `theTrunkGrowsAtItsEnd`, as a thread begins with no branches. It is
  // kept because the definition of Base says it.
  pure def aBaseIsWithinTheTrunk(thread: Thread): bool =
    branchesOf(thread).forall(branch =>
      0 <= branch.base and branch.base <= tip(thread.trunk))

  // Right after Fold, the branch's base is the trunk's tip, and its stack has
  // no open segment.
  //
  // This rule and the next one try the operation itself, on each branch that it
  // is possible on. They do not see what the machine does with it.
  pure def aFoldedBranchIsAtTheTip(sessions: Set[Session],
      thread: Thread): bool =
    idsOf(thread.branches).filter(id => canFoldBranch(sessions, thread, id))
      .forall(id => {
        pure val folded = foldBranch(thread, id).branches.branchById(id)
        folded.base == tip(thread.trunk) and not(hasOpenSegment(folded.stack))
      })

  // Right after Land, the branch's base is the trunk's tip, and its stack is
  // empty.
  pure def aLandedBranchIsAtTheTip(sessions: Set[Session],
      thread: Thread): bool =
    idsOf(thread.branches).filter(id => canLandBranch(sessions, thread, id))
      .forall(id => {
        pure val after = landBranch(thread, id)
        pure val landed = after.branches.branchById(id)
        landed.base == tip(after.trunk) and landed.stack == List()
      })

  // A deleted branch is among the deleted ones only once, and is not one of the
  // thread's branches too.
  pure def aDeletedBranchIsInOnePlace(thread: Thread): bool = and {
    eachOnce(thread.deletedBranches),
    idsOf(asSet(thread.deletedBranches)).intersect(idsOf(thread.branches))
      == Set(),
  }

  // Nothing in a deleted branch is open.
  //
  // This follows from `aDeletedBranchIsInOnePlace`, with
  // `aBranchIsDeletedAsItIs`, `deletedBranchesStayAsTheyAre` and
  // `aNewBranchStartsAtTheTip`. It is kept because Sync relies on it: it
  // changes no deleted branch.
  pure def aDeletedBranchHasNothingOpen(thread: Thread): bool =
    asSet(thread.deletedBranches)
      .forall(branch => not(hasOpenSegment(branch.stack)))
}
