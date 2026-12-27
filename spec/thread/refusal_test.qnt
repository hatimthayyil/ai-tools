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
}
