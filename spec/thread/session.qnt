// A session: one continuous context, which belongs to a harness.
module session {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"

  // Harness: A program that runs the assistant.
  type Harness = str

  // Session: An id, a harness, a name given by that harness, and an ordered
  // list of turns. No other session has the same harness and name.
  type Session = { id: Id, harness: Harness, name: str, turns: List[Turn] }

  // Whether no other of these sessions has the harness and the name of this
  // one. The session itself, with its id, may be among them.
  pure def hasANameOfItsOwn(session: Session, sessions: Set[Session]): bool =
    sessions.forall(other => other.id != session.id implies
      (other.harness, other.name) != (session.harness, session.name))
}
