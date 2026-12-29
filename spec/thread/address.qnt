// Addresses: what people and the assistant read and type, as in `103.2`,
// `b7.12.3`, `s14.0.3` and `8+4`.
//
// Address: Of a branch: the letter `b` and its count. Of a sidethread: the
// letter `s` and its count. Of a turn on a trunk: its number there. Of a turn
// of a branch or of a sidethread: that one's address, a dot, and the turn's
// number there. Of an item: the address of its turn, a dot, and the item's
// number. Of a run, which is two or more turns or items that stand next to each
// other on one trunk, branch, sidethread or turn: the address of the first, a
// plus, and how many.
//
// Quint cannot put a text together, so an address is given here in its parts.
// The parts make one text, and a text has one set of parts.
module address {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"
  import trunk.Trunk from "./trunk"
  import branch.Branch from "./branch"
  import sidethread.Sidethread from "./sidethread"
  import number.numberInSidethread from "./number"
  import number.numberInTurn from "./number"
  import number.numberOnBranch from "./number"
  import number.numberOnTrunk from "./number"

  // The address of anything but a run: a letter, or an empty text on the trunk,
  // and after it the numbers, with a dot between each two. `b7.12` is the
  // letter `b` and the numbers 7 and 12.
  type Address = { letter: str, numbers: List[int] }

  // The address of a run: that of the first, and after a plus how many.
  type RunAddress = { first: Address, howMany: int }

  pure def addressOfBranch(branch: Branch): Address =
    { letter: "b", numbers: List(branch.count) }

  pure def addressOfSidethread(sidethread: Sidethread): Address =
    { letter: "s", numbers: List(sidethread.count) }

  // An address, a dot, and a number.
  pure def dot(address: Address, number: int): Address =
    { ...address, numbers: address.numbers.append(number) }

  // The next three are of the turn with this id.
  pure def addressOnTrunk(trunk: Trunk, turnId: Id): Address =
    { letter: "", numbers: List(numberOnTrunk(trunk, turnId)) }

  pure def addressOnBranch(trunk: Trunk, branch: Branch,
      turnId: Id): Address =
    addressOfBranch(branch).dot(numberOnBranch(trunk, branch, turnId))

  pure def addressInSidethread(sidethread: Sidethread, turnId: Id): Address =
    addressOfSidethread(sidethread).dot(numberInSidethread(sidethread, turnId))

  // Of the item with this id, in a turn that has this address.
  pure def addressOfItem(turnAddress: Address, turn: Turn,
      itemId: Id): Address =
    turnAddress.dot(numberInTurn(turn, itemId))

  // Of a run, by the address of its first turn or item. There must be two or
  // more in it.
  pure def addressOfRun(first: Address, howMany: int): RunAddress =
    { first: first, howMany: howMany }
}
