// Known paths through Open a segment, Add a turn and Add an item, and what
// they do to the sessions.
//
// Ids are given in order, so each is known: a new session has one, its turns
// from before have the next, if there are any, and then come the segment that
// it opens and the new turn. Turns that waited have the ids before the segment
// that takes them in.
module segment_acts_test {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"
  import segment.Ended from "./segment"
  import segment.Open from "./segment"
  import sessions_and_thread.sessionById from "./sessions_and_thread"
  import machine(BRANCH_NAMES = Set("a", "b")).* from "./machine"

  // The turns of each session, by the session's id.
  val turnsBySession: Id -> List[Turn] =
    sessions.map(session => session.id)
      .mapBy(id => sessions.sessionById(id).turns)

  // Branch a has landed segment 4, so branch b is behind the tip when it opens
  // segment 8. Its base stays.
  run aSegmentOpensBehindTheTipTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(landBranch("a"))
      .then(openSegment("b"))
      .expect(thread.trunk.length() == 1)
      .expect(thread.branches.get("b").base == 0)
      .expect(thread.branches.get("b").stack == List(
        { id: 8, sessionId: 7, state: Open, turns: List(newTurn(9)) }))

  // Session 2 has turns 3 and 5 from before. Segment 7 holds them, and the new
  // turn 8 after them. Segment 10, which the session opens after the fold,
  // holds only the new turn 11.
  run aSessionComesInWholeTest =
    init
      .then(startBranch("a"))
      .then(openSegmentWith("a", newSession("claude", "one", 2)))
      .then(foldBranch("a"))
      .then(openSegmentWith("a", sessions.sessionById(2)))
      .expect(thread.branches.get("a").stack == List(
        {
          id: 7,
          sessionId: 2,
          state: Ended,
          turns: List(newTurn(3), newTurn(5), newTurn(8)),
        },
        { id: 10, sessionId: 2, state: Open, turns: List(newTurn(11)) }))
      .expect(turnsBySession == Map(
        2 -> List(newTurn(3), newTurn(5), newTurn(8), newTurn(11))))

  // Two sessions have the same name, from two harnesses.
  run twoHarnessesGiveOneNameTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegmentWith("a", newSession("claude", "one", 0)))
      .then(openSegmentWith("b", newSession("codex", "one", 0)))
      .expect(sessions.map(session => (session.harness, session.name))
        == Set(("claude", "one"), ("codex", "one")))

  // Session 2 has segment 3. After the fold it goes on in segment 6.
  run aSessionGoesOnAfterAFoldTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(openSegmentWith("a", sessions.sessionById(2)))
      .expect(thread.branches.get("a").stack == List(
        { id: 3, sessionId: 2, state: Ended, turns: List(newTurn(4)) },
        { id: 6, sessionId: 2, state: Open, turns: List(newTurn(7)) }))
      .expect(turnsBySession == Map(2 -> List(newTurn(4), newTurn(7))))

  // Branch a comes back under another name, and is still the branch of session
  // 2. The session goes on in segment 6.
  run aSessionGoesOnAfterARestoreTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(deleteBranch("a"))
      .then(restoreBranch("a", "b"))
      .then(openSegmentWith("b", sessions.sessionById(2)))
      .expect(thread.branches.get("b").stack == List(
        { id: 3, sessionId: 2, state: Ended, turns: List(newTurn(4)) },
        { id: 6, sessionId: 2, state: Open, turns: List(newTurn(7)) }))
      .expect(turnsBySession == Map(2 -> List(newTurn(4), newTurn(7))))

  // After the fold session 2 gets turns 6 and 8 in the harness. When it goes
  // on, segment 10 takes them in, with the new turn 11 after them.
  run waitingTurnsComeInAfterAFoldTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(foldBranch("a"))
      .then(openSegmentWith("a",
        sessions.sessionById(2).withWaitingTurns(2)))
      .expect(thread.branches.get("a").stack == List(
        { id: 3, sessionId: 2, state: Ended, turns: List(newTurn(4)) },
        {
          id: 10,
          sessionId: 2,
          state: Open,
          turns: List(newTurn(6), newTurn(8), newTurn(11)),
        }))
      .expect(turnsBySession == Map(
        2 -> List(newTurn(4), newTurn(6), newTurn(8), newTurn(11))))

  // The same, with the turns written while the branch was deleted.
  run waitingTurnsComeInAfterARestoreTest =
    init
      .then(startBranch("a"))
      .then(openSegment("a"))
      .then(deleteBranch("a"))
      .then(restoreBranch("a", "a"))
      .then(openSegmentWith("a",
        sessions.sessionById(2).withWaitingTurns(2)))
      .expect(thread.branches.get("a").stack == List(
        { id: 3, sessionId: 2, state: Ended, turns: List(newTurn(4)) },
        {
          id: 10,
          sessionId: 2,
          state: Open,
          turns: List(newTurn(6), newTurn(8), newTurn(11)),
        }))
      .expect(turnsBySession == Map(
        2 -> List(newTurn(4), newTurn(6), newTurn(8), newTurn(11))))

  // Session 3 has segment 4, on branch a. Session 7 has segment 8, on branch b.
  // Segment 4 gets turn 11, and that turn gets item 13.
  run onlyTheNamedSessionGrowsTest =
    init
      .then(startBranch("a"))
      .then(startBranch("b"))
      .then(openSegment("a"))
      .then(openSegment("b"))
      .then(addTurn(4))
      .expect(turnsBySession == Map(
        3 -> List(newTurn(5), newTurn(11)),
        7 -> List(newTurn(9))))
      .then(addItem(4))
      .expect(turnsBySession == Map(
        3 -> List(newTurn(5),
          { id: 11, items: List(newItem(12), newItem(13)) }),
        7 -> List(newTurn(9))))
}
