// The harness's operations on a session: Begin a session, Begin a turn, Add an
// item and End the turn. They change sessions, and no thread. We read them from
// the harness's files; we do not cause them.
//
// Three things are assumed of every harness, and the operations of a thread
// rest on them: a session holds only what was said in it, and not what the
// harness copied into its file from elsewhere; each turn is ended at some time;
// and nothing is added to a turn after its end.
//
// The first and the third hold here by the operations themselves:
//
// - A turn and an item come into a session only by Begin a turn and Add an
//   item, which make them new. No operation takes them from another session.
//   The rule `anItemIsInOneTurn` says so.
// - Add an item asks that the turn is open, and no operation opens a turn
//   again. The rule `anEndedTurnNeverChanges` says so.
//
// The second stays an assumption. It says that something happens at some time,
// and a rule can only say what is never so. No operation forces a turn to end,
// and a run may stop before it does. While a turn is open, the branch that has
// a copy of it can neither fold, land nor be deleted, and nothing opens on it:
// `aTurnThatNeverEndsTest` in `walk_test.qnt` shows this. The observation
// `aTurnEndedThatAFoldWaitedFor` in `machine_changes.qnt` counts the runs in
// which such a turn does end.
//
// Each operation has a condition, `can...`, which says when it is possible, and
// a change, which gives the sessions after it.
module harness_operations {
  import turn.Ended from "./turn"
  import turn.Id from "./turn"
  import turn.Item from "./turn"
  import turn.Open from "./turn"
  import turn.Turn from "./turn"
  import session.Harness from "./session"
  import session.Session from "./session"
  import session.hasSession from "./session"
  import session.sessionById from "./session"
  import list.lastOf from "./list"
  import list.withoutLast from "./list"

  // Whether the last turn of a session is open. A session with no turns has
  // none.
  pure def isInATurn(session: Session): bool =
    session.turns.length() > 0 and lastOf(session.turns).state == Open

  // The sessions with other turns in the one with this id.
  pure def withTurns(sessions: Set[Session], sessionId: Id,
      turns: List[Turn]): Set[Session] =
    sessions.map(session =>
      if (session.id == sessionId) { ...session, turns: turns } else session)

  // Begin a session: Makes a session with a harness, a key that no other
  // session of that harness has, and no turns.
  pure def canBeginSession(sessions: Set[Session], harness: Harness,
      key: str): bool =
    not(sessions.exists(other =>
      other.harness == harness and other.key == key))

  pure def beginSession(sessions: Set[Session], id: Id, harness: Harness,
      key: str): Set[Session] =
    sessions.union(
      Set({ id: id, harness: harness, key: key, turns: List() }))

  // Begin a turn: Adds an open turn to the end of a session whose last turn, if
  // there is one, has ended. The turn holds one item.
  pure def canBeginTurn(sessions: Set[Session], sessionId: Id): bool = and {
    sessions.hasSession(sessionId),
    not(isInATurn(sessions.sessionById(sessionId))),
  }

  pure def beginTurn(sessions: Set[Session], sessionId: Id, turnId: Id,
      first: Item): Set[Session] = {
    pure val turn = { id: turnId, state: Open, items: List(first) }
    sessions.withTurns(sessionId,
      sessions.sessionById(sessionId).turns.append(turn))
  }

  // Add an item: Adds an item to the end of the last turn of a session, if that
  // turn is open.
  pure def canAddItem(sessions: Set[Session], sessionId: Id): bool = and {
    sessions.hasSession(sessionId),
    isInATurn(sessions.sessionById(sessionId)),
  }

  pure def addItem(sessions: Set[Session], sessionId: Id,
      added: Item): Set[Session] = {
    pure val turns = sessions.sessionById(sessionId).turns
    pure val grown =
      { ...lastOf(turns), items: lastOf(turns).items.append(added) }
    sessions.withTurns(sessionId, withoutLast(turns).append(grown))
  }

  // End the turn: Ends the last turn of a session, if it is open.
  pure def canEndTurn(sessions: Set[Session], sessionId: Id): bool = and {
    sessions.hasSession(sessionId),
    isInATurn(sessions.sessionById(sessionId)),
  }

  pure def endTurn(sessions: Set[Session], sessionId: Id): Set[Session] = {
    pure val turns = sessions.sessionById(sessionId).turns
    pure val ended = { ...lastOf(turns), state: Ended }
    sessions.withTurns(sessionId, withoutLast(turns).append(ended))
  }
}
