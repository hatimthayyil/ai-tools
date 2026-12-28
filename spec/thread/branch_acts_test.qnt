// Known paths through Start, Fold, Land, Delete and Restore.
//
// Ids are given in order, so each is known: the thread has 0, and a segment's
// is one more than its session's.
module branch_acts_test {
  import turn.Id from "./turn"
  import segment.Ended from "./segment"
  import branch.Branch from "./branch"
  import rule_helpers.idsInOrder from "./rule_helpers"
  import machine(BRANCH_NAMES = Set("a", "b")).* from "./machine"

  def branchNamed(name: str): Branch = thread.branches.get(name)

  // The segments on the trunk in their order, each as its id and the id of the
  // branch that landed it.
  val landedInOrder = thread.trunk.foldl(List(), (done, landed) =>
    done.append((landed.segment.id, landed.branchId)))

  // Branch b is started after branch a has landed a segment. Its base is the
  // tip as it is then.
  run aBranchStartsAtTheTipTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .then(startBranch("b"))
      .expect(branchNamed("b").base == 1)
      .expect(branchNamed("b").stack == List())
      .expect(landedInOrder == List((3, 1)))

  // Segments go to the end of the trunk in the order of the stack, each with
  // the id of the branch. The stack is then empty, and the base is the new tip.
  run aStackLandsInOrderTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .expect(landedInOrder == List((3, 1)))
      .expect(idsInOrder(branchNamed("a").stack) == List(7, 11))
      .then(landBranch("a"))
      .expect(landedInOrder == List((3, 1), (7, 1), (11, 1)))
      .expect(branchNamed("a").stack == List())
      .expect(branchNamed("a").base == 3)

  // Both branches have folded. Branch a lands first. Branch b lands after it,
  // from behind the tip. The segment of branch a keeps the id of branch a.
  run twoBranchesLandInTurnTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("b"))
      .then(foldBranch("b"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .expect(branchNamed("b").base == 0)
      .then(landBranch("b"))
      .expect(landedInOrder == List((8, 1), (4, 2)))
      .expect(branchNamed("b").stack == List())
      .expect(branchNamed("b").base == 2)

  // Landing an empty stack leaves the trunk as it is, and moves the base to the
  // tip.
  run anEmptyStackLandsTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .expect(branchNamed("b").base == 0)
      .then(landBranch("b"))
      .expect(landedInOrder == List((4, 1)))
      .expect(branchNamed("b").base == 1)

  // A fold ends the open segment and moves the base to the tip. The trunk stays
  // as it is.
  run aFoldMovesTheBaseTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("b"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .expect(branchNamed("b").base == 0)
      .then(foldBranch("b"))
      .expect(branchNamed("b").base == 1)
      .expect(branchNamed("b").stack.select(s => s.state == Ended).length()
        == 1)
      .expect(landedInOrder == List((8, 1)))

  // Branch b has segment 4, already ended. A second fold only moves its base.
  run aFoldWithNothingOpenTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("b"))
      .then(foldBranch("b"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .then(foldBranch("b"))
      .expect(landedInOrder == List((8, 1)))
      .expect(idsInOrder(branchNamed("b").stack) == List(4))
      .expect(branchNamed("b").base == 1)

  // Branch a has segment 3, already ended, when it is deleted. It keeps it, and
  // nothing lands.
  run aBranchWithNothingOpenIsDeletedTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(deleteBranch("a"))
      .expect(thread.branches.keys() == Set())
      .expect(idsInOrder(thread.deletedBranches[0]._2.stack) == List(3))
      .expect(thread.trunk == List())

  // Branch b, with id 2 and segment 4 still open, is behind the tip when it is
  // deleted. Only the segment changes: it is ended.
  run aBranchIsDeletedAsItIsTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("b"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .then(deleteBranch("b"))
      .expect(thread.branches.keys() == Set("a"))
      .expect(landedInOrder == List((8, 1)))
      .expect({
        val deleted = thread.deletedBranches[0]
        and {
          thread.deletedBranches.length() == 1,
          deleted._1 == "b",
          deleted._2.id == 2,
          deleted._2.base == 0,
          idsInOrder(deleted._2.stack) == List(4),
          deleted._2.stack[0].state == Ended,
        }
      })

  // The same branch comes back with the base and the stack it was deleted with.
  run aBranchIsRestoredAsItWasTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("b"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .then(deleteBranch("b"))
      .then(restoreBranch("b", "b"))
      .expect(thread.deletedBranches == List())
      .expect(branchNamed("b").id == 2)
      .expect(branchNamed("b").base == 0)
      .expect(idsInOrder(branchNamed("b").stack) == List(4))
      .expect(branchNamed("b").stack[0].state == Ended)

  // The deleted branches in their order, each as its name and its id.
  val deletedInOrder: List[(str, Id)] =
    thread.deletedBranches.foldl(List(), (done, named) =>
      done.append((named._1, named._2.id)))

  // Branches 1 and 2 are both deleted as a. Restore brings back the later one.
  // The other then comes back under another name.
  run twoWereDeletedUnderOneNameTest =
    init
      .then(startBranch("a"))
      .then(deleteBranch("a"))
      .then(startBranch("a"))
      .then(deleteBranch("a"))
      .then(restoreBranch("a", "a"))
      .expect(branchNamed("a").id == 2)
      .expect(deletedInOrder == List(("a", 1)))
      .then(restoreBranch("a", "b"))
      .expect(branchNamed("b").id == 1)
      .expect(deletedInOrder == List())

  // Branch 1 is older than branch 2, and is deleted after it, both as a.
  // Restore brings back the one deleted last, not the one made last.
  run theLastDeletedIsNotTheLastMadeTest =
    init
      .then(startBranch("a"))
      .then(deleteBranch("a"))
      .then(startBranch("a"))
      .then(restoreBranch("a", "b"))
      .then(deleteBranch("a"))
      .then(deleteBranch("b"))
      .then(restoreBranch("b", "a"))
      .then(deleteBranch("a"))
      .expect(deletedInOrder == List(("a", 2), ("a", 1)))
      .then(restoreBranch("a", "a"))
      .expect(branchNamed("a").id == 1)

  // Each deleted branch goes to the end of the list. The one restored is taken
  // from the middle, and the others stay in their order.
  run deletedBranchesKeepTheirOrderTest =
    init
      .then(startBranch("a"))
      .then(deleteBranch("a"))
      .then(startBranch("a"))
      .then(deleteBranch("a"))
      .then(startBranch("b"))
      .then(deleteBranch("b"))
      .then(startBranch("b"))
      .then(deleteBranch("b"))
      .expect(deletedInOrder
        == List(("a", 1), ("a", 2), ("b", 3), ("b", 4)))
      .then(restoreBranch("a", "a"))
      .expect(deletedInOrder == List(("a", 1), ("b", 3), ("b", 4)))
}
