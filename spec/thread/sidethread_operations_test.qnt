// Known paths through Start a sidethread and Add a link.
//
// Ids are given in order, so each is known. Every path here begins the same.
// Session `one` is on branch `b0`. It has said turn 5, which is open, with
// items 6 and 7. Session `two` is a subagent's, and has said turn 8, with item
// 9: its brief. Session `three` is another subagent's, with turn 10 and item
// 11. The branch has segment 12.
module sidethread_operations_test {
  import turn.Ended from "./turn"
  import turn.Id from "./turn"
  import turn.Open from "./turn"
  import sidethread.Sidethread from "./sidethread"
  import rule_helpers.idsInOrder from "./rule_helpers"
  import machine(MOST_BRANCHES = 1, MOST_SESSIONS = 3).* from "./machine"

  pure val one = 1
  pure val two = 2
  pure val three = 3
  pure val b0 = 4

  run begin =
    init
      .then(beginSession("claude", "one"))
      .then(beginSession("claude", "two"))
      .then(beginSession("claude", "three"))
      .then(startBranch("first"))
      .then(beginTurn(one))
      .then(addItem(one))
      .then(beginTurn(two))
      .then(beginTurn(three))
      .then(openSegment(b0, one))

  // From item 6, sidethread 13 is started, with segment 14.
  run startASidethread = begin.then(startSidethread(two, 6))

  def sidethreadById(id: Id): Sidethread =
    thread.sidethreads.filter(sidethread => sidethread.id == id)
      .getOnlyElement()

  run aSidethreadStartsTest =
    startASidethread
      .expect(thread.sidethreads == Set({
        id: 13,
        count: 0,
        segment: { id: 14, sessionId: two, state: Open,
          turns: List(turnOf(Open, 8, 1)) },
        links: List((9, 6)),
      }))

  // The subagent has said two turns before the thread learns of it. Both come
  // in. The link holds the first item of the first.
  run aSidethreadStartsWithAllThatWasSaidTest =
    begin
      .then(endTurn(two))
      .then(beginTurn(two))
      .then(startSidethread(two, 7))
      .expect(sidethreadById(15).segment.turns
        == List(turnOf(Ended, 8, 1), turnOf(Open, 13, 1)))
      .expect(sidethreadById(15).links == List((9, 7)))

  // Sidethreads are counted from 0, by themselves.
  run sidethreadsAreCountedTest =
    startASidethread
      .then(startSidethread(three, 6))
      .expect(thread.sidethreads.map(s => (s.id, s.count))
        == Set((13, 0), (15, 1)))

  // Sidethread 15 is started from item 9 of sidethread 13. A sync takes in the
  // words of its own session.
  run aSidethreadStartsFromAnotherTest =
    startASidethread
      .then(startSidethread(three, 9))
      .expect(sidethreadById(15).links == List((11, 9)))
      .then(addItem(two))
      .then(addItem(three))
      .then(sync(16))
      .expect(idsInOrder(sidethreadById(15).segment.turns[0].items)
        == List(11, 18))
      .expect(idsInOrder(sidethreadById(13).segment.turns[0].items) == List(9))

  // Turn 5 is ended, and turn 13 comes after it.
  run oneHasSpokenAgain =
    begin
      .then(endTurn(one))
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(syncBranch(b0))

  // The sender's segment may be open, ended in a stack, on the trunk, or in a
  // deleted branch. The sender need not be in the last turn.
  run aSidethreadStartsFromAnEarlierTurnTest =
    oneHasSpokenAgain
      .then(startSidethread(two, 6))
      .expect(sidethreadById(15).links == List((9, 6)))

  run aSidethreadStartsFromAnEndedSegmentTest =
    oneHasSpokenAgain
      .then(foldBranch(b0))
      .then(startSidethread(two, 6))
      .expect(sidethreadById(15).links == List((9, 6)))

  run aSidethreadStartsFromTheTrunkTest =
    oneHasSpokenAgain
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .then(startSidethread(two, 6))
      .expect(sidethreadById(15).links == List((9, 6)))

  run aSidethreadStartsFromADeletedBranchTest =
    oneHasSpokenAgain
      .then(deleteBranch(b0))
      .then(startSidethread(two, 6))
      .expect(sidethreadById(15).links == List((9, 6)))

  // The report is item 15 of the sidethread, and is received as item 16 of the
  // branch. Their link comes after the first one.
  run aReportIsLinkedTest =
    startASidethread
      .then(addItem(two))
      .then(addItem(one))
      .then(sync(14))
      .then(syncBranch(b0))
      .then(addLink(13, 15, 16))
      .expect(sidethreadById(13).links == List((9, 6), (15, 16)))

  // The same item of a sidethread is linked to two others.
  run anItemIsLinkedToTwoOthersTest =
    startASidethread
      .then(addLink(13, 9, 7))
      .expect(sidethreadById(13).links == List((9, 6), (9, 7)))

  // Only the named sidethread gets the link. The outside item is of the other
  // one.
  run aLinkGoesToOneSidethreadTest =
    startASidethread
      .then(startSidethread(three, 6))
      .then(addLink(15, 11, 9))
      .expect(sidethreadById(15).links == List((11, 6), (11, 9)))
      .expect(sidethreadById(13).links == List((9, 6)))

  // The outside item of an added link may be in an ended segment: in a stack,
  // on the trunk, or in a deleted branch.
  run anItemOfAnEndedSegmentIsLinkedTest =
    oneHasSpokenAgain
      .then(startSidethread(two, 6))
      .then(foldBranch(b0))
      .then(addLink(15, 9, 7))
      .expect(sidethreadById(15).links == List((9, 6), (9, 7)))

  run anItemOnTheTrunkIsLinkedTest =
    oneHasSpokenAgain
      .then(startSidethread(two, 6))
      .then(foldBranch(b0))
      .then(landBranch(b0))
      .then(addLink(15, 9, 7))
      .expect(sidethreadById(15).links == List((9, 6), (9, 7)))

  run anItemOfADeletedBranchIsLinkedTest =
    oneHasSpokenAgain
      .then(startSidethread(two, 6))
      .then(deleteBranch(b0))
      .then(addLink(15, 9, 7))
      .expect(sidethreadById(15).links == List((9, 6), (9, 7)))
}
