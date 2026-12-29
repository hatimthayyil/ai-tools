// Known paths through the harness's operations. Ids are given in order, so each
// is known: session `one` has 1.
module harness_operations_test {
  import turn.Ended from "./turn"
  import turn.Open from "./turn"
  import session.sessionById from "./session"
  import thread_operations.newThread from "./thread_operations"
  import machine(MOST_BRANCHES = 0, MOST_SESSIONS = 2).* from "./machine"

  pure val one = 1

  run aSessionBeginsSilentTest =
    init
      .then(beginSession("claude", "one"))
      .expect(sessions
        == Set({ id: 1, harness: "claude", key: "one", turns: List() }))

  // A turn begins with one item, takes more, and is ended. The next one comes
  // after it.
  run aSessionSpeaksTest =
    init
      .then(beginSession("claude", "one"))
      .then(beginTurn(one))
      .expect(sessions.sessionById(one).turns == List(turnOf(Open, 2, 1)))
      .then(addItem(one))
      .expect(sessions.sessionById(one).turns == List(turnOf(Open, 2, 2)))
      .then(endTurn(one))
      .expect(sessions.sessionById(one).turns == List(turnOf(Ended, 2, 2)))
      .then(beginTurn(one))
      .then(addItem(one))
      .expect(sessions.sessionById(one).turns
        == List(turnOf(Ended, 2, 2), turnOf(Open, 5, 2)))

  // The key is of the harness: two harnesses may give the same one.
  run twoHarnessesGiveOneKeyTest =
    init
      .then(beginSession("claude", "one"))
      .then(beginSession("codex", "one"))
      .expect(sessions.map(session => (session.harness, session.key))
        == Set(("claude", "one"), ("codex", "one")))

  // Each operation is on one session. The other stays as it is, and so does the
  // thread.
  run onlyTheNamedSessionGrowsTest =
    init
      .then(beginSession("claude", "one"))
      .then(beginSession("claude", "two"))
      .then(beginTurn(2))
      .then(beginTurn(one))
      .then(addItem(one))
      .then(endTurn(one))
      .expect(sessions.sessionById(one).turns == List(turnOf(Ended, 5, 2)))
      .expect(sessions.sessionById(2).turns == List(turnOf(Open, 3, 1)))
      .expect(thread == newThread(0))
}
