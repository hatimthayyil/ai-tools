// The machine at a small size, and what a run of it should reach.
module machine_small {
  import turn.Id from "./turn"
  import turn.lastTurnOf from "./turn"
  import session.Session from "./session"
  import segment.Ended from "./segment"
  import segment.Segment from "./segment"
  import trunk.segmentsOfTrunk from "./trunk"
  import trunk.tip from "./trunk"
  import branch.Branch from "./branch"
  import branch.Stack from "./branch"
  import branch.view from "./branch"
  import sidethread.Link from "./sidethread"
  import sidethread.Sidethread from "./sidethread"
  import number.turnsOf from "./number"
  import list.asSet from "./list"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import machine(BRANCH_NAMES = Set("a", "b")) as small from "./machine"

  // Every branch that was among the deleted ones before the last act or
  // earlier, as it was there. It is no part of the model: the machine does not
  // know of it. It is here because a restored branch does not look restored.
  var everDeleted: Set[Branch]

  // Every session whose last turn was in a deleted branch before the last act
  // or earlier, as it was then. It is no part of the model either. It is here
  // because a branch does not say when it was deleted.
  var everLastInDeleted: Set[Session]

  action init: bool = all {
    small::init,
    everDeleted' = Set(),
    everLastInDeleted' = Set(),
  }

  action step: bool = all {
    everDeleted' = everDeleted.union(
      asSet(small::thread.deletedBranches).map(named => named._2)),
    everLastInDeleted' = everLastInDeleted.union(
      small::sessions.filter(session =>
        asSet(small::thread.deletedBranches).exists(((_, branch)) =>
          asSet(turnsOf(branch.stack)).contains(lastTurnOf(session.turns))))),
    small::step,
  }

  // What the observations look through.
  val thread = small::thread
  val sessions = small::sessions
  val names = thread.branches.keys()
  def stackNamed(name: str): Stack = thread.branches.get(name).stack

  // Whether the branch of this name was deleted before, and so restored.
  def wasRestored(name: str): bool =
    everDeleted.exists(branch => branch.id == thread.branches.get(name).id)

  // One for each act but New thread, which every run begins with. Each is a
  // state that only its act can lead to.
  observation aBranchHasStarted = names.size() > 0
  observation aSegmentHasOpened = sessions.size() > 0
  // Open a segment adds a turn to a session too, but not to a segment that is
  // there. The turns that waited to come in have lower ids than the segment,
  // and do not count.
  observation aTurnWasAdded = asSet(segmentsOf(thread)).exists(segment =>
    segment.turns.select(turn => turn.id > segment.id).length() > 1)
  observation anItemWasAdded = sessions.exists(s =>
    s.turns.select(turn => turn.items.length() > 1).length() > 0)
  // Delete ends a segment too, so a restored branch does not count here.
  observation anOpenSegmentWasFolded = names.exists(name => and {
    stackNamed(name).select(segment => segment.state == Ended).length() > 0,
    not(wasRestored(name)),
  })
  observation aSegmentHasLanded = tip(thread.trunk) > 0
  observation aBranchWasDeleted = thread.deletedBranches.length() > 0
  observation aBranchWasRestored = names.exists(name => wasRestored(name))
  observation aSidethreadHasStarted = thread.sidethreads.size() > 0
  observation aLinkWasAdded = thread.sidethreads.exists(sidethread =>
    sidethread.links.length() > 1)

  // A branch's base is behind the tip. Landing sets a branch's own base to the
  // tip, so it is another branch that has landed.
  observation anotherBranchHasLanded = names.exists(name =>
    thread.branches.get(name).base < tip(thread.trunk))

  // Two branches have landed segments.
  observation theTrunkHasSegmentsOfTwoBranches =
    asSet(thread.trunk).map(landed => landed.branchId).size() > 1

  // The first turns of the segments that begin with an older turn than
  // themselves. Such a turn waited: its session had it, and no segment did.
  val turnsThatWaited = asSet(segmentsOf(thread))
    .filter(segment => segment.turns[0].id < segment.id)
    .map(segment => segment.turns[0])
  val firstTurnsOfSessions = sessions.map(session => session.turns[0])

  // A session had turns before it came into the thread.
  observation aSessionCameWithTurns =
    turnsThatWaited.intersect(firstTurnsOfSessions) != Set()

  // A session had turns that waited when it went on.
  observation aSessionWentOnWithTurnsThatWaited =
    turnsThatWaited.exclude(firstTurnsOfSessions) != Set()

  // In a branch's view, a segment that another branch landed comes before an
  // older one of the branch's own. The older one has the smaller id. Had the
  // branch landed the newer one itself, the older would have landed with it.
  observation aNewerLandedSegmentComesFirst = names.exists(name => {
    val branch = thread.branches.get(name)
    val seen = view(thread.trunk, branch)
    seen.indices().exists(i => seen.indices().exists(j =>
      i < branch.base and branch.base <= j and seen[i].id > seen[j].id))
  })

  // A branch had segments when it was deleted, and has none now that it is
  // restored. Only Land takes segments off a stack.
  observation aRestoredBranchHasLanded = everDeleted.exists(old =>
    old.stack != List() and names.exists(name =>
      thread.branches.get(name).id == old.id and stackNamed(name) == List()))

  // There are more segments than sessions, so some session has two.
  observation aSessionHasTwoSegments =
    segmentsOf(thread).length() > sessions.size()

  // The ids of the sessions that the segments of a stack name.
  pure def sessionIdsIn(stack: Stack): Set[Id] =
    asSet(stack).map(segment => segment.sessionId)

  // A stack has two segments of one session. Its branch was never deleted, so
  // the session went on after a fold.
  observation aSessionWentOnAfterAFold = names.exists(name => and {
    stackNamed(name).length() > sessionIdsIn(stackNamed(name)).size(),
    not(wasRestored(name)),
  })

  // A session's last turn was in a deleted branch. It has more turns now. Only
  // on that branch can it go on, so the branch was restored.
  observation aSessionWentOnAfterARestore = everLastInDeleted.exists(old =>
    sessions.exists(session => session.id == old.id
      and session.turns.length() > old.turns.length()))

  // The id in a sidethread's link of the item that is not in the sidethread.
  pure def outsideIdOf(sidethread: Sidethread, link: Link): Id =
    if (itemIdsOfSegment(sidethread.segment).contains(link._1)) link._2
    else link._1

  // The first link of a sidethread is the one it started with, to its sender.
  observation aSidethreadWasSentFromAnother =
    thread.sidethreads.exists(sent => thread.sidethreads.exists(other =>
      itemIdsOfSegment(other.segment)
        .contains(outsideIdOf(sent, sent.links[0]))))

  // Whether some link has its outside item in one of these segments.
  def aLinkReaches(segments: List[Segment]): bool =
    thread.sidethreads.exists(sidethread =>
      asSet(sidethread.links).exists(link => asSet(segments).exists(segment =>
        itemIdsOfSegment(segment).contains(outsideIdOf(sidethread, link)))))

  // The item may have been there when the link was made, or have come there
  // since. A test in `sidethread_acts_test.qnt` follows one that lands.
  observation aLinkReachesTheTrunk = aLinkReaches(segmentsOfTrunk(thread.trunk))
  observation aLinkReachesADeletedBranch =
    asSet(thread.deletedBranches)
      .exists(((_, branch)) => aLinkReaches(branch.stack))
}
