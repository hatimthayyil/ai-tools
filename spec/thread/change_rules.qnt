// The rules about change: what one act may do to the sessions and the thread.
//
// Each compares what they were before an act with what they are after it. What
// every act keeps is kept for good.
//
// Those about deleted branches are in `deleted_change_rules.qnt`, and those
// about sidethreads in `sidethread_change_rules.qnt`.
module change_rules {
  import turn.Turn from "./turn"
  import turn.lastTurnOf from "./turn"
  import segment.Ended from "./segment"
  import trunk.segmentsOfTrunk from "./trunk"
  import trunk.tip from "./trunk"
  import branch.Branch from "./branch"
  import branch.hasOpenSegment from "./branch"
  import branch.view from "./branch"
  import number.turnsOf from "./number"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import list.beginsWith from "./list"
  import thread_segments.branchesOf from "./thread_segments"
  import thread_segments.notDeletedOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import thread_segments.turnsOutside from "./thread_segments"
  import id_rules.allIdsOf from "./id_rules"
  import rule_helpers.idsInOrder from "./rule_helpers"
  import rule_helpers.idsOf from "./rule_helpers"

  // No id is lost: every id that was there is still there. So an id is never
  // free to be used again.
  pure def noIdIsLost(before: SessionsAndThread,
      after: SessionsAndThread): bool =
    allIdsOf(before).subseteq(allIdsOf(after))

  // Whether some turns only grew, at the end: the last turn may have more items
  // at its end, and more turns may follow it.
  pure def grewAtTheEnd(before: List[Turn], after: List[Turn]): bool =
    before == List() or {
      pure val last = before.length() - 1
      and {
        before.length() <= after.length(),
        after.slice(0, last) == before.slice(0, last),
        after[last].id == before[last].id,
        after[last].items.beginsWith(before[last].items),
      }
    }

  // A session keeps its harness and its name.
  pure def aSessionKeepsItsHarnessAndName(before: SessionsAndThread,
      after: SessionsAndThread): bool =
    before.sessions.forall(old => after.sessions.exists(now => and {
      now.id == old.id,
      now.harness == old.harness,
      now.name == old.name,
    }))

  // A session's turns only grow, at the end.
  pure def aSessionGrowsAtItsEnd(before: SessionsAndThread,
      after: SessionsAndThread): bool =
    before.sessions.forall(old => after.sessions.exists(now =>
      now.id == old.id and grewAtTheEnd(old.turns, now.turns)))

  // A new segment holds the turns of its session that were in no segment
  // before, and the last of them holds one item.
  //
  // The session is taken as it is after the act. Which of these turns the act
  // added cannot be seen here, since others may have waited to come in. The
  // tests in `segment_acts_test.qnt` show that it adds one, at the end.
  pure def aNewSegmentHoldsWhatNoSegmentHeld(before: SessionsAndThread,
      after: SessionsAndThread): bool =
    asSet(segmentsOf(after.thread))
      .filter(segment =>
        not(idsOf(asSet(segmentsOf(before.thread))).contains(segment.id)))
      .forall(segment => after.sessions.exists(session => and {
        session.id == segment.sessionId,
        segment.turns == session.turnsOutside(before.thread),
        segment.turns.length() > 0,
        lastTurnOf(segment.turns).items.length() == 1,
      }))

  // A segment's turns only grow, at the end.
  pure def aSegmentGrowsAtItsEnd(before: Thread, after: Thread): bool =
    asSet(segmentsOf(before)).forall(old =>
      asSet(segmentsOf(after)).exists(now =>
        now.id == old.id and grewAtTheEnd(old.turns, now.turns)))

  // An ended segment never changes, and never opens again.
  pure def anEndedSegmentNeverChanges(before: Thread, after: Thread): bool =
    asSet(segmentsOf(before)).filter(segment => segment.state == Ended)
      .subseteq(asSet(segmentsOf(after)))

  // The trunk only grows, at its end.
  pure def theTrunkGrowsAtItsEnd(before: Thread, after: Thread): bool =
    after.trunk.beginsWith(before.trunk)

  // What the trunk gains is the whole stack of one branch, in its order, each
  // segment with the branch's id.
  //
  // `theTrunkGrowsAtItsEnd` and `aTrunkTurnKeepsItsNumber` follow from this.
  // They are kept because people rely on them: what has landed stays, under the
  // same number.
  pure def theTrunkGainsAWholeStack(before: Thread, after: Thread): bool =
    after.trunk == before.trunk or before.branches.keys().exists(name => {
      pure val branch = before.branches.get(name)
      after.trunk == before.trunk.concat(branch.stack.foldl(List(),
        (landed, segment) =>
          landed.append({ segment: segment, branchId: branch.id })))
    })

  // Each branch that was there before and is still there, as it was and as it
  // is now.
  pure def branchesInBoth(before: Thread,
      after: Thread): Set[(Branch, Branch)] =
    tuples(branchesOf(before), branchesOf(after))
      .filter(((old, now)) => old.id == now.id)

  // A stack only grows, at its end, or it is emptied and all its segments go to
  // the end of the trunk.
  pure def aStackKeepsItsOrder(before: Thread, after: Thread): bool =
    branchesInBoth(before, after).forall(((old, now)) => or {
      idsInOrder(now.stack).beginsWith(idsInOrder(old.stack)),
      now.stack == List() and segmentsOfTrunk(after.trunk)
        == segmentsOfTrunk(before.trunk).concat(old.stack),
    })

  // A new branch is one of the thread's branches, with the trunk's tip as its
  // base and an empty stack.
  pure def aNewBranchStartsAtTheTip(before: Thread, after: Thread): bool =
    branchesOf(after)
      .filter(branch => not(idsOf(branchesOf(before)).contains(branch.id)))
      .forall(branch => and {
        notDeletedOf(after).contains(branch),
        branch.base == tip(after.trunk),
        branch.stack == List(),
      })

  // Each of a thread's branches stays one of them, under the same name, or
  // becomes one of its deleted branches, with the name it had.
  pure def aBranchKeepsItsName(before: Thread, after: Thread): bool =
    before.branches.keys().forall(name => {
      pure val id = before.branches.get(name).id
      or {
        after.branches.keys().contains(name)
          and after.branches.get(name).id == id,
        asSet(after.deletedBranches).exists(((had, branch)) =>
          had == name and branch.id == id),
      }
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

  // A thread's branches, each with its name.
  pure def namedBranchesOf(thread: Thread): Set[(str, Branch)] =
    thread.branches.keys().map(name => (name, thread.branches.get(name)))

  // One act changes at most one branch.
  //
  // A branch that changed, came or went is not there, just as it is, both
  // before and after. The thread's branches and its deleted ones are looked at
  // apart, so a branch that went from the one to the other counts too.
  pure def anActChangesAtMostOneBranch(before: Thread, after: Thread): bool = {
    pure val deletedBefore = asSet(before.deletedBranches)
    pure val deletedAfter = asSet(after.deletedBranches)
    Set(
      namedBranchesOf(before).exclude(namedBranchesOf(after)),
      namedBranchesOf(after).exclude(namedBranchesOf(before)),
      deletedBefore.exclude(deletedAfter),
      deletedAfter.exclude(deletedBefore),
    ).flatten().map(((_, branch)) => branch.id).size() <= 1
  }

  // A turn on the trunk keeps its number.
  //
  // So the trunk's turns begin with the ones that were there, in their order.
  pure def aTrunkTurnKeepsItsNumber(before: Thread, after: Thread): bool =
    idsInOrder(turnsOf(segmentsOfTrunk(after.trunk)))
      .beginsWith(idsInOrder(turnsOf(segmentsOfTrunk(before.trunk))))

  // While a branch's base stays, the turns in its view keep their numbers.
  //
  // So the view's turns begin with the ones that were there, in their order.
  // `aBaseMovesOnlyToTheTip` says when a base may move.
  pure def aViewKeepsItsNumbersWhileTheBaseStays(before: Thread,
      after: Thread): bool =
    branchesInBoth(before, after).filter(((old, now)) => old.base == now.base)
      .forall(((old, now)) => idsInOrder(turnsOf(view(after.trunk, now)))
        .beginsWith(idsInOrder(turnsOf(view(before.trunk, old)))))
}
