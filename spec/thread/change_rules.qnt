// The rules about change for the trunk and the branches: what one operation may
// do to them. That no id is lost is here too.
//
// Each compares what was there before an operation with what is there after it.
// What every operation keeps is kept for good.
//
// Those about sessions, segments, deleted branches and sidethreads are in the
// files of those names, and those about numbers in `address_rules.qnt`.
module change_rules {
  import segment.turnsOf from "./segment"
  import trunk.segmentsOfTrunk from "./trunk"
  import trunk.tip from "./trunk"
  import branch.Branch from "./branch"
  import branch.hasOpenSegment from "./branch"
  import branch.view from "./branch"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import list.beginsWith from "./list"
  import list.lastOf from "./list"
  import list.withoutLast from "./list"
  import thread_segments.branchesOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import id_rules.allIdsOf from "./id_rules"
  import rule_helpers.idsInOrder from "./rule_helpers"
  import rule_helpers.idsOf from "./rule_helpers"

  // No id is lost, but that of a segment that held no turn. Every other id that
  // was there is still there.
  //
  // A lost one is not given again: the machine gives each id once.
  pure def noIdIsLost(before: SessionsAndThread,
      after: SessionsAndThread): bool =
    allIdsOf(before)
      .exclude(idsOf(asSet(segmentsOf(before.thread)).filter(segment =>
        segment.turns.length() == 0)))
      .subseteq(allIdsOf(after))

  // The trunk only grows, at its end.
  pure def theTrunkGrowsAtItsEnd(before: Thread, after: Thread): bool =
    after.trunk.beginsWith(before.trunk)

  // What the trunk gains is the whole stack of one branch, in its order, each
  // segment with the branch's id.
  //
  // `theTrunkGrowsAtItsEnd` follows from this. It is kept because people rely
  // on it: what has landed stays.
  pure def theTrunkGainsAWholeStack(before: Thread, after: Thread): bool =
    after.trunk == before.trunk or before.branches.exists(branch =>
      after.trunk == before.trunk.concat(branch.stack.foldl(List(),
        (landed, segment) =>
          landed.append({ segment: segment, branchId: branch.id }))))

  // Each branch that was there before and is still there, as it was and as it
  // is now.
  pure def branchesInBoth(before: Thread,
      after: Thread): Set[(Branch, Branch)] =
    tuples(branchesOf(before), branchesOf(after))
      .filter(((old, now)) => old.id == now.id)

  // A stack only grows, at its end, or its last segment, which held no turn, is
  // taken away, or it is emptied and all its segments go to the end of the
  // trunk.
  pure def aStackKeepsItsOrder(before: Thread, after: Thread): bool =
    branchesInBoth(before, after).forall(((old, now)) => or {
      idsInOrder(now.stack).beginsWith(idsInOrder(old.stack)),
      and {
        old.stack.length() > 0,
        lastOf(old.stack).turns.length() == 0,
        now.stack == withoutLast(old.stack),
      },
      now.stack == List() and segmentsOfTrunk(after.trunk)
        == segmentsOfTrunk(before.trunk).concat(old.stack),
    })

  // A new branch is one of the thread's branches, with the trunk's tip as its
  // base and an empty stack. Its count is how many branches and deleted
  // branches there were.
  pure def aNewBranchStartsAtTheTip(before: Thread, after: Thread): bool =
    branchesOf(after)
      .filter(branch => not(idsOf(branchesOf(before)).contains(branch.id)))
      .forall(branch => and {
        after.branches.contains(branch),
        branch.count == branchesOf(before).size(),
        branch.base == tip(after.trunk),
        branch.stack == List(),
      })

  // The count of a branch never changes, and neither does that of a sidethread.
  pure def aCountNeverChanges(before: Thread, after: Thread): bool = and {
    branchesInBoth(before, after).forall(((old, now)) =>
      now.count == old.count),
    tuples(before.sidethreads, after.sidethreads).forall(((old, now)) =>
      old.id == now.id implies now.count == old.count),
  }

  // When a branch gets another name, nothing else changes, and it is not a
  // deleted one.
  pure def aNameChangesAlone(before: Thread, after: Thread): bool =
    branchesInBoth(before, after).filter(((old, now)) => old.name != now.name)
      .forall(((old, now)) => and {
        now == { ...old, name: now.name },
        after == { ...before,
          branches: before.branches.exclude(Set(old)).union(Set(now)) },
      })

  // A base never goes down.
  //
  // This follows from `aBaseMovesOnlyToTheTip`, with `aBaseIsWithinTheTrunk`
  // and `theTrunkGrowsAtItsEnd`.
  pure def aBaseNeverGoesDown(before: Thread, after: Thread): bool =
    branchesInBoth(before, after).forall(((old, now)) => old.base <= now.base)

  // A base moves only to the trunk's tip, and only when the branch's stack is
  // left with no open segment, as Fold and Land leave it.
  pure def aBaseMovesOnlyToTheTip(before: Thread, after: Thread): bool =
    branchesInBoth(before, after).forall(((old, now)) => or {
      now.base == old.base,
      now.base == tip(after.trunk) and not(hasOpenSegment(now.stack)),
    })

  // One operation changes at most one branch.
  //
  // A branch that changed, came or went is not there, just as it is, both
  // before and after. The thread's branches and its deleted ones are looked at
  // apart, so a branch that went from the one to the other counts too.
  pure def anOperationChangesAtMostOneBranch(before: Thread,
      after: Thread): bool = {
    pure val deletedBefore = asSet(before.deletedBranches)
    pure val deletedAfter = asSet(after.deletedBranches)
    idsOf(Set(
      before.branches.exclude(after.branches),
      after.branches.exclude(before.branches),
      deletedBefore.exclude(deletedAfter),
      deletedAfter.exclude(deletedBefore),
    ).flatten()).size() <= 1
  }

  // While a branch's base stays, its view only grows, at its end.
  //
  // `aBaseMovesOnlyToTheTip` says when a base may move. Segments that others
  // landed come into the view only then.
  pure def aViewGrowsAtItsEndWhileTheBaseStays(before: Thread,
      after: Thread): bool =
    branchesInBoth(before, after).filter(((old, now)) => old.base == now.base)
      .forall(((old, now)) => idsInOrder(turnsOf(view(after.trunk, now)))
        .beginsWith(idsInOrder(turnsOf(view(before.trunk, old)))))
}
