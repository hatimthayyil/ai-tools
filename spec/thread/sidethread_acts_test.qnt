// Known paths through Start a sidethread and Add a link.
//
// Ids are given in order, so each is known. Every path here begins the same.
// Branch a has segment 3, with turn 4 and item 5. From item 5, sidethread 7 is
// started. It has segment 8, with turn 9 and item 10, and its session is 6.
module sidethread_acts_test {
  import turn.Id from "./turn"
  import segment.Open from "./segment"
  import sidethread.Sidethread from "./sidethread"
  import sidethread.idsOfLink from "./sidethread"
  import sessions_and_thread.sessionById from "./sessions_and_thread"
  import number.turnNumber from "./number"
  import rule_helpers.idsInOrder from "./rule_helpers"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import machine(BRANCH_NAMES = Set("a")).* from "./machine"

  run startASidethread =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(startSidethread(5))

  def sidethreadById(id: Id): Sidethread =
    thread.sidethreads.filter(sidethread => sidethread.id == id)
      .getOnlyElement()

  // The two ids of each link of a sidethread.
  def linkedIdsOf(id: Id): List[Set[Id]] =
    sidethreadById(id).links.foldl(List(), (pairs, link) =>
      pairs.append(idsOfLink(link)))

  // One open segment of one turn of one item, and one link, which holds the
  // item's id. The session holds this turn and no other.
  run aSidethreadStartsTest =
    startASidethread
      .expect(sidethreadById(7).segment == {
        id: 8,
        sessionId: 6,
        state: Open,
        turns: List({ id: 9, items: List(newItem(10)) }),
      })
      .expect(linkedIdsOf(7) == List(Set(5, 10)))
      .expect(sessions.sessionById(6).turns
        == sidethreadById(7).segment.turns)

  // The machine gives each session a name of its own. Session 2 is of branch a,
  // and session 6 is of the sidethread.
  run aSessionHasItsHarnessAndItsNameTest =
    startASidethread
      .expect(sessions.map(session =>
          (session.id, session.harness, session.name))
        == Set((2, "claude", "one"), (6, "claude", "two")))

  // The sender's branch folds and lands. The sidethread goes on, and its link
  // holds the same two ids, of which one is of an item that is now on the
  // trunk.
  run aSidethreadGoesOnAfterItsSenderLandsTest =
    startASidethread
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .then(addTurn(8))
      .then(addItem(8))
      .expect(sidethreadById(7).segment.state == Open)
      .expect(sidethreadById(7).segment.turns == List(
        { id: 9, items: List(newItem(10)) },
        { id: 11, items: List(newItem(12), newItem(13)) }))
      .expect(linkedIdsOf(7) == List(Set(5, 10)))
      .expect(itemIdsOfSegment(thread.trunk[0].segment).contains(5))

  // The sender's branch is deleted. The sidethread goes on, and its link holds
  // the same two ids, of which one is of an item that is now in a deleted
  // branch.
  run aSidethreadGoesOnAfterItsSenderIsDeletedTest =
    startASidethread
      .then(deleteBranch("a"))
      .then(addItem(8))
      .expect(sidethreadById(7).segment.state == Open)
      .expect(sidethreadById(7).segment.turns == List(
        { id: 9, items: List(newItem(10), newItem(11)) }))
      .expect(linkedIdsOf(7) == List(Set(5, 10)))
      .expect(itemIdsOfSegment(thread.deletedBranches[0]._2.stack[0])
        .contains(5))

  // A turn is counted among the sidethread's own turns, from 0.
  run aTurnHasItsNumberInASidethreadTest =
    startASidethread
      .then(addTurn(3))
      .then(addTurn(8))
      .expect(turnNumber(List(sidethreadById(7).segment), 9) == 0)
      .expect(turnNumber(List(sidethreadById(7).segment), 13) == 1)

  // The report is item 11 of the sidethread, and is received as item 12 of
  // branch a. Their link comes after the first one.
  run aReportIsLinkedTest =
    startASidethread
      .then(addItem(8))
      .then(addItem(3))
      .then(addLink(7, 11, 12))
      .expect(linkedIdsOf(7) == List(Set(5, 10), Set(11, 12)))

  // The same item of a sidethread is linked to two items. Item 10 has the first
  // link already, and gets one to item 11 of branch a.
  run anItemIsLinkedToTwoOthersTest =
    startASidethread
      .then(addItem(3))
      .then(addLink(7, 10, 11))
      .expect(linkedIdsOf(7) == List(Set(5, 10), Set(10, 11)))

  // The outside item of an added link may be in an ended segment. Here it is on
  // the trunk.
  run anItemOnTheTrunkIsLinkedTest =
    startASidethread
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .then(addItem(8))
      .then(addLink(7, 11, 5))
      .expect(linkedIdsOf(7) == List(Set(5, 10), Set(11, 5)))

  // Here it is in an ended segment of a stack.
  run anItemOfAnEndedSegmentIsLinkedTest =
    startASidethread
      .then(foldBranch("a"))
      .then(addItem(8))
      .then(addLink(7, 11, 5))
      .expect(linkedIdsOf(7) == List(Set(5, 10), Set(11, 5)))

  // Here it is in a deleted branch.
  run anItemOfADeletedBranchIsLinkedTest =
    startASidethread
      .then(deleteBranch("a"))
      .then(addItem(8))
      .then(addLink(7, 11, 5))
      .expect(linkedIdsOf(7) == List(Set(5, 10), Set(11, 5)))

  // The sender, item 5, is not in the last turn of its segment. Sidethread 14
  // has item 17.
  run aSidethreadStartsFromAnEarlierTurnTest =
    startASidethread
      .then(addTurn(3))
      .then(startSidethread(5))
      .expect(linkedIdsOf(14) == List(Set(5, 17)))

  // Sidethread 12 is started from item 10 of sidethread 7. It has segment 13,
  // with item 15. A turn or a link added to it goes to it alone. The outside
  // item of the added link is in sidethread 7.
  run aSidethreadStartsFromAnotherTest =
    startASidethread
      .then(startSidethread(10))
      .expect(linkedIdsOf(12) == List(Set(10, 15)))
      .then(addTurn(13))
      .expect(idsInOrder(sidethreadById(12).segment.turns) == List(14, 16))
      .expect(idsInOrder(sidethreadById(7).segment.turns) == List(9))
      .then(addLink(12, 17, 10))
      .expect(linkedIdsOf(12) == List(Set(10, 15), Set(17, 10)))
      .expect(linkedIdsOf(7) == List(Set(5, 10)))
}
