// How the harness's operations and the thread's meet, case by case. The harness
// writes at any time, and the thread copies when it syncs.
//
// Every path begins with two sessions, `one` and `two`, and two branches, `b0`
// and `b1`. Ids are given in order, so each is known: the next one is 5. A turn
// has one, and its items have the ones after it.
module walk_test {
  import turn.Ended from "./turn"
  import turn.Id from "./turn"
  import turn.Open from "./turn"
  import branch.Stack from "./branch"
  import branch.branchById from "./branch"
  import sidethread.Sidethread from "./sidethread"
  import trunk.segmentsOfTrunk from "./trunk"
  import number.numberOnBranch from "./number"
  import number.turnsOnTrunk from "./number"
  import thread_segments.isAllIn from "./thread_segments"
  import session.sessionById from "./session"
  import rule_helpers.idsInOrder from "./rule_helpers"
  import segment_operations.canOpenSegment from "./segment_operations"
  import branch_operations.canDeleteBranch from "./branch_operations"
  import branch_operations.canFoldBranch from "./branch_operations"
  import branch_operations.canLandBranch from "./branch_operations"
  import sidethread_operations.canAddLink from "./sidethread_operations"
  import sidethread_operations.canStartSidethread from "./sidethread_operations"
  import machine(MOST_BRANCHES = 2, MOST_SESSIONS = 2).* from "./machine"

  pure val one = 1
  pure val two = 2
  pure val b0 = 3
  pure val b1 = 4

  run begin =
    init
      .then(beginSession("claude", "one"))
      .then(beginSession("claude", "two"))
      .then(startBranch("first"))
      .then(startBranch("second"))

  def stackOf(branchId: Id): Stack = thread.branches.branchById(branchId).stack

  // Whether an operation is possible now.
  def mayOpen(branchId: Id, sessionId: Id): bool =
    canOpenSegment(sessions, thread, branchId, sessionId)
  def mayFold(branchId: Id): bool = canFoldBranch(sessions, thread, branchId)
  def mayLand(branchId: Id): bool = canLandBranch(sessions, thread, branchId)
  def mayDelete(branchId: Id): bool =
    canDeleteBranch(sessions, thread, branchId)

  // Whether the thread has a copy of every turn of a session.
  def isAllInTheThread(sessionId: Id): bool =
    sessions.sessionById(sessionId).isAllIn(thread)

  // 1. A session is attached before it says anything.

  // Its segment holds no turn, and Sync finds nothing. Fold takes the segment
  // away.
  run aSessionIsAttachedBeforeItSpeaksTest =
    begin
      .then(openSegment(b0, one))
      .then(syncBranch(b0))
      .expect(stackOf(b0)
        == List({ id: 5, sessionId: one, state: Open, turns: List() }))
      .then(foldBranch(b0))
      .expect(stackOf(b0) == List())

  // Delete takes it away too.
  run aBranchIsDeletedBeforeItsSessionSpeaksTest =
    begin
      .then(openSegment(b0, one))
      .then(deleteBranch(b0))
      .expect(thread.deletedBranches[0].stack == List())

  // 2. It then speaks.

  // The turn is in the session first, and in the segment after a sync. A fold
  // waits for the turn's end, and for the thread to see it.
  run aSessionSpeaksAfterItWasAttachedTest =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .expect(stackOf(b0)[0].turns == List())
      .expect(not(mayFold(b0)))
      .then(syncBranch(b0))
      .expect(stackOf(b0)[0].turns == List(turnOf(Open, 6, 1)))
      .expect(not(mayFold(b0)))
      .then(endTurn(one))
      .expect(stackOf(b0)[0].turns == List(turnOf(Open, 6, 1)))
      .expect(not(mayFold(b0)))
      .then(syncBranch(b0))
      .expect(mayFold(b0))
      .then(foldBranch(b0))
      .expect(stackOf(b0) == List({ id: 5, sessionId: one, state: Ended,
        turns: List(turnOf(Ended, 6, 1)) }))

  // 3. The copy is behind by several items, and a fold is asked for.

  // The copy has one item of turn 6, and the turn gets two more and its end.
  // One sync takes in all of it, and then the fold is possible.
  run aFoldIsAskedForWhenTheCopyIsBehindTest =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(syncBranch(b0))
      .then(addItem(one))
      .then(addItem(one))
      .then(endTurn(one))
      .expect(stackOf(b0)[0].turns == List(turnOf(Open, 6, 1)))
      .expect(not(mayFold(b0)))
      .expect(not(mayDelete(b0)))
      .then(syncBranch(b0))
      .expect(stackOf(b0)[0].turns == List(turnOf(Ended, 6, 3)))
      .expect(mayFold(b0))
      .expect(mayDelete(b0))

  // The next turn begins before the sync. The fold waits for that one too.
  run aFoldWaitsThroughTwoTurnsTest =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(syncBranch(b0))
      .then(endTurn(one))
      .then(beginTurn(one))
      .then(syncBranch(b0))
      .expect(stackOf(b0)[0].turns
        == List(turnOf(Ended, 6, 1), turnOf(Open, 8, 1)))
      .expect(not(mayFold(b0)))
      .then(endTurn(one))
      .then(syncBranch(b0))
      .expect(mayFold(b0))

  // 4. A turn never ends.

  // Its branch can only be renamed and synced. Nothing opens on it, and it can
  // neither fold, land nor be deleted. The other branch goes on.
  run aTurnThatNeverEndsTest =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(syncBranch(b0))
      .expect(not(mayOpen(b0, one)))
      .expect(not(mayOpen(b0, two)))
      .expect(not(mayFold(b0)))
      .expect(not(mayLand(b0)))
      .expect(not(mayDelete(b0)))
      .then(renameBranch(b0, "waiting"))
      .then(syncBranch(b0))
      .then(openSegment(b1, two))
      .then(foldBranch(b1))
      .then(landBranch(b1))
      .then(deleteBranch(b1))
      .expect(stackOf(b0)[0].turns == List(turnOf(Open, 6, 1)))

  // 5. A session goes on after a fold.

  // Session one has said turn 6, and branch b0 has folded it.
  run oneSpeaksAndFolds =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(syncBranch(b0))
      .then(foldBranch(b0))

  // Turn 8 is said after the fold and is in no segment. The branch cannot land,
  // and no newer session is let in. The session opens again, and its new
  // segment holds turn 8 alone.
  run aSessionGoesOnAfterAFoldTest =
    oneSpeaksAndFolds
      .then(beginTurn(one))
      .expect(not(isAllInTheThread(one)))
      .expect(not(mayLand(b0)))
      .expect(not(mayOpen(b0, two)))
      .expect(not(mayOpen(b1, one)))
      .then(openSegment(b0, one))
      .expect(stackOf(b0) == List(
        { id: 5, sessionId: one, state: Ended,
          turns: List(turnOf(Ended, 6, 1)) },
        { id: 10, sessionId: one, state: Open,
          turns: List(turnOf(Open, 8, 1)) }))

  // The branch may fold again before that. Nothing is open, so only its base
  // moves, and turn 8 is still in no segment.
  run aBranchFoldsWithATurnOutsideTest =
    oneSpeaksAndFolds
      .then(beginTurn(one))
      .then(foldBranch(b0))
      .expect(stackOf(b0) == List({ id: 5, sessionId: one, state: Ended,
        turns: List(turnOf(Ended, 6, 1)) }))
      .expect(not(isAllInTheThread(one)))
      .expect(mayOpen(b0, one))

  // 6. A newer session takes the branch, and the older one writes more.

  // Session one says turn 9 while session two is attached and silent. Then two
  // speaks, and one is closed for good, with turn 9 in no segment. The branch
  // is not locked by that: it folds and lands.
  run aNewerSessionTakesTheBranchTest =
    oneSpeaksAndFolds
      .then(openSegment(b0, two))
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(beginTurn(two))
      .then(endTurn(two))
      .then(syncBranch(b0))
      .expect(not(mayOpen(b0, one)))
      .then(foldBranch(b0))
      .expect(not(mayOpen(b0, one)))
      .expect(not(mayOpen(b1, one)))
      .expect(not(isAllInTheThread(one)))
      .expect(isAllInTheThread(two))
      .then(landBranch(b0))
      .expect(not(mayOpen(b0, one)))
      .expect(not(isAllInTheThread(one)))

  // Session two is folded away silent, and session one can go on. Nothing that
  // it said is lost.
  run aSilentNewerSessionIsFoldedAwayTest =
    oneSpeaksAndFolds
      .then(openSegment(b0, two))
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(foldBranch(b0))
      .expect(not(mayOpen(b0, two)))
      .then(openSegment(b0, one))
      .expect(stackOf(b0) == List(
        { id: 5, sessionId: one, state: Ended,
          turns: List(turnOf(Ended, 6, 1)) },
        { id: 11, sessionId: one, state: Open,
          turns: List(turnOf(Ended, 9, 1)) }))
      .expect(isAllInTheThread(one))

  // 7. A branch is deleted in the middle of a turn, and restored later.

  // The delete waits for the end of turn 6 and for a sync. Turns 9 and 11 are
  // said while the branch is deleted, and no other place takes the session.
  // After the restore it opens again, and both come in.
  run aBranchIsDeletedInTheMiddleOfATurnTest =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(syncBranch(b0))
      .expect(not(mayDelete(b0)))
      .then(addItem(one))
      .then(endTurn(one))
      .expect(not(mayDelete(b0)))
      .then(syncBranch(b0))
      .then(deleteBranch(b0))
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(beginTurn(one))
      .expect(not(isAllInTheThread(one)))
      .expect(not(mayOpen(b0, one)))
      .expect(not(mayOpen(b1, one)))
      .then(restoreBranch(b0))
      .expect(not(mayOpen(b1, one)))
      .then(openSegment(b0, one))
      .expect(stackOf(b0) == List(
        { id: 5, sessionId: one, state: Ended,
          turns: List(turnOf(Ended, 6, 2)) },
        { id: 13, sessionId: one, state: Open,
          turns: List(turnOf(Ended, 9, 1), turnOf(Open, 11, 1)) }))

  // A branch can be deleted while its last session has a turn that no segment
  // has. The turn waits, and comes in after the restore.
  run aBranchIsDeletedWithATurnOutsideTest =
    oneSpeaksAndFolds
      .then(beginTurn(one))
      .then(deleteBranch(b0))
      .then(restoreBranch(b0))
      .expect(not(mayLand(b0)))
      .then(openSegment(b0, one))
      .expect(stackOf(b0)[1].turns == List(turnOf(Open, 8, 1)))

  // 8. A silent session is folded away, and then speaks.

  // Session one was on branch b0, and no segment names it. It can open on
  // either branch, or be the session of a sidethread. It comes in whole.
  run aSilentSessionSpeaksAfterItWasFoldedAwayTest =
    begin
      .then(openSegment(b0, one))
      .then(foldBranch(b0))
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(beginTurn(one))
      .expect(mayOpen(b0, one))
      .then(openSegment(b1, one))
      .expect(stackOf(b1) == List({ id: 10, sessionId: one, state: Open,
        turns: List(turnOf(Ended, 6, 1), turnOf(Open, 8, 1)) }))
      .expect(not(mayOpen(b0, one)))

  run aSilentSessionIsFoldedAwayAndIsASubagentsTest =
    begin
      .then(openSegment(b1, two))
      .then(foldBranch(b1))
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(syncBranch(b0))
      .then(beginTurn(two))
      .expect(canStartSidethread(sessions, thread, two, 8))

  // 9. A subagent starts, works and reports while its sender's branch folds.

  // Item 7 of session one sends the subagent, whose session is two. Its brief
  // is item 9.
  run oneSendsASubagent =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(beginTurn(two))
      .then(endTurn(one))
      .then(syncBranch(b0))

  def sidethreadById(id: Id): Sidethread =
    thread.sidethreads.filter(sidethread => sidethread.id == id)
      .getOnlyElement()

  // Sidethread 10, with segment 11, starts before the fold. The fold leaves it
  // as it is, and it takes in the work: item 12, the report, and the turn's
  // end. The report arrives in session one as item 14, after the fold. It can
  // be linked when session one has opened again.
  run aSubagentWorksWhileItsSendersBranchFoldsTest =
    oneSendsASubagent
      .then(startSidethread(two, 7))
      .then(foldBranch(b0))
      .then(addItem(two))
      .then(endTurn(two))
      .then(sync(11))
      .expect(sidethreadById(10) == {
        id: 10,
        count: 0,
        segment: { id: 11, sessionId: two, state: Open,
          turns: List({ id: 8, state: Ended,
            items: List(newItem(9), newItem(12)) }) },
        links: List((9, 7)),
      })
      .then(beginTurn(one))
      .expect(not(canAddLink(thread, 10, 12, 14)))
      .then(openSegment(b0, one))
      .then(addLink(10, 12, 14))
      .expect(sidethreadById(10).links == List((9, 7), (12, 14)))

  // The thread learns of the subagent when its sender's branch has folded and
  // landed. The sidethread starts, with all that the subagent has said.
  run aSubagentIsFoundAfterItsSendersBranchLandedTest =
    oneSendsASubagent
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .then(addItem(two))
      .then(endTurn(two))
      .then(startSidethread(two, 7))
      .expect(sidethreadById(11).links == List((9, 7)))
      .expect(sidethreadById(11).segment.turns == List({ id: 8, state: Ended,
        items: List(newItem(9), newItem(10)) }))

  // Session one is closed by the land when the report arrives, as item 13. No
  // segment will have it, so it cannot be linked.
  run aReportToAClosedSessionIsNotLinkedTest =
    oneSendsASubagent
      .then(startSidethread(two, 7))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .then(beginTurn(one))
      .expect(not(mayOpen(b0, one)))
      .expect(not(canAddLink(thread, 10, 9, 13)))

  // 10. The stack is empty.

  // A branch with an empty stack folds and lands, and nothing comes of it. Then
  // it opens its first segment.
  run anEmptyStackTest =
    begin
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .expect(thread.trunk == List())
      .expect(stackOf(b0) == List())
      .then(openSegment(b0, one))
      .expect(stackOf(b0)
        == List({ id: 5, sessionId: one, state: Open, turns: List() }))

  // After a land the stack is empty again. A new session opens on it, and not
  // the one that landed.
  run aStackIsEmptyAfterALandTest =
    oneSpeaksAndFolds
      .then(landBranch(b0))
      .expect(not(mayOpen(b0, one)))
      .then(openSegment(b0, two))
      .expect(stackOf(b0)
        == List({ id: 8, sessionId: two, state: Open, turns: List() }))

  // Paths of every day.

  // Session one has gone on twice, with turns 8 and 11, in segments 10 and 13.
  run oneFoldsThreeTimes =
    oneSpeaksAndFolds
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(openSegment(b0, one))
      .then(foldBranch(b0))
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(openSegment(b0, one))
      .then(foldBranch(b0))

  // A stack with several segments of one session lands.
  run aSessionThatFoldedThreeTimesLandsTest =
    oneFoldsThreeTimes
      .expect(idsInOrder(stackOf(b0)) == List(5, 10, 13))
      .then(landBranch(b0))
      .expect(idsInOrder(segmentsOfTrunk(thread.trunk)) == List(5, 10, 13))
      .expect(idsInOrder(turnsOnTrunk(thread.trunk)) == List(6, 8, 11))
      .expect(stackOf(b0) == List())

  // Session 14, of another harness, has said turn 15 and comes next on the
  // branch, in segment 17.
  run aNewerSessionOfAnotherHarnessComesNextTest =
    oneFoldsThreeTimes
      .then(beginSession("codex", "one"))
      .then(beginTurn(14))
      .then(endTurn(14))
      .then(openSegment(b0, 14))
      .expect(stackOf(b0)[3] == { id: 17, sessionId: 14, state: Open,
        turns: List(turnOf(Ended, 15, 1)) })
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .expect(idsInOrder(turnsOnTrunk(thread.trunk)) == List(6, 8, 11, 15))

  // Session 8, of another harness, is a subagent's. Item 7 of session one sent
  // it.
  run aSubagentOfAnotherHarnessTest =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(syncBranch(b0))
      .then(beginSession("codex", "one"))
      .then(beginTurn(8))
      .then(startSidethread(8, 7))
      .expect(sidethreadById(11).segment.sessionId == 8)
      .expect(sidethreadById(11).links == List((10, 7)))

  // A branch that has landed is deleted and restored. Turn 11 keeps its number
  // there. The branch goes on with session two, whose turn 14 comes after it.
  run aLandedBranchIsDeletedAndRestoredTest =
    oneFoldsThreeTimes
      .then(landBranch(b0))
      .then(deleteBranch(b0))
      .expect(numberOnBranch(thread.trunk, thread.deletedBranches[0], 11) == 2)
      .then(restoreBranch(b0))
      .then(beginTurn(two))
      .then(openSegment(b0, two))
      .expect(numberOnBranch(thread.trunk, thread.branches.branchById(b0), 11)
        == 2)
      .expect(numberOnBranch(thread.trunk, thread.branches.branchById(b0), 14)
        == 3)
}
