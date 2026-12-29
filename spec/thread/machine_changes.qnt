// Each operation by itself, and the cases that show only in what one operation
// does. A rule about change says little if its case never comes.
//
// `quint run` counts the runs that reach each observation here. It checks the
// rules of `machine_rules` too.
module machine_changes {
  import turn.Ended from "./turn"
  import turn.Open from "./turn"
  import turn.hasOpenTurn from "./turn"
  import session.Session from "./session"
  import session.sessionById from "./session"
  import segment.Segment from "./segment"
  import trunk.tip from "./trunk"
  import branch.Branch from "./branch"
  import branch.hasOpenSegment from "./branch"
  import branch.view from "./branch"
  import sidethread.Sidethread from "./sidethread"
  import sidethread.idsOfLink from "./sidethread"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import list.asSet from "./list"
  import list.lastOf from "./list"
  import thread_segments.branchesOf from "./thread_segments"
  import thread_segments.isAllIn from "./thread_segments"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import thread_segments.openSegmentsOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import change_rules.branchesInBoth from "./change_rules"
  import sidethread_change_rules.newSidethreads
    from "./sidethread_change_rules"
  import rule_helpers.idsOf from "./rule_helpers"
  import rule_helpers.turnsOfSessions from "./rule_helpers"
  // The machine, with `now` and with what was there `before` the last
  // operation.
  import machine_rules.* from "./machine_rules"

  // One for each operation but New thread, which every run begins with.

  observation aSessionHasBegun = before.exists(old =>
    now.sessions.size() > old.sessions.size())

  observation aTurnHasBegun = before.exists(old =>
    turnsOfSessions(now.sessions).size() > turnsOfSessions(old.sessions).size())

  observation anItemWasAdded = before.exists(old =>
    turnsOfSessions(now.sessions).exists(turn =>
      turnsOfSessions(old.sessions).exists(was =>
        was.id == turn.id and was.items != turn.items)))

  observation aTurnHasEnded = before.exists(old =>
    turnsOfSessions(now.sessions).exists(turn =>
      turnsOfSessions(old.sessions).exists(was =>
        was.id == turn.id and was.state == Open and turn.state == Ended)))

  observation aBranchHasStarted = before.exists(old =>
    branchesOf(now.thread).size() > branchesOf(old.thread).size())

  // Whether this holds of some branch, as it was before the last operation and
  // as it is now.
  def someBranch(holds: (Branch, Branch) => bool): bool =
    before.exists(old => branchesInBoth(old.thread, now.thread)
      .exists(((was, is)) => holds(was, is)))

  observation aBranchWasRenamed = someBranch((was, is) => was.name != is.name)

  observation aSegmentHasOpened = someBranch((was, is) =>
    is.stack.length() > was.stack.length())

  // Whether this holds of some segment that was open before the last operation,
  // as it was then and as it is now.
  def someOpenSegment(holds: (Segment, Segment) => bool): bool =
    before.exists(old => tuples(openSegmentsOf(old.thread),
        asSet(segmentsOf(now.thread)))
      .exists(((was, is)) => was.id == is.id and holds(was, is)))

  observation aSyncTookSomethingIn = someOpenSegment((was, is) =>
    was.turns != is.turns)

  // The branches that the last operation deleted, as they were before it.
  def newlyDeleted(old: SessionsAndThread): Set[Branch] =
    old.thread.branches.filter(branch =>
      idsOf(asSet(now.thread.deletedBranches)).contains(branch.id))

  // The deleted branches that the last operation restored.
  def newlyRestored(old: SessionsAndThread): Set[Branch] =
    asSet(old.thread.deletedBranches).filter(branch =>
      idsOf(now.thread.branches).contains(branch.id))

  observation aSegmentWasFolded = before.exists(old =>
    newlyDeleted(old) == Set() and old.thread.branches.exists(branch =>
      hasOpenSegment(branch.stack) and asSet(segmentsOf(now.thread))
        .exists(is => is.id == lastOf(branch.stack).id and is.state == Ended)))

  observation aStackHasLanded = before.exists(old =>
    tip(now.thread.trunk) > tip(old.thread.trunk))

  observation aBranchWasDeleted = before.exists(old =>
    newlyDeleted(old) != Set())

  observation aBranchWasRestored = before.exists(old =>
    newlyRestored(old) != Set())

  // The sidethreads that the last operation started.
  def newlyStarted(old: SessionsAndThread): Set[Sidethread] =
    newSidethreads(old.thread, now.thread)

  observation aSidethreadHasStarted = before.exists(old =>
    newlyStarted(old) != Set())

  observation aLinkWasAdded = before.exists(old =>
    old.thread.sidethreads.exists(was => now.thread.sidethreads.exists(is =>
      is.id == was.id and is.links.length() > was.links.length())))

  // What a segment takes in, and how it ends.

  // The segment of a session that was attached silent has its first turn.
  observation aSilentSegmentTookInATurn = someOpenSegment((was, is) =>
    was.turns.length() == 0 and is.turns.length() > 0)

  // One sync took in the end of a turn and a later turn.
  observation aSyncTookInTheNextTurnToo = someOpenSegment((was, is) => and {
    hasOpenTurn(was.turns),
    is.turns.length() > was.turns.length(),
  })

  // The harness ended a turn that was open in a branch's segment. Until then
  // the branch could not fold.
  observation aTurnEndedThatAFoldWaitedFor = before.exists(old =>
    old.thread.branches.exists(branch => and {
      hasOpenSegment(branch.stack),
      asSet(lastOf(branch.stack).turns).exists(copy => copy.state == Open
        and turnsOfSessions(old.sessions).exists(turn =>
          turn.id == copy.id and turn.state == Open)
        and turnsOfSessions(now.sessions).exists(turn =>
          turn.id == copy.id and turn.state == Ended)),
    }))

  // Fold or Delete took a segment away, because it held no turn.
  observation aSegmentWasTakenAway = someBranch((was, is) => and {
    hasOpenSegment(was.stack),
    lastOf(was.stack).turns.length() == 0,
    is.stack.length() < was.stack.length(),
  })

  // Such a segment was of a newer session, and the older one had said something
  // since. The older one can go on now, and nothing is lost.
  observation aSilentNewerSessionWasFoldedAway = someBranch((was, is) => and {
    was.stack.length() > 1,
    lastOf(was.stack).turns.length() == 0,
    is.stack.length() == was.stack.length() - 1,
    is.stack.length() > 0 and {
      val older = lastOf(is.stack).sessionId
      and {
        older != lastOf(was.stack).sessionId,
        not(sessionById(now.sessions, older).isAllIn(now.thread)),
      }
    },
  })

  // Where a segment opens.

  observation aSegmentOpenedOnAnEmptyStack = someBranch((was, is) =>
    was.stack.length() == 0 and is.stack.length() > 0)

  observation aSegmentOpenedAfterALand = someBranch((was, is) => and {
    was.stack.length() == 0,
    is.stack.length() > 0,
    asSet(now.thread.trunk).exists(landed => landed.branchId == is.id),
  })

  // The session had said something before it came into the thread.
  observation aSessionCameWithTurns = someBranch((was, is) => and {
    is.stack.length() > was.stack.length(),
    lastOf(is.stack).turns.length() > 0,
    was.stack.length() == 0
      or lastOf(was.stack).sessionId != lastOf(is.stack).sessionId,
  })

  observation aNewerSessionWasLetIn = someBranch((was, is) => and {
    was.stack.length() > 0,
    is.stack.length() > was.stack.length(),
    lastOf(was.stack).sessionId != lastOf(is.stack).sessionId,
  })

  // The session had said nothing since the fold.
  observation aSessionWentOnWithNothingNew = someBranch((was, is) => and {
    was.stack.length() > 0,
    is.stack.length() > was.stack.length(),
    lastOf(was.stack).sessionId == lastOf(is.stack).sessionId,
    lastOf(is.stack).turns.length() == 0,
  })

  // How a stack lands.

  // An older session of the stack had said something after the newer one was
  // let in. No segment has it, and the stack lands without it.
  observation aStackLandedWithoutAllOfAnOlderSession = before.exists(old =>
    tip(now.thread.trunk) > tip(old.thread.trunk)
      and asSet(now.thread.trunk.slice(tip(old.thread.trunk),
        tip(now.thread.trunk))).exists(landed =>
          not(sessionById(now.sessions, landed.segment.sessionId)
            .isAllIn(now.thread))))

  // Only then does it matter in which order they land.
  observation severalSegmentsLandedTogether = before.exists(old =>
    tip(now.thread.trunk) >= tip(old.thread.trunk) + 2)

  // An empty stack landed or folded: only the base moved.
  observation aBaseMovedUnderAnEmptyStack = someBranch((was, is) => and {
    was.stack.length() == 0,
    is.stack.length() == 0,
    is.base > was.base,
  })

  // The trunk grew while a branch with something in its view kept its base.
  observation theTrunkGrewPastAView = before.exists(old => and {
    tip(now.thread.trunk) > tip(old.thread.trunk),
    branchesInBoth(old.thread, now.thread).exists(((was, is)) =>
      was.base == is.base and view(old.thread.trunk, was) != List()),
  })

  // How a branch is deleted and restored.

  observation anOpenSegmentWasDeleted = before.exists(old =>
    newlyDeleted(old).exists(branch => hasOpenSegment(branch.stack)))

  // The last session of the branch had a turn that no segment had.
  observation aBranchWasDeletedWithATurnOutside = before.exists(old =>
    newlyDeleted(old).exists(branch => and {
      branch.stack.length() > 0,
      not(hasOpenSegment(branch.stack)),
      not(sessionById(old.sessions, lastOf(branch.stack).sessionId)
        .isAllIn(old.thread)),
    }))

  // Only then does it matter that Delete and Restore leave the base.
  observation aBranchBehindTheTipWasDeleted = before.exists(old =>
    newlyDeleted(old).exists(branch => branch.base < tip(old.thread.trunk)))

  observation aBranchBehindTheTipWasRestored = before.exists(old =>
    newlyRestored(old).exists(branch => branch.base < tip(old.thread.trunk)))

  // A branch was restored that was not the last one deleted.
  observation anEarlierDeletedBranchWasRestored = before.exists(old =>
    newlyRestored(old).exists(branch =>
      lastOf(old.thread.deletedBranches).id != branch.id))

  observation aLandedBranchWasRestored = before.exists(old =>
    newlyRestored(old).exists(branch =>
      asSet(old.thread.trunk).exists(landed => landed.branchId == branch.id)))

  // How a sidethread starts, and goes on.

  // Whether this holds of the segment that has the item a new sidethread was
  // sent from, as it was before the last operation.
  def someSender(holds: (Segment) => bool): bool = before.exists(old =>
    newlyStarted(old).exists(sidethread =>
      asSet(segmentsOf(old.thread)).exists(segment => holds(segment)
        and itemIdsOfSegment(segment)
          .intersect(idsOfLink(sidethread.links[0])) != Set())))

  observation aSidethreadStartedFromAnOpenSegment = someSender(sender =>
    sender.state == Open)

  // The thread learned of the subagent after its sender's segment had ended.
  observation aSidethreadStartedFromAnEndedSegment = someSender(sender =>
    sender.state == Ended)

  observation aSidethreadCameWithSeveralTurns = before.exists(old =>
    newlyStarted(old).exists(sidethread =>
      sidethread.segment.turns.length() > 1))

  observation aSidethreadGrew = before.exists(old =>
    old.thread.sidethreads.exists(was => now.thread.sidethreads.exists(is =>
      is.id == was.id and is.segment.turns != was.segment.turns)))
}
