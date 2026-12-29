// The numbers and the addresses of known turns and items, as the thread moves
// on. None of them changes.
//
// Ids are given in order, so each is known: sessions `one`, `two` and `three`
// have 1, 2 and 3, and branches `b0` and `b1` have 4 and 5. Session one has
// said turn 6, with items 7 and 8, and turn 9, with item 10. Session two has
// said turn 11, with item 12. All three turns are ended. Session one is on
// branch b1, in segment 13, and session two is on branch b0, in segment 14.
module number_test {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"
  import branch.Branch from "./branch"
  import branch.branchById from "./branch"
  import sidethread.Sidethread from "./sidethread"
  import number.numberInSidethread from "./number"
  import number.numberInTurn from "./number"
  import number.numberOnBranch from "./number"
  import number.numberOnTrunk from "./number"
  import number.ownTurnsOf from "./number"
  import number.turnsOnTrunk from "./number"
  import address.Address from "./address"
  import address.addressInSidethread from "./address"
  import address.addressOfBranch from "./address"
  import address.addressOfItem from "./address"
  import address.addressOfRun from "./address"
  import address.addressOfSidethread from "./address"
  import address.addressOnBranch from "./address"
  import address.addressOnTrunk from "./address"
  import rule_helpers.idsInOrder from "./rule_helpers"
  import machine(MOST_BRANCHES = 2, MOST_SESSIONS = 3).* from "./machine"

  pure val one = 1
  pure val two = 2
  pure val three = 3
  pure val b0 = 4
  pure val b1 = 5

  run begin =
    init
      .then(beginSession("claude", "one"))
      .then(beginSession("claude", "two"))
      .then(beginSession("claude", "three"))
      .then(startBranch("first"))
      .then(startBranch("second"))
      .then(beginTurn(one))
      .then(addItem(one))
      .then(endTurn(one))
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(beginTurn(two))
      .then(endTurn(two))
      .then(openSegment(b1, one))
      .then(openSegment(b0, two))

  def branch(branchId: Id): Branch = thread.branches.branchById(branchId)

  // The number of a turn on its branch.
  def onBranch(branchId: Id, turnId: Id): int =
    numberOnBranch(thread.trunk, branch(branchId), turnId)

  val ownTurnsOfB1: List[Turn] = ownTurnsOf(thread.trunk, branch(b1))

  // Branch b0 lands first, and branch b1 folds and lands after it. Turns 6 and
  // 9 keep the numbers 0 and 1 on branch b1 all the while. On the trunk they
  // get 1 and 2, after turn 11, and keep those when turn 15 lands behind them.
  // That one is number 2 on branch b1, after the turns that have landed.
  run numbersNeverChangeTest =
    begin
      .expect(onBranch(b1, 6) == 0)
      .expect(onBranch(b1, 9) == 1)
      .expect(numberInTurn(ownTurnsOfB1[0], 8) == 1)
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .expect(numberOnTrunk(thread.trunk, 11) == 0)
      .expect(onBranch(b0, 11) == 0)
      .then(foldBranch(b1))
      .expect(onBranch(b1, 6) == 0)
      .expect(onBranch(b1, 9) == 1)
      .then(landBranch(b1))
      .expect(onBranch(b1, 6) == 0)
      .expect(onBranch(b1, 9) == 1)
      .expect(numberOnTrunk(thread.trunk, 6) == 1)
      .expect(numberOnTrunk(thread.trunk, 9) == 2)
      .then(beginTurn(three))
      .then(endTurn(three))
      .then(openSegment(b1, three))
      .expect(onBranch(b1, 15) == 2)
      .then(foldBranch(b1))
      .then(landBranch(b1))
      .expect(onBranch(b1, 15) == 2)
      .expect(numberInTurn(ownTurnsOfB1[0], 8) == 1)
      .expect(idsInOrder(ownTurnsOfB1) == List(6, 9, 15))
      .expect(idsInOrder(turnsOnTrunk(thread.trunk)) == List(11, 6, 9, 15))

  // The text of each address is given beside its parts.

  pure def text(letter: str, numbers: List[int]): Address =
    { letter: letter, numbers: numbers }

  // The address of a turn on its branch.
  def addressOn(branchId: Id, turnId: Id): Address =
    addressOnBranch(thread.trunk, branch(branchId), turnId)

  // Turn 6 is `b1.0`, and its item 8 is `b1.0.1`. After the land they are also
  // `1` and `1.1`, and the first addresses still hold. Another name of the
  // branch changes no address.
  run aLandedTurnHasTwoAddressesTest =
    begin
      .expect(addressOfBranch(branch(b1)) == text("b", List(1)))
      .expect(addressOn(b1, 6) == text("b", List(1, 0)))
      .expect(addressOfItem(addressOn(b1, 6), ownTurnsOfB1[0], 8)
        == text("b", List(1, 0, 1)))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .then(renameBranch(b1, "numbering"))
      .then(foldBranch(b1))
      .then(landBranch(b1))
      .expect(addressOfBranch(branch(b1)) == text("b", List(1)))
      .expect(addressOn(b1, 6) == text("b", List(1, 0)))
      .expect(addressOfItem(addressOn(b1, 6), ownTurnsOfB1[0], 8)
        == text("b", List(1, 0, 1)))
      .expect(addressOnTrunk(thread.trunk, 6) == text("", List(1)))
      .expect(addressOfItem(addressOnTrunk(thread.trunk, 6),
        turnsOnTrunk(thread.trunk)[1], 8) == text("", List(1, 1)))

  // The turns of branch b1 are a run, `b1.0+2`, and so are the items of its
  // first turn, `b1.0.0+2`.
  run aRunHasAnAddressTest =
    begin
      .expect(addressOfRun(addressOn(b1, 6), 2)
        == { first: text("b", List(1, 0)), howMany: 2 })
      .expect(addressOfRun(
          addressOfItem(addressOn(b1, 6), ownTurnsOfB1[0], 7), 2)
        == { first: text("b", List(1, 0, 0)), howMany: 2 })

  def sidethreadById(id: Id): Sidethread =
    thread.sidethreads.filter(sidethread => sidethread.id == id)
      .getOnlyElement()

  // Session three is a subagent's, sent by item 10. Its sidethread is `s0`, and
  // its turns, 15 and 19, are `s0.0` and `s0.1`.
  run aSidethreadHasItsOwnNumbersTest =
    begin
      .then(beginTurn(three))
      .then(startSidethread(three, 10))
      .then(endTurn(three))
      .then(beginTurn(three))
      .then(addItem(three))
      .then(sync(18))
      .expect(addressOfSidethread(sidethreadById(17)) == text("s", List(0)))
      .expect(numberInSidethread(sidethreadById(17), 15) == 0)
      .expect(numberInSidethread(sidethreadById(17), 19) == 1)
      .expect(addressInSidethread(sidethreadById(17), 19)
        == text("s", List(0, 1)))
      .expect(addressOfItem(addressInSidethread(sidethreadById(17), 19),
        sidethreadById(17).segment.turns[1], 21) == text("s", List(0, 1, 1)))
}
