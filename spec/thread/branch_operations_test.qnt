// Known paths through Start, Rename, Fold, Land, Delete and Restore.
//
// Every path begins with three sessions, `one`, `two` and `three`, which have
// each said one turn, and three branches, `b0`, `b1` and `b2`. Ids are given in
// order, so each is known: the next one is 13.
module branch_operations_test {
  import turn.Ended from "./turn"
  import turn.Id from "./turn"
  import turn.Open from "./turn"
  import branch.Branch from "./branch"
  import branch.branchById from "./branch"
  import branch.view from "./branch"
  import rule_helpers.idsInOrder from "./rule_helpers"
  import machine(MOST_BRANCHES = 3, MOST_SESSIONS = 3).* from "./machine"

  pure val one = 1
  pure val two = 4
  pure val three = 7
  pure val b0 = 10
  pure val b1 = 11
  pure val b2 = 12

  run begin =
    init
      .then(beginSession("claude", "one"))
      .then(beginTurn(one))
      .then(beginSession("claude", "two"))
      .then(beginTurn(two))
      .then(beginSession("claude", "three"))
      .then(beginTurn(three))
      .then(startBranch("first"))
      .then(startBranch("second"))
      .then(startBranch(""))
      .then(endTurn(one))
      .then(endTurn(two))
      .then(endTurn(three))

  def branch(branchId: Id): Branch = thread.branches.branchById(branchId)

  // The segments on the trunk in their order, each as its id and the id of its
  // branch.
  val landedInOrder = thread.trunk.foldl(List(), (done, landed) =>
    done.append((landed.segment.id, landed.branchId)))

  // Branches are counted from 0. Two may have the same name, and a name may be
  // empty.
  run branchesAreCountedTest =
    begin
      .then(startBranch("first"))
      .expect(thread.branches.map(b => (b.id, b.count, b.name)) == Set(
        (b0, 0, "first"), (b1, 1, "second"), (b2, 2, ""), (13, 3, "first")))

  // Deleted branches are counted too, so a count is not given again.
  run aDeletedBranchKeepsItsCountTest =
    begin
      .then(deleteBranch(b0))
      .then(deleteBranch(b2))
      .then(startBranch("later"))
      .expect(branch(13).count == 3)
      .then(restoreBranch(b2))
      .expect(branch(b2).count == 2)
      .then(startBranch("last"))
      .expect(branch(14).count == 4)

  // A branch is started after branch b0 has landed a segment. Its base is the
  // tip as it is then.
  run aBranchStartsAtTheTipTest =
    begin
      .then(openSegment(b0, one))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .then(startBranch("later"))
      .expect(branch(14).base == 1)
      .expect(branch(14).stack == List())
      .expect(landedInOrder == List((13, b0)))

  // Segments go to the end of the trunk in the order of the stack, each with
  // the id of the branch. The stack is then empty, and the base is the new tip.
  run aStackLandsInOrderTest =
    begin
      .then(openSegment(b0, one))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .then(openSegment(b0, two))
      .then(foldBranch(b0))
      .then(openSegment(b0, three))
      .then(foldBranch(b0))
      .expect(landedInOrder == List((13, b0)))
      .expect(idsInOrder(branch(b0).stack) == List(14, 15))
      .then(landBranch(b0))
      .expect(landedInOrder == List((13, b0), (14, b0), (15, b0)))
      .expect(branch(b0).stack == List())
      .expect(branch(b0).base == 3)

  // Both branches have folded. Branch b0 lands first. Branch b1 lands after it,
  // from behind the tip. The segment of branch b0 keeps the id of branch b0.
  run twoBranchesLandInTurnTest =
    begin
      .then(openSegment(b1, one))
      .then(foldBranch(b1))
      .then(openSegment(b0, two))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .expect(branch(b1).base == 0)
      .then(landBranch(b1))
      .expect(landedInOrder == List((14, b0), (13, b1)))
      .expect(branch(b1).stack == List())
      .expect(branch(b1).base == 2)

  // Landing an empty stack leaves the trunk as it is, and moves the base to the
  // tip.
  run anEmptyStackLandsTest =
    begin
      .then(openSegment(b0, one))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .expect(branch(b1).base == 0)
      .then(landBranch(b1))
      .expect(landedInOrder == List((13, b0)))
      .expect(branch(b1).base == 1)

  // Branch b1 has the open segment 13, and branch b0 has landed segment 14.
  run oneIsOpenBehindTheTip =
    begin
      .then(openSegment(b1, one))
      .then(openSegment(b0, two))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .expect(branch(b1).base == 0)

  // A rename changes the name and nothing else: the count and the base stay,
  // and so does the open segment. The name may be another branch's.
  run aBranchIsRenamedTest =
    oneIsOpenBehindTheTip
      .then(renameBranch(b1, "first"))
      .expect(branch(b1) == {
        id: b1,
        count: 1,
        name: "first",
        base: 0,
        stack: List({ id: 13, sessionId: one, state: Open,
          turns: List(turnOf(Ended, 2, 1)) }),
      })
      .expect(branch(b0).name == "first")
      .expect(branch(b2).name == "")

  // A person may take a name away, and may give the name that is there.
  run aNameMayBecomeEmptyTest =
    begin
      .then(renameBranch(b0, ""))
      .expect(branch(b0).name == "")

  run aNameMayStayTest =
    begin
      .then(renameBranch(b0, "first"))
      .expect(branch(b0).name == "first")

  // The view of a branch, as the ids of its segments.
  def seenOn(branchId: Id): List[Id] =
    idsInOrder(view(thread.trunk, branch(branchId)))

  // Branch b1, with segment 13, does not see the landed segment 14 until it
  // folds. That one then comes first. When branch b0 lands segment 15, branch
  // b1 still sees the trunk as far as its base.
  run aViewIsTheTrunkToTheBaseAndTheStackTest =
    oneIsOpenBehindTheTip
      .expect(seenOn(b1) == List(13))
      .expect(seenOn(b0) == List(14))
      .then(foldBranch(b1))
      .expect(seenOn(b1) == List(14, 13))
      .then(openSegment(b0, three))
      .expect(seenOn(b0) == List(14, 15))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .expect(seenOn(b1) == List(14, 13))
      .expect(seenOn(b0) == List(14, 15))

  // A fold ends the open segment and moves the base to the tip. The trunk stays
  // as it is.
  run aFoldMovesTheBaseTest =
    oneIsOpenBehindTheTip
      .then(foldBranch(b1))
      .expect(branch(b1).base == 1)
      .expect(branch(b1).stack == List({ id: 13, sessionId: one, state: Ended,
        turns: List(turnOf(Ended, 2, 1)) }))
      .expect(landedInOrder == List((14, b0)))

  // Branch b1 has segment 13, already ended. A second fold only moves its base.
  run aFoldWithNothingOpenTest =
    begin
      .then(openSegment(b1, one))
      .then(foldBranch(b1))
      .then(openSegment(b0, two))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .then(foldBranch(b1))
      .expect(landedInOrder == List((14, b0)))
      .expect(idsInOrder(branch(b1).stack) == List(13))
      .expect(branch(b1).base == 1)

  // Session three has said all that it has to say when it opens again. Its new
  // segment 14 holds no turn, and the fold takes only that one away.
  run aFoldTakesAwayAnEmptySegmentTest =
    begin
      .then(openSegment(b1, three))
      .then(foldBranch(b1))
      .then(openSegment(b1, three))
      .expect(idsInOrder(branch(b1).stack) == List(13, 14))
      .then(foldBranch(b1))
      .expect(branch(b1).stack == List({ id: 13, sessionId: three,
        state: Ended, turns: List(turnOf(Ended, 8, 1)) }))

  // Branch b1 is behind the tip when it is deleted. Only the segment changes:
  // it is ended. The base stays.
  run aBranchIsDeletedAsItIsTest =
    oneIsOpenBehindTheTip
      .then(deleteBranch(b1))
      .expect(thread.branches.map(b => b.id) == Set(b0, b2))
      .expect(landedInOrder == List((14, b0)))
      .expect(thread.deletedBranches == List({
        id: b1,
        count: 1,
        name: "second",
        base: 0,
        stack: List({ id: 13, sessionId: one, state: Ended,
          turns: List(turnOf(Ended, 2, 1)) }),
      }))

  // The same branch comes back with the count, the name, the base and the stack
  // that it was deleted with.
  run aBranchIsRestoredAsItWasTest =
    oneIsOpenBehindTheTip
      .then(deleteBranch(b1))
      .then(restoreBranch(b1))
      .expect(thread.deletedBranches == List())
      .expect(branch(b1) == {
        id: b1,
        count: 1,
        name: "second",
        base: 0,
        stack: List({ id: 13, sessionId: one, state: Ended,
          turns: List(turnOf(Ended, 2, 1)) }),
      })

  // While branch b0 was deleted, branch b1 got its name. Both have it now.
  run aBranchIsRestoredBesideOneOfItsNameTest =
    begin
      .then(deleteBranch(b0))
      .then(renameBranch(b1, "first"))
      .then(restoreBranch(b0))
      .expect(thread.branches.map(b => (b.id, b.name))
        == Set((b0, "first"), (b1, "first"), (b2, "")))

  // Each deleted branch goes to the end of the list, whichever was made first.
  // Any of them can be restored: here the one in the middle. The others stay in
  // their order.
  run deletedBranchesKeepTheirOrderTest =
    begin
      .then(deleteBranch(b2))
      .then(deleteBranch(b0))
      .then(deleteBranch(b1))
      .expect(idsInOrder(thread.deletedBranches) == List(b2, b0, b1))
      .then(restoreBranch(b0))
      .expect(thread.branches.map(b => b.id) == Set(b0))
      .expect(idsInOrder(thread.deletedBranches) == List(b2, b1))

  // Two deleted branches have the same name. Each comes back by itself.
  run twoWereDeletedUnderOneNameTest =
    begin
      .then(renameBranch(b1, "first"))
      .then(deleteBranch(b0))
      .then(deleteBranch(b1))
      .then(restoreBranch(b0))
      .expect(thread.branches.map(b => (b.id, b.name))
        == Set((b0, "first"), (b2, "")))
      .expect(idsInOrder(thread.deletedBranches) == List(b1))
}
