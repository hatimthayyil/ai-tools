// The operations are refused where their conditions do not hold.
//
// Every path begins with three sessions, `one`, `two` and `three`, and two
// branches, `b0` and `b1`. Each session has said one turn, which is ended:
// session one said item 3, session two item 6, and session three item 9. Ids
// are given in order, so each is known: the next one is 12.
module refusal_test {
  import turn.Id from "./turn"
  import machine(MOST_BRANCHES = 2, MOST_SESSIONS = 3).* from "./machine"

  pure val one = 1
  pure val two = 4
  pure val three = 7
  pure val b0 = 10
  pure val b1 = 11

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
      .then(endTurn(one))
      .then(endTurn(two))
      .then(endTurn(three))

  // The harness's operations.

  // One harness session cannot be there twice, under two ids.
  run beginASessionWithATakenKeyTest =
    begin
      .then(beginSession("claude", "one").fail())

  run beginATurnWhileOneIsOpenTest =
    begin
      .then(beginTurn(one))
      .then(beginTurn(one).fail())

  run beginATurnInNoSessionTest =
    begin
      .then(beginTurn(100).fail())

  // Nothing is added to a turn after its end.
  run addAnItemToAnEndedTurnTest =
    begin
      .then(addItem(one).fail())

  run addAnItemToASessionWithNoTurnsTest =
    begin
      .then(beginSession("codex", "one"))
      .then(addItem(12).fail())

  run addAnItemInNoSessionTest =
    begin
      .then(addItem(100).fail())

  run endATurnTwiceTest =
    begin
      .then(endTurn(one).fail())

  run endATurnInASessionWithNoTurnsTest =
    begin
      .then(beginSession("codex", "one"))
      .then(endTurn(12).fail())

  run endATurnInNoSessionTest =
    begin
      .then(endTurn(100).fail())

  // Operations on a branch that is not one of the thread's branches: there is
  // none with this id, or it is a deleted one.

  run renameWithoutABranchTest = begin.then(renameBranch(100, "x").fail())
  run openWithoutABranchTest = begin.then(openSegment(100, one).fail())
  run foldWithoutABranchTest = begin.then(foldBranch(100).fail())
  run landWithoutABranchTest = begin.then(landBranch(100).fail())
  run deleteWithoutABranchTest = begin.then(deleteBranch(100).fail())
  run restoreWithoutABranchTest = begin.then(restoreBranch(100).fail())

  run b0IsDeleted = begin.then(deleteBranch(b0))
  run renameADeletedBranchTest = b0IsDeleted.then(renameBranch(b0, "x").fail())
  run openOnADeletedBranchTest = b0IsDeleted.then(openSegment(b0, one).fail())
  run foldADeletedBranchTest = b0IsDeleted.then(foldBranch(b0).fail())
  run landADeletedBranchTest = b0IsDeleted.then(landBranch(b0).fail())
  run deleteADeletedBranchTest = b0IsDeleted.then(deleteBranch(b0).fail())

  run restoreABranchThatIsNotDeletedTest =
    b0IsDeleted
      .then(restoreBranch(b1).fail())

  run restoreABranchTwiceTest =
    b0IsDeleted
      .then(restoreBranch(b0))
      .then(restoreBranch(b0).fail())

  // Open a segment.

  // The spec's sessions are made by the harness alone. A session that is not
  // there cannot be given as a new one.
  run openWithASessionThatIsNotThereTest =
    begin
      .then(openSegment(b0, 100).fail())

  // Session one has the open segment 12, on branch b0.
  run oneIsOpenOnB0 = begin.then(openSegment(b0, one))

  run openASecondSegmentTest =
    oneIsOpenOnB0
      .then(openSegment(b0, two).fail())

  run openTheSameSessionAgainTest =
    oneIsOpenOnB0
      .then(openSegment(b0, one).fail())

  run openWithASessionThatIsOpenElsewhereTest =
    oneIsOpenOnB0
      .then(openSegment(b1, one).fail())

  // A session with no turns takes its place on a branch too.
  run openWithASilentSessionThatIsOpenElsewhereTest =
    begin
      .then(beginSession("codex", "one"))
      .then(openSegment(b0, 12))
      .then(openSegment(b1, 12).fail())

  // Segment 12, of session one, is ended.
  run oneIsFoldedOnB0 = oneIsOpenOnB0.then(foldBranch(b0))

  run openOnAnotherBranchAfterAFoldTest =
    oneIsFoldedOnB0
      .then(openSegment(b1, one).fail())

  // Words that no segment has do not open another branch to the session.
  run openOnAnotherBranchWithATurnOutsideTest =
    oneIsFoldedOnB0
      .then(beginTurn(one))
      .then(openSegment(b1, one).fail())

  // Nor does a stack that is not empty, whose own session is all in.
  run openOnAnotherBranchThatHasASegmentTest =
    oneIsFoldedOnB0
      .then(openSegment(b1, two))
      .then(foldBranch(b1))
      .then(openSegment(b1, one).fail())

  // A land closes the session, on its own branch too.
  run openAfterALandTest =
    oneIsFoldedOnB0
      .then(landBranch(b0))
      .then(openSegment(b0, one).fail())

  run openOnAnotherBranchAfterALandTest =
    oneIsFoldedOnB0
      .then(landBranch(b0))
      .then(openSegment(b1, one).fail())

  // A newer session closes the older one, for good.
  run openAfterANewerSessionTest =
    oneIsFoldedOnB0
      .then(openSegment(b0, two))
      .then(foldBranch(b0))
      .then(openSegment(b0, one).fail())

  // Session one has a turn outside the thread. No newer session is let in, open
  // turn or ended one.
  run openANewerSessionWithAnOpenTurnOutsideTest =
    oneIsFoldedOnB0
      .then(beginTurn(one))
      .then(openSegment(b0, two).fail())

  run openANewerSessionWithAnEndedTurnOutsideTest =
    oneIsFoldedOnB0
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(openSegment(b0, two).fail())

  // It is the last session of the stack that is asked about. Here session one
  // is all in, and session two has a turn outside.
  run twoCameAfterOneAndHasATurnOutside =
    oneIsFoldedOnB0
      .then(openSegment(b0, two))
      .then(foldBranch(b0))
      .then(beginTurn(two))

  run openAThirdSessionWithATurnOfTheSecondOutsideTest =
    twoCameAfterOneAndHasATurnOutside
      .then(openSegment(b0, three).fail())

  // A deleted branch keeps its session. In the next four tests branch b0, with
  // segment 12 of session one, is deleted.
  run oneIsDeletedWithB0 = oneIsFoldedOnB0.then(deleteBranch(b0))

  run openOnAnotherBranchAfterADeleteTest =
    oneIsDeletedWithB0
      .then(openSegment(b1, one).fail())

  // The new branch has the name of the deleted one, and is another branch.
  run openOnANewBranchOfTheSameNameTest =
    oneIsDeletedWithB0
      .then(startBranch("first"))
      .then(openSegment(13, one).fail())

  // Branch b1 was deleted too, and is restored alone.
  run openOnAnotherRestoredBranchTest =
    oneIsDeletedWithB0
      .then(deleteBranch(b1))
      .then(restoreBranch(b1))
      .then(openSegment(b1, one).fail())

  // Branch b0 is restored. Session one is still only on it.
  run openOnAnotherBranchAfterARestoreTest =
    oneIsDeletedWithB0
      .then(restoreBranch(b0))
      .then(openSegment(b1, one).fail())

  // Sync.

  run syncNoSegmentTest = begin.then(sync(100).fail())

  run syncAnEndedSegmentTest =
    oneIsFoldedOnB0
      .then(beginTurn(one))
      .then(sync(12).fail())

  // The stack has an open segment again. The ended one takes nothing.
  run syncAnEndedSegmentUnderAnOpenOneTest =
    oneIsFoldedOnB0
      .then(beginTurn(one))
      .then(openSegment(b0, one))
      .then(sync(12).fail())

  run syncALandedSegmentTest =
    oneIsFoldedOnB0
      .then(landBranch(b0))
      .then(beginTurn(one))
      .then(sync(12).fail())

  // Fold and Delete, which have one condition.

  // In the first two tests the thread has seen the open turn. In the other two
  // it is behind: by an ended turn, and by the end of a turn.
  run oneIsInATurn = oneIsOpenOnB0.then(beginTurn(one)).then(syncBranch(b0))

  run foldInsideATurnTest = oneIsInATurn.then(foldBranch(b0).fail())
  run deleteInsideATurnTest = oneIsInATurn.then(deleteBranch(b0).fail())

  run oneIsAheadByATurn = oneIsOpenOnB0.then(beginTurn(one)).then(endTurn(one))

  run foldBehindByATurnTest = oneIsAheadByATurn.then(foldBranch(b0).fail())
  run deleteBehindByATurnTest = oneIsAheadByATurn.then(deleteBranch(b0).fail())

  run foldBehindByATurnsEndTest =
    oneIsInATurn
      .then(endTurn(one))
      .then(foldBranch(b0).fail())
  run deleteBehindByATurnsEndTest =
    oneIsInATurn
      .then(endTurn(one))
      .then(deleteBranch(b0).fail())

  // A silent session was attached and has spoken since. Its segment holds no
  // turn, but it is not as Sync would make it.
  run aSilentSessionHasSpoken =
    begin
      .then(beginSession("codex", "one"))
      .then(openSegment(b0, 12))
      .then(beginTurn(12))

  run foldASegmentThatIsNoLongerSilentTest =
    aSilentSessionHasSpoken.then(foldBranch(b0).fail())
  run deleteASegmentThatIsNoLongerSilentTest =
    aSilentSessionHasSpoken.then(deleteBranch(b0).fail())

  // Land.

  run landWithAnOpenSegmentTest =
    oneIsOpenOnB0
      .then(landBranch(b0).fail())

  // The last session has a turn outside the thread, open or ended.
  run landWithAnOpenTurnOutsideTest =
    oneIsFoldedOnB0
      .then(beginTurn(one))
      .then(landBranch(b0).fail())

  run landWithAnEndedTurnOutsideTest =
    oneIsFoldedOnB0
      .then(beginTurn(one))
      .then(endTurn(one))
      .then(landBranch(b0).fail())

  run landWithATurnOfTheSecondSessionOutsideTest =
    twoCameAfterOneAndHasATurnOutside
      .then(landBranch(b0).fail())

  // Start a sidethread. Item 3, of session one, is the sender.

  run startASidethreadWithoutASenderTest =
    oneIsOpenOnB0
      .then(startSidethread(two, 100).fail())

  // Item 9 has been said in session three, but no segment has it.
  run sendFromOutsideTheThreadTest =
    oneIsOpenOnB0
      .then(startSidethread(two, 9).fail())

  // The first item of the sidethread cannot be its own sender.
  run sendFromItselfTest =
    oneIsOpenOnB0
      .then(startSidethread(two, 6).fail())

  run startASidethreadWithASessionThatIsNotThereTest =
    oneIsOpenOnB0
      .then(startSidethread(100, 3).fail())

  // The subagent has begun, and has no brief yet.
  run startASidethreadWithASilentSessionTest =
    oneIsOpenOnB0
      .then(beginSession("codex", "one"))
      .then(startSidethread(13, 3).fail())

  // In the next six tests a segment of the thread names the session. It is
  // open, ended, landed, in a deleted branch, open with no turns, and a
  // sidethread's. The sender is another session's item.
  run startASidethreadWithAnOpenSessionTest =
    oneIsOpenOnB0
      .then(openSegment(b1, two))
      .then(startSidethread(one, 6).fail())

  run startASidethreadWithAFoldedSessionTest =
    oneIsFoldedOnB0
      .then(openSegment(b1, two))
      .then(startSidethread(one, 6).fail())

  run startASidethreadWithALandedSessionTest =
    oneIsFoldedOnB0
      .then(landBranch(b0))
      .then(openSegment(b1, two))
      .then(startSidethread(one, 6).fail())

  run startASidethreadWithADeletedSessionTest =
    oneIsDeletedWithB0
      .then(openSegment(b1, two))
      .then(startSidethread(one, 6).fail())

  // The session has spoken since its segment was opened.
  run startASidethreadWithASessionThatWasAttachedSilentTest =
    oneIsOpenOnB0
      .then(beginSession("codex", "one"))
      .then(openSegment(b1, 13))
      .then(beginTurn(13))
      .then(startSidethread(13, 3).fail())

  // Sidethread 13, with segment 14, is of session two. The link is of items 6
  // and 3.
  run twoIsASidethread = oneIsOpenOnB0.then(startSidethread(two, 3))

  run startASidethreadWithTheSessionOfAnotherTest =
    twoIsASidethread
      .then(startSidethread(two, 3).fail())

  // A sidethread's session does not open on a branch.
  run openWithTheSessionOfASidethreadTest =
    twoIsASidethread
      .then(openSegment(b1, two).fail())

  // Add a link. Session two has a second item, 16, in turn 15.

  run twoHasTwoItems =
    twoIsASidethread
      .then(beginTurn(two))
      .then(sync(14))

  run linkTwoItemsInsideTest = twoHasTwoItems.then(addLink(13, 6, 16).fail())
  run linkTwoItemsOutsideTest =
    twoHasTwoItems
      .then(openSegment(b1, three))
      .then(addLink(13, 3, 9).fail())

  // Item 9 has been said in session three, but no segment has it.
  run linkAnItemOutsideTheThreadTest =
    twoHasTwoItems
      .then(addLink(13, 16, 9).fail())

  // Item 16 has been said in session two, but the sidethread does not have it
  // yet.
  run linkAnItemThatIsNotCopiedYetTest =
    twoIsASidethread
      .then(beginTurn(two))
      .then(addLink(13, 16, 3).fail())

  run linkInASidethreadThatIsNotThereTest =
    twoHasTwoItems
      .then(addLink(100, 16, 3).fail())

  // The link from the start.
  run linkTwoItemsAgainTest =
    twoHasTwoItems
      .then(addLink(13, 6, 3).fail())

  // The link is the second of three.
  run linkTwoItemsAgainAmongOthersTest =
    twoHasTwoItems
      .then(openSegment(b1, three))
      .then(addLink(13, 16, 3))
      .then(addLink(13, 16, 9))
      .then(addLink(13, 16, 3).fail())

  // Sidethread 17, of session three, has the link of items 9 and 6. The same
  // two cannot be linked again from the other side, in sidethread 13.
  run linkTwoItemsAgainInTheOtherSidethreadTest =
    twoHasTwoItems
      .then(startSidethread(three, 6))
      .then(addLink(13, 6, 9).fail())
}
