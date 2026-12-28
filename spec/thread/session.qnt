// A session: one continuous context, which belongs to a harness.
module session {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"

  // Harness: A program that runs the assistant.
  type Harness = str

  // Session: An id, a harness, a key given by that harness, and an ordered list
  // of turns. No other session has the same harness and key. Only its last turn
  // may be open.
  type Session = { id: Id, harness: Harness, key: str, turns: List[Turn] }

  // Whether one of these sessions has this id.
  pure def hasSession(sessions: Set[Session], id: Id): bool =
    sessions.exists(session => session.id == id)

  // The session with this id. There must be one.
  pure def sessionById(sessions: Set[Session], id: Id): Session =
    sessions.filter(session => session.id == id).getOnlyElement()
}
