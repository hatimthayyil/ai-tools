// Known paths through Start, Fold and Land.
//
// Ids are given in order, so each is known: the thread has 0, and a segment's
// is one more than its session's.
module branch_acts_test {
  import turn.Id from "./turn"
  import segment.Ended from "./segment"
  import segment.Segment from "./segment"
  import branch.Branch from "./branch"
  import machine(BRANCH_NAMES = Set("a", "b")).* from "./machine"

  pure def idsInOrder(segments: List[Segment]): List[Id] =
    segments.foldl(List(), (ids, segment) => ids.append(segment.id))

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
}
