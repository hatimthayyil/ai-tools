// The acts are refused where their conditions do not hold.
//
// Ids are given in order, so each is known: branch a has 1, and the first
// segment that it opens has 3, unless branch b was started before.
module refusal_test {
  import sessions_and_thread.sessionById from "./sessions_and_thread"
  import machine(BRANCH_NAMES = Set("a")).* from "./machine"

  run startWithAUsedNameTest =
    init
      .then(startBranch("a"))
      .then(startBranch("a").fail())

  run openASecondSegmentTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(openSegment("a").fail())

  // Session 3 is writing to the open segment of branch a.
  run openWithASessionThatIsOpenElsewhereTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("a"))
      .then(openSegmentWith("b", sessions.sessionById(3)).fail())

  // The same session, given without its turns.
  run openWithAnOpenSessionAsIfNewTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("a"))
      .then(openSegmentWith("b", { ...sessions.sessionById(3), turns: List() })
        .fail())

  // Session 2 has two turns. It is given as it was with only the first.
  run openWithASessionAsItWasBeforeTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(addTurn(3))
      .then(foldBranch("a"))
      .then(openSegmentWith("a", { ...sessions.sessionById(2),
        turns: sessions.sessionById(2).turns.slice(0, 1) }).fail())

  // One harness session cannot come in twice, under two ids. The new session
  // has the harness and the name of session 3.
  run openWithATakenNameTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("a"))
      .then(openSegmentWith("b",
        newSession("claude", sessions.sessionById(3).name, 0)).fail())

  // Branch a has segment 4, of session 3. It is ended.
  run aSessionHasAFoldedSegment =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("a"))
      .then(foldBranch("a"))

  run openOnAnotherBranchAfterAFoldTest =
    aSessionHasAFoldedSegment
      .then(openSegmentWith("b", sessions.sessionById(3)).fail())

  // Turns that wait do not open another branch to the session.
  run openOnAnotherBranchWithWaitingTurnsTest =
    aSessionHasAFoldedSegment
      .then(openSegmentWith("b",
        sessions.sessionById(3).withWaitingTurns(2)).fail())

  // In the next two tests session 3 is not given as the thread has it: under
  // another name, and with other turns in place of its own.
  run openUnderAnotherNameTest =
    aSessionHasAFoldedSegment
      .then(openSegmentWith("a",
        { ...sessions.sessionById(3), name: nextSession.name }).fail())

  run openWithOtherTurnsTest =
    aSessionHasAFoldedSegment
      .then(openSegmentWith("a",
        { ...sessions.sessionById(3), turns: newTurns(nextId, 2) }).fail())

  // In the next two tests a session is given as new, with its own name and with
  // no turns, but with the id of session 3.
  run openOnTheSameBranchWithATakenIdTest =
    aSessionHasAFoldedSegment
      .then(openSegmentWith("a", { ...nextSession, id: 3 }).fail())

  run openOnAnotherBranchWithATakenIdTest =
    aSessionHasAFoldedSegment
      .then(openSegmentWith("b", { ...nextSession, id: 3 }).fail())

  // A land closes the session, on its own branch too.
  run openAfterALandTest =
    aSessionHasAFoldedSegment
      .then(landBranch("a"))
      .then(openSegmentWith("a", sessions.sessionById(3)).fail())

  run openOnAnotherBranchAfterALandTest =
    aSessionHasAFoldedSegment
      .then(landBranch("a"))
      .then(openSegmentWith("b", sessions.sessionById(3)).fail())

  // A newer session closes the older one, for good.
  run openWhileANewerSessionIsOpenTest =
    aSessionHasAFoldedSegment
      .then(openSegment("a"))
      .then(openSegmentWith("a", sessions.sessionById(3)).fail())

  run openAfterANewerSessionTest =
    aSessionHasAFoldedSegment
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(openSegmentWith("a", sessions.sessionById(3)).fail())

  run landWithAnOpenSegmentTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(landBranch("a").fail())

  run addATurnWithNoneOpenTest =
    init
      .then(startBranch("a"))
      .then(addTurn(3).fail())

  run addATurnAfterAFoldTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(addTurn(3).fail())

  run addAnItemWithNoneOpenTest =
    init
      .then(startBranch("a"))
      .then(addItem(3).fail())

  run foldWithoutABranchTest =
    init
      .then(foldBranch("a").fail())

  run deleteWithoutABranchTest =
    init
      .then(deleteBranch("a").fail())

  run restoreUnderAUsedNameTest =
    init
      .then(startBranch("a"))
      .then(deleteBranch("a"))
      .then(startBranch("a"))
      .then(restoreBranch("a", "a").fail())

  // Branch a is deleted. Branch b is not.
  run restoreANameThatNoDeletedBranchHadTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(deleteBranch("a"))
      .then(restoreBranch("b", "c").fail())

  // A deleted branch keeps its session. In the next three tests branch a, with
  // segment 4 of session 3, is deleted.
  run openOnAnotherBranchAfterADeleteTest =
    aSessionHasAFoldedSegment
      .then(deleteBranch("a"))
      .then(openSegmentWith("b", sessions.sessionById(3)).fail())

  // The new branch a has the name of the deleted one, and is another branch.
  run openOnANewBranchOfTheSameNameTest =
    aSessionHasAFoldedSegment
      .then(deleteBranch("a"))
      .then(startBranch("a"))
      .then(openSegmentWith("a", sessions.sessionById(3)).fail())

  // Branch b was deleted too, and is restored alone.
  run openOnAnotherRestoredBranchTest =
    aSessionHasAFoldedSegment
      .then(deleteBranch("a"))
      .then(deleteBranch("b"))
      .then(restoreBranch("b", "b"))
      .then(openSegmentWith("b", sessions.sessionById(3)).fail())

  // Branch a is restored. Session 3 is still only on it.
  run openOnAnotherBranchAfterARestoreTest =
    aSessionHasAFoldedSegment
      .then(deleteBranch("a"))
      .then(restoreBranch("a", "a"))
      .then(openSegmentWith("b", sessions.sessionById(3)).fail())

  run startASidethreadWithoutASenderTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(startSidethread(100).fail())

  // Branch a has items 5 and 6. Sidethread 8, in its segment 9, has items 11
  // and 12.
  run startASidethreadOfTwoItems =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(addItem(3))
      .then(startSidethread(5))
      .then(addItem(9))

  // In the next two tests segment 3 is ended. Segment 9, of the sidethread, is
  // open.
  run addATurnToAnEndedSegmentWhileAnotherIsOpenTest =
    startASidethreadOfTwoItems
      .then(foldBranch("a"))
      .then(addTurn(3).fail())

  run addAnItemToAnEndedSegmentWhileAnotherIsOpenTest =
    startASidethreadOfTwoItems
      .then(foldBranch("a"))
      .then(addItem(3).fail())

  // Session 7 is the sidethread's. The stack of branch a has no open segment.
  run openWithTheSessionOfASidethreadTest =
    startASidethreadOfTwoItems
      .then(foldBranch("a"))
      .then(openSegmentWith("a", sessions.sessionById(7)).fail())

  // In the next five tests a session is given to a new sidethread as new, with
  // its own name and with no turns, but with an id that is taken.
  //
  // Session 2 is open. It is the sender's own.
  run startASidethreadWithAnOpenSessionTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(startSidethreadWith(5, { ...nextSession, id: 2 }).fail())

  // Session 3 has segment 4. The sender, item 10, is in segment 8 of branch b.
  run startASidethreadWithAFoldedSessionTest =
    aSessionHasAFoldedSegment
      .then(openSegment("b"))
      .then(startSidethreadWith(10, { ...nextSession, id: 3 }).fail())

  run startASidethreadWithALandedSessionTest =
    aSessionHasAFoldedSegment
      .then(landBranch("a"))
      .then(openSegment("b"))
      .then(startSidethreadWith(10, { ...nextSession, id: 3 }).fail())

  run startASidethreadWithADeletedSessionTest =
    aSessionHasAFoldedSegment
      .then(deleteBranch("a"))
      .then(openSegment("b"))
      .then(startSidethreadWith(10, { ...nextSession, id: 3 }).fail())

  // Session 7 is of the first sidethread.
  run startASidethreadWithTheSessionOfAnotherTest =
    startASidethreadOfTwoItems
      .then(startSidethreadWith(5, { ...nextSession, id: 7 }).fail())

  // The session has the harness and the name of session 2.
  run startASidethreadWithATakenNameTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(startSidethreadWith(5,
        newSession("claude", sessions.sessionById(2).name, 0)).fail())

  // The session of a sidethread holds only the sidethread's own turns.
  run startASidethreadWithTurnsFromBeforeTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(startSidethreadWith(5, newSession("claude", "two", 2)).fail())

  // In the next three tests the sidethread has an open segment. The sender,
  // item 5, is in an ended one.
  run sendFromAnEndedSegmentTest =
    startASidethreadOfTwoItems
      .then(foldBranch("a"))
      .then(startSidethread(5).fail())

  run sendFromTheTrunkTest =
    startASidethreadOfTwoItems
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .then(startSidethread(5).fail())

  run sendFromADeletedBranchTest =
    startASidethreadOfTwoItems
      .then(deleteBranch("a"))
      .then(startSidethread(5).fail())

  // The stack has an open segment again, but the sender is in the ended one.
  run sendFromAnEndedSegmentUnderAnOpenOneTest =
    startASidethreadOfTwoItems
      .then(foldBranch("a"))
      .then(openSegment("a"))
      .then(startSidethread(5).fail())

  run linkTwoItemsInsideTest =
    startASidethreadOfTwoItems
      .then(addLink(8, 11, 12).fail())

  run linkTwoItemsOutsideTest =
    startASidethreadOfTwoItems
      .then(addLink(8, 5, 6).fail())

  run linkAnItemThatIsNowhereTest =
    startASidethreadOfTwoItems
      .then(addLink(8, 11, 100).fail())

  run linkInASidethreadThatIsNotThereTest =
    startASidethreadOfTwoItems
      .then(addLink(100, 12, 5).fail())

  // The link from the start holds the sender first. A link added later holds
  // the inside item first.
  run linkTwoItemsAgainTest =
    startASidethreadOfTwoItems
      .then(addLink(8, 12, 6))
      .then(addLink(8, 12, 6).fail())

  // The link of items 11 and 5 is the first of two.
  run linkTwoItemsAgainInTheOtherOrderTest =
    startASidethreadOfTwoItems
      .then(addLink(8, 12, 6))
      .then(addLink(8, 11, 5).fail())

  // Sidethread 14 is started from item 11 of sidethread 8. Its link holds that
  // item and its own item 17.
  run linkTwoItemsAgainInTheOtherSidethreadTest =
    startASidethreadOfTwoItems
      .then(startSidethread(11))
      .then(addLink(8, 11, 17).fail())
}
