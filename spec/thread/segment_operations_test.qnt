// Known paths through Open a segment and Sync. More of them, where the harness
// writes in between, are in `walk_test.qnt`.
//
// Every path begins with two sessions, `one` and `two`, and two branches, `b0`
// and `b1`. Ids are given in order, so each is known: the next one is 5. A turn
// has one, and its items have the ones after it.
module segment_operations_test {
  import turn.Ended from "./turn"
  import turn.Id from "./turn"
  import turn.Open from "./turn"
  import session.sessionById from "./session"
  import branch.Branch from "./branch"
  import branch.branchById from "./branch"
  import rule_helpers.idsInOrder from "./rule_helpers"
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

  def branch(branchId: Id): Branch = thread.branches.branchById(branchId)

  // Session one has turns 5 and 8 before it comes in. The second is open. The
  // segment holds a whole copy of both.
  run aSessionComesInWholeTest =
    begin
      .then(beginTurn(one))
      .then(addItem(one))
      .then(endTurn(one))
      .then(beginTurn(one))
      .then(openSegment(b0, one))
      .expect(branch(b0).stack == List({ id: 10, sessionId: one, state: Open,
        turns: List(turnOf(Ended, 5, 2), turnOf(Open, 8, 1)) }))

  // Branch b0 has landed a segment, so branch b1 is behind the tip when it
  // opens one. Its base stays.
  run aSegmentOpensBehindTheTipTest =
    begin
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(openSegment(b0, one))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .then(openSegment(b1, two))
      .expect(thread.trunk.length() == 1)
      .expect(branch(b1).base == 0)
      .expect(branch(b1).stack
        == List({ id: 8, sessionId: two, state: Open, turns: List() }))

  // One sync takes in the rest of the last turn, its end, and two later turns.
  run aSyncTakesInAllThatCameTest =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(syncBranch(b0))
      .then(addItem(one))
      .then(endTurn(one))
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(beginTurn(one))
      .expect(branch(b0).stack[0].turns == List(turnOf(Open, 6, 1)))
      .then(syncBranch(b0))
      .expect(branch(b0).stack[0].turns
        == List(turnOf(Ended, 6, 2), turnOf(Ended, 9, 1), turnOf(Open, 11, 1)))

  // Only Fold and Delete end a segment. The turn has ended and the thread has
  // all of it, and the segment is still open. So the branch cannot land yet.
  run aSyncLeavesItsSegmentOpenTest =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(syncBranch(b0))
      .expect(branch(b0).stack == List({ id: 5, sessionId: one, state: Open,
        turns: List(turnOf(Ended, 6, 1)) }))
      .then(landBranch(b0).fail())

  // The second sync finds nothing new. The turn is still open in its session.
  run aSyncWritesToNoSessionTest =
    begin
      .then(openSegment(b0, one))
      .then(beginTurn(one))
      .then(syncBranch(b0))
      .then(syncBranch(b0))
      .expect(sessions.sessionById(one).turns == List(turnOf(Open, 6, 1)))
      .expect(sessions.sessionById(two).turns == List())

  // A sync leaves alone what an earlier segment of the session holds.
  run aSyncTakesInOnlyWhatNoOtherSegmentHoldsTest =
    begin
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(openSegment(b0, one))
      .then(foldBranch(b0))
      .then(openSegment(b0, one))
      .expect(branch(b0).stack[1].turns == List())
      .then(beginTurn(one))
      .then(syncBranch(b0))
      .expect(branch(b0).stack == List(
        { id: 7, sessionId: one, state: Ended,
          turns: List(turnOf(Ended, 5, 1)) },
        { id: 8, sessionId: one, state: Open,
          turns: List(turnOf(Open, 9, 1)) }))

  // Two sessions speak, and each branch has one of them. A sync on one branch
  // changes that branch alone, and it has only its own session's words.
  run aSyncIsOfOneSegmentTest =
    begin
      .then(openSegment(b0, one))
      .then(openSegment(b1, two))
      .then(beginTurn(one))
      .then(beginTurn(two))
      .then(syncBranch(b1))
      .expect(branch(b0).stack[0].turns == List())
      .expect(branch(b1).stack[0].turns == List(turnOf(Open, 9, 1)))

  // A newer session is let in when all that the older one said has a copy.
  run aNewerSessionComesInTest =
    begin
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(openSegment(b0, one))
      .then(foldBranch(b0))
      .then(openSegment(b0, two))
      .expect(idsInOrder(branch(b0).stack) == List(7, 8))
      .expect(branch(b0).stack[1].sessionId == two)
}
