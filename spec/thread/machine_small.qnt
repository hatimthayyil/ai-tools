// The machine at a small size, and what a run of it should reach.
module machine_small {
  import segment.Ended from "./segment"
  import trunk.tip from "./trunk"
  import branch.Stack from "./branch"
  import branch.view from "./branch"
  import list.asSet from "./list"
  import thread_segments.segmentsOf from "./thread_segments"
  import machine(BRANCH_NAMES = Set("a", "b")).* from "./machine"

  // The names and the segments that the observations look through.
  val names = thread.branches.keys()
  def stackNamed(name: str): Stack = thread.branches.get(name).stack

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
  observation anOpenSegmentWasFolded = names.exists(name =>
    stackNamed(name).select(segment => segment.state == Ended).length() > 0)
  observation aSegmentHasLanded = tip(thread.trunk) > 0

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

  // There are more segments than sessions, so some session has two.
  observation aSessionHasTwoSegments =
    segmentsOf(thread).length() > sessions.size()
}
