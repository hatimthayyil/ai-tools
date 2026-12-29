// The rules about numbers and addresses: no two things have the same address,
// and none changes.
//
// The last five compare the thread before an operation with the thread after
// it.
module address_rules {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"
  import segment.turnsOf from "./segment"
  import number.ownTurnsOf from "./number"
  import number.turnsOnTrunk from "./number"
  import address.Address from "./address"
  import address.addressInSidethread from "./address"
  import address.addressOfBranch from "./address"
  import address.addressOfItem from "./address"
  import address.addressOfSidethread from "./address"
  import address.addressOnBranch from "./address"
  import address.addressOnTrunk from "./address"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import list.beginsWith from "./list"
  import thread_segments.branchesOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import rule_helpers.idsInOrder from "./rule_helpers"

  // An address, and the id of what it is of.
  type Addressed = (Address, Id)

  // A turn that has this address, and its items.
  pure def turnAndItems(address: Address, turn: Turn): Set[Addressed] =
    asSet(turn.items).map(held => (addressOfItem(address, turn, held.id),
      held.id)).union(Set((address, turn.id)))

  // Everything in a thread that has an address, with each address that it has.
  // Runs are left out: the address of a run is that of its first turn or item
  // and how many, so two runs share one only if those two do.
  pure def addressesOf(thread: Thread): Set[Addressed] = Set(
    branchesOf(thread).map(branch => (addressOfBranch(branch), branch.id)),
    thread.sidethreads.map(sidethread =>
      (addressOfSidethread(sidethread), sidethread.id)),
    asSet(turnsOnTrunk(thread.trunk)).map(turn =>
      turnAndItems(addressOnTrunk(thread.trunk, turn.id), turn)).flatten(),
    branchesOf(thread).map(branch =>
      asSet(ownTurnsOf(thread.trunk, branch)).map(turn => turnAndItems(
        addressOnBranch(thread.trunk, branch, turn.id), turn)).flatten())
      .flatten(),
    thread.sidethreads.map(sidethread =>
      asSet(sidethread.segment.turns).map(turn => turnAndItems(
        addressInSidethread(sidethread, turn.id), turn)).flatten())
      .flatten(),
  ).flatten()

  // No two things of a thread have the same address.
  pure def noTwoThingsShareAnAddress(thread: Thread): bool =
    addressesOf(thread).map(((address, _)) => address).size()
      == addressesOf(thread).size()

  // An address never changes: what it was the address of still has it.
  //
  // A landed turn gets a second one, and keeps the first.
  pure def noAddressChanges(before: Thread, after: Thread): bool =
    addressesOf(before).subseteq(addressesOf(after))

  // The next four say that a number never changes, one for each kind. The first
  // three say it by the order: the turns begin with the ones that were there.

  // A turn on the trunk keeps its number there.
  pure def aTurnKeepsItsNumberOnTheTrunk(before: Thread, after: Thread): bool =
    idsInOrder(turnsOnTrunk(after.trunk))
      .beginsWith(idsInOrder(turnsOnTrunk(before.trunk)))

  // A turn of a branch keeps its number there, for the whole life of the
  // branch, deleted or not.
  pure def aTurnKeepsItsNumberOnItsBranch(before: Thread, after: Thread): bool =
    branchesOf(before).forall(old => branchesOf(after).exists(now => and {
      now.id == old.id,
      idsInOrder(ownTurnsOf(after.trunk, now))
        .beginsWith(idsInOrder(ownTurnsOf(before.trunk, old))),
    }))

  // A turn of a sidethread keeps its number there.
  pure def aTurnKeepsItsNumberInItsSidethread(before: Thread,
      after: Thread): bool =
    before.sidethreads.forall(old => after.sidethreads.exists(now => and {
      now.id == old.id,
      idsInOrder(now.segment.turns).beginsWith(idsInOrder(old.segment.turns)),
    }))

  // An item keeps its number in its turn.
  pure def anItemKeepsItsNumber(before: Thread, after: Thread): bool = {
    pure val turnsNow = asSet(turnsOf(segmentsOf(after)))
    asSet(turnsOf(segmentsOf(before))).forall(old =>
      turnsNow.exists(now =>
        now.id == old.id and now.items.beginsWith(old.items)))
  }
}
