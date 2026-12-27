// A known view, and the numbers in it, before and after a fold.
module number_test {
  import trunk.segmentsOfTrunk from "./trunk"
  import branch.view from "./branch"
  import number.itemNumber from "./number"
  import number.segmentNumber from "./number"
  import number.turnNumber from "./number"
  import machine(BRANCH_NAMES = Set("a", "b")).* from "./machine"

  val viewOfA = view(thread.trunk, thread.branches.get("a"))

  // Branch a has segment 4, with turn 5 and turn 7. Turn 7 has items 8 and 9.
  // The session of branch a has the same turns. Branch b then lands segment 11,
  // with turn 12. Branch a sees it only after a fold, and then ahead of its own
  // segment, so item 9 goes from 1.1 to 2.1.
  run aFoldChangesTheNumbersTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("a"))
      .then(addTurn(4))
      .then(addItem(4))
      .expect(sessions.map(session => session.turns)
        == Set(thread.branches.get("a").stack[0].turns))
      .then(openSegment("b"))
      .then(foldBranch("b"))
      .then(landBranch("b"))
      .expect(viewOfA == thread.branches.get("a").stack)
      .expect(segmentNumber(viewOfA, 4) == 0)
      .expect(turnNumber(viewOfA, 5) == 0)
      .expect(turnNumber(viewOfA, 7) == 1)
      .expect(itemNumber(viewOfA[0].turns[1], 9) == 1)
      .then(foldBranch("a"))
      .expect(viewOfA == segmentsOfTrunk(thread.trunk)
        .concat(thread.branches.get("a").stack))
      .expect(segmentNumber(viewOfA, 11) == 0)
      .expect(segmentNumber(viewOfA, 4) == 1)
      .expect(turnNumber(viewOfA, 12) == 0)
      .expect(turnNumber(viewOfA, 5) == 1)
      .expect(turnNumber(viewOfA, 7) == 2)
      .expect(itemNumber(viewOfA[1].turns[1], 9) == 1)
}
