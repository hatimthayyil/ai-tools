// The machine at a small size, and the cases that a run of it should reach: how
// the harness and the thread can stand to each other, and where things can be.
//
// The cases that show only in what one operation does are in
// `machine_changes.qnt`, and so is each operation by itself.
module machine_small {
  import turn.Id from "./turn"
  import turn.Open from "./turn"
  import turn.hasOpenTurn from "./turn"
  import session.Session from "./session"
  import session.sessionById from "./session"
  import harness_operations.isInATurn from "./harness_operations"
  import segment.Segment from "./segment"
  import trunk.segmentsOfTrunk from "./trunk"
  import trunk.tip from "./trunk"
  import branch.Branch from "./branch"
  import branch.hasOpenSegment from "./branch"
  import branch.view from "./branch"
  import sidethread.Link from "./sidethread"
  import sidethread.Sidethread from "./sidethread"
  import number.numberOnBranch from "./number"
  import number.numberOnTrunk from "./number"
  import number.ownTurnsOf from "./number"
  import number.turnsOnTrunk from "./number"
  import list.asSet from "./list"
  import list.lastOf from "./list"
  import thread_segments.asSyncWouldMakeIt from "./thread_segments"
  import thread_segments.isAllIn from "./thread_segments"
  import thread_segments.isNamedIn from "./thread_segments"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import machine(MOST_BRANCHES = 2, MOST_SESSIONS = 3) as small
    from "./machine"

  // What was there earlier in the run. It is no part of the model: the machine
  // does not know of it, and no operation reads it.

  // Every branch that was among the deleted ones before the last operation or
  // earlier, as it was there. A restored branch does not look restored.
  var everDeleted: Set[Branch]

  // Every session that a segment with no turns named, before the last operation
  // or earlier.
  var everSilent: Set[Id]

  // Those of them that no segment named afterwards: they were folded away.
  var everFoldedAway: Set[Id]

  val thread = small::thread
  val sessions = small::sessions
  val segments: Set[Segment] = asSet(segmentsOf(thread))

  action init: bool = all {
    small::init,
    everDeleted' = Set(),
    everSilent' = Set(),
    everFoldedAway' = Set(),
  }

  action step: bool = all {
    everDeleted' = everDeleted.union(asSet(thread.deletedBranches)),
    everSilent' = everSilent.union(
      segments.filter(segment => segment.turns.length() == 0)
        .map(segment => segment.sessionId)),
    everFoldedAway' = everFoldedAway.union(
      everSilent.filter(id => not(id.isNamedIn(thread)))),
    small::step,
  }

  def session(id: Id): Session = sessions.sessionById(id)

  // The session of the last segment of a branch's stack.
  def lastSessionOf(branch: Branch): Session =
    session(lastOf(branch.stack).sessionId)

  // The open segments of the stacks.
  val openOnStacks: Set[Segment] =
    thread.branches.filter(branch => hasOpenSegment(branch.stack))
      .map(branch => lastOf(branch.stack))

  // Before a session speaks.

  observation aSessionIsAttachedAndSilent = openOnStacks.exists(open =>
    session(open.sessionId).turns.length() == 0)

  // It said something later, when no segment had it.
  observation aSessionFoldedAwayHasSpoken = everFoldedAway.exists(id =>
    not(id.isNamedIn(thread)) and session(id).turns.length() > 0)

  observation aSessionFoldedAwayIsASubagents = everFoldedAway.exists(id =>
    thread.sidethreads.exists(sidethread =>
      sidethread.segment.sessionId == id))

  observation aSessionFoldedAwayHasComeBack = everFoldedAway.exists(id =>
    segments.exists(segment =>
      segment.sessionId == id and segment.turns.length() > 0))

  // While a fold waits.

  // The turn has ended, and the thread has not seen it yet.
  observation aFoldWaitsForASync = openOnStacks.exists(open => and {
    open != open.asSyncWouldMakeIt(sessions, thread),
    not(isInATurn(session(open.sessionId))),
  })

  // The thread has seen all, and the turn is open.
  observation aFoldWaitsForATurnsEnd = openOnStacks.exists(open => and {
    open == open.asSyncWouldMakeIt(sessions, thread),
    hasOpenTurn(open.turns),
  })

  observation aCopyIsBehindBySeveralItems = openOnStacks.exists(open =>
    asSet(open.turns).exists(copy =>
      asSet(session(open.sessionId).turns).exists(turn => and {
        turn.id == copy.id,
        turn.items.length() >= copy.items.length() + 2,
      })))

  // After a fold.

  // The last session of a stack has said something more. Until it opens again,
  // the branch cannot land, and no newer session is let in.
  observation aFoldedSessionHasATurnOutside = thread.branches.exists(branch =>
    and {
      branch.stack.length() > 0,
      not(hasOpenSegment(branch.stack)),
      not(lastSessionOf(branch).isAllIn(thread)),
    })

  // Whether this branch was deleted before, and so restored.
  def wasRestored(branch: Branch): bool =
    everDeleted.exists(old => old.id == branch.id)

  observation aSessionWentOnAfterAFold = thread.branches.exists(branch => and {
    not(wasRestored(branch)),
    branch.stack.indices().exists(i => and {
      i > 0,
      branch.stack[i].turns.length() > 0,
      branch.stack[i].sessionId == branch.stack[i - 1].sessionId,
    }),
  })

  observation aStackHasThreeSegments = thread.branches.exists(branch =>
    branch.stack.length() > 2)

  // The session went on after a fold or a restore, and then its branch landed.
  observation aSessionLandedInSeveralSegments =
    thread.trunk.indices().exists(i => i > 0 and
      thread.trunk[i].segment.sessionId
        == thread.trunk[i - 1].segment.sessionId)

  // When a newer session is on the branch.

  // The newer one has spoken, so a fold does not take it away.
  observation aSessionOfAnotherHarnessCameNext =
    thread.branches.exists(branch => branch.stack.indices().exists(i => and {
      i > 0,
      branch.stack[i].turns.length() > 0,
      session(branch.stack[i].sessionId).harness
        != session(branch.stack[i - 1].sessionId).harness,
    }))

  // Whether two segments that follow each other in a stack are of two sessions,
  // of which the older has a turn outside the thread, and the newer one's
  // segment holds turns, or none.
  def theOlderHasATurnOutside(branch: Branch, theNewerSpoke: bool): bool =
    branch.stack.indices().exists(i => and {
      i > 0,
      branch.stack[i].sessionId != branch.stack[i - 1].sessionId,
      (branch.stack[i].turns.length() > 0) == theNewerSpoke,
      not(session(branch.stack[i - 1].sessionId).isAllIn(thread)),
    })

  observation theOlderSpeaksWhileTheNewerIsSilent =
    thread.branches.exists(branch => theOlderHasATurnOutside(branch, false))

  // What the older one said after the newer was let in is in no segment.
  observation theOlderSpokeAndTheNewerTookTheBranch =
    thread.branches.exists(branch => theOlderHasATurnOutside(branch, true))

  observation aLandedSessionHasSpokenAgain =
    asSet(segmentsOfTrunk(thread.trunk)).exists(landed =>
      not(session(landed.sessionId).isAllIn(thread)))

  // While a branch is deleted, and after it is restored.

  observation aSessionSpeaksWhileItsBranchIsDeleted =
    asSet(thread.deletedBranches).exists(branch =>
      branch.stack.length() > 0 and not(lastSessionOf(branch).isAllIn(thread)))

  observation aSessionWentOnAfterARestore = everDeleted.exists(old =>
    thread.branches.exists(branch => and {
      branch.id == old.id,
      old.stack.length() > 0,
      branch.stack.length() > old.stack.length(),
      branch.stack[old.stack.length()].sessionId == lastOf(old.stack).sessionId,
      branch.stack[old.stack.length()].turns.length() > 0,
    }))

  // A branch had segments when it was deleted, and has none now that it is
  // restored. Only Land takes a segment with turns off a stack.
  observation aRestoredBranchHasLanded = everDeleted.exists(old =>
    old.stack.length() > 0 and thread.branches.exists(branch =>
      branch.id == old.id and branch.stack.length() == 0))

  observation twoBranchesHaveOneName = thread.branches.exists(branch =>
    asSet(thread.deletedBranches).union(thread.branches).exists(other =>
      other.id != branch.id and other.name == branch.name))

  // On the trunk.

  // A branch's base is behind the tip. Landing sets a branch's own base to the
  // tip, so it is another branch that has landed.
  observation anotherBranchHasLanded = thread.branches.exists(branch =>
    branch.base < tip(thread.trunk))

  observation theTrunkHasSegmentsOfTwoBranches =
    asSet(thread.trunk).map(landed => landed.branchId).size() > 1

  observation aLandedTurnHasTwoNumbers = thread.branches.exists(branch =>
    asSet(ownTurnsOf(thread.trunk, branch)).exists(turn => and {
      asSet(turnsOnTrunk(thread.trunk)).contains(turn),
      numberOnTrunk(thread.trunk, turn.id)
        != numberOnBranch(thread.trunk, branch, turn.id),
    }))

  // In a branch's view, a segment that another branch landed comes before an
  // older one of the branch's own. The older one has the smaller id. Had the
  // branch landed the newer one itself, the older would have landed with it.
  observation aNewerLandedSegmentComesFirst =
    thread.branches.exists(branch => {
      val seen = view(thread.trunk, branch)
      seen.indices().exists(i => seen.indices().exists(j =>
        i < branch.base and branch.base <= j and seen[i].id > seen[j].id))
    })

  // Of sidethreads.

  // The id in a sidethread's link of the item that is not in the sidethread.
  pure def outsideIdOf(sidethread: Sidethread, link: Link): Id =
    if (itemIdsOfSegment(sidethread.segment).contains(link._1)) link._2
    else link._1

  // The segment that has the item a sidethread was sent from. The first link of
  // a sidethread is the one it started with, to its sender.
  def senderSegmentOf(sidethread: Sidethread): Segment = {
    val senderId = outsideIdOf(sidethread, sidethread.links[0])
    segments.filter(segment => itemIdsOfSegment(segment).contains(senderId))
      .getOnlyElement()
  }

  observation aSidethreadWasSentFromAnother =
    thread.sidethreads.exists(sent => thread.sidethreads.exists(other =>
      senderSegmentOf(sent) == other.segment))

  observation aSubagentIsOfAnotherHarness =
    thread.sidethreads.exists(sidethread =>
      session(sidethread.segment.sessionId).harness
        != session(senderSegmentOf(sidethread).sessionId).harness)

  observation aSubagentIsWorkingAfterItsSenderFolded =
    thread.sidethreads.exists(sidethread => and {
      senderSegmentOf(sidethread).state != Open,
      isInATurn(session(sidethread.segment.sessionId)),
    })

  // A sidethread has a second link, to an item of its sender's session that
  // came into the thread after the sender's segment had ended: a report.
  observation aReportWasLinkedAfterTheFold =
    thread.sidethreads.exists(sidethread =>
      sidethread.links.indices().exists(i => i > 0 and {
        val sender = senderSegmentOf(sidethread)
        segments.exists(segment => and {
          segment.id > sender.id,
          segment.sessionId == sender.sessionId,
          itemIdsOfSegment(segment)
            .contains(outsideIdOf(sidethread, sidethread.links[i])),
        })
      }))

  // Whether some link has its outside item in one of these segments.
  def aLinkReaches(some: List[Segment]): bool =
    thread.sidethreads.exists(sidethread =>
      asSet(sidethread.links).exists(link => asSet(some).exists(segment =>
        itemIdsOfSegment(segment).contains(outsideIdOf(sidethread, link)))))

  observation aLinkReachesTheTrunk = aLinkReaches(segmentsOfTrunk(thread.trunk))
  observation aLinkReachesADeletedBranch =
    asSet(thread.deletedBranches).exists(branch => aLinkReaches(branch.stack))
}
