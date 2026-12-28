// The rules about the trunk, stacks, bases, views and deleted branches.
module branch_rules {
  import turn.Id from "./turn"
  import segment.Ended from "./segment"
  import trunk.segmentsOfTrunk from "./trunk"
  import trunk.tip from "./trunk"
  import branch.hasOpenSegment from "./branch"
  import branch.view from "./branch"
  import number.turnsOf from "./number"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import thread_segments.branchesOf from "./thread_segments"
  import thread_segments.deletedOf from "./thread_segments"
  import thread_segments.notDeletedOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import branch_acts.canFoldBranch from "./branch_acts"
  import branch_acts.canLandBranch from "./branch_acts"
  import branch_acts.foldBranch from "./branch_acts"
  import branch_acts.landBranch from "./branch_acts"
  import rule_helpers.eachOnce from "./rule_helpers"
  import rule_helpers.idsOf from "./rule_helpers"

  // A segment is in one place: on the trunk, in one stack, or in one
  // sidethread.
  //
  // This follows from `aTurnIsInAtMostOneSegment`, with `aSegmentHasATurn` and
  // `noTwoThingsShareAnId`. It is kept because it says plainly that Land moves
  // segments and leaves none behind.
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

  // A session is in one place. The segments that name it are next to each other
  // in one stack, or are next to each other on the trunk under the id of one
  // branch, or are the one segment of a sidethread.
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

  // Right after Fold, the branch's base is the trunk's tip.
  //
  // This rule and the next two try the act itself, on each branch that it is
  // possible on. They do not see what the machine does with it.
  pure def foldSetsTheBaseToTheTip(thread: Thread): bool =
    thread.branches.keys().filter(name => canFoldBranch(thread, name))
      .forall(name => {
        pure val after = foldBranch(thread, name)
        after.branches.get(name).base == tip(after.trunk)
      })

  // Right after Fold, the branch's stack has no open segment.
  pure def foldLeavesNothingOpen(thread: Thread): bool =
    thread.branches.keys().filter(name => canFoldBranch(thread, name))
      .forall(name =>
        not(hasOpenSegment(foldBranch(thread, name).branches.get(name).stack)))

  // Right after Land, the branch's base is the trunk's tip.
  pure def landSetsTheBaseToTheTip(thread: Thread): bool =
    thread.branches.keys().filter(name => canLandBranch(thread, name))
      .forall(name => {
        pure val after = landBranch(thread, name)
        after.branches.get(name).base == tip(after.trunk)
      })

  // A turn on the trunk has the same number there and in every view that shows
  // it.
  //
  // This follows from `aTurnIsInAtMostOneSegment`, with
  // `aBaseIsWithinTheTrunk`. It is kept because people read and type these
  // numbers, whichever view they look at.
  pure def aTrunkTurnHasOneNumber(thread: Thread): bool =
    branchesOf(thread).forall(branch => {
      pure val onTrunk = turnsOf(segmentsOfTrunk(thread.trunk))
      pure val seen = turnsOf(view(thread.trunk, branch))
      onTrunk.indices().forall(i => seen.indices().forall(j =>
        onTrunk[i].id == seen[j].id implies i == j))
    })

  // A deleted branch is among the deleted ones only once, and is not one of the
  // thread's branches too.
  //
  // `noBranchHasTwoNames` is about the thread's branches among themselves.
  pure def aDeletedBranchIsInOnePlace(thread: Thread): bool = and {
    eachOnce(deletedOf(thread)),
    idsOf(asSet(deletedOf(thread))).intersect(idsOf(notDeletedOf(thread)))
      == Set(),
  }

  // Nothing in a deleted branch is open.
  //
  // This follows from `aDeletedBranchIsInOnePlace`, with
  // `aBranchIsDeletedAsItIs`, `deletedBranchesStayAsTheyAre` and
  // `aNewBranchStartsAtTheTip`. It is kept because Add a turn and Add an item
  // rely on it: they change no deleted branch.
  pure def aDeletedBranchHasNothingOpen(thread: Thread): bool =
    asSet(deletedOf(thread)).forall(branch => not(hasOpenSegment(branch.stack)))
}
