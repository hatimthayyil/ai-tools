// The numbers of turns and items, which never change.
//
// Number: Counted from 0. Of a turn on a trunk: its position among the trunk's
// turns. Of a turn of a branch: its position among the branch's own turns,
// which are those of the trunk's segments with the branch's id, then those of
// its stack, taken in order. Of a turn of a sidethread: its position in the
// sidethread's segment. Of an item: its position in its turn.
//
// A number can only be asked of a turn or an item that is there. The addresses
// in `address.qnt` are made of these numbers.
module number {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"
  import segment.turnsOf from "./segment"
  import trunk.Trunk from "./trunk"
  import trunk.segmentsOfTrunk from "./trunk"
  import branch.Branch from "./branch"
  import sidethread.Sidethread from "./sidethread"

  // The turns on a trunk, in their order.
  pure def turnsOnTrunk(trunk: Trunk): List[Turn] =
    turnsOf(segmentsOfTrunk(trunk))

  // A branch's own turns, in their order: the ones it has landed, then the ones
  // of its stack.
  pure def ownTurnsOf(trunk: Trunk, branch: Branch): List[Turn] =
    turnsOnTrunk(trunk.select(landed => landed.branchId == branch.id))
      .concat(turnsOf(branch.stack))

  // The number of the turn with this id, on a trunk.
  pure def numberOnTrunk(trunk: Trunk, turnId: Id): int =
    turnsOnTrunk(trunk).positionOf(turnId)

  // The number of the turn with this id, on its branch.
  pure def numberOnBranch(trunk: Trunk, branch: Branch, turnId: Id): int =
    ownTurnsOf(trunk, branch).positionOf(turnId)

  // The number of the turn with this id, in its sidethread.
  pure def numberInSidethread(sidethread: Sidethread, turnId: Id): int =
    sidethread.segment.turns.positionOf(turnId)

  // The number of the item with this id, in its turn.
  pure def numberInTurn(turn: Turn, itemId: Id): int =
    turn.items.positionOf(itemId)

  // The position, counted from 0, of the one thing in a list that has this id.
  pure def positionOf(things: List[{ id: Id | rest }], id: Id): int =
    things.indices().filter(i => things[i].id == id).getOnlyElement()
}
