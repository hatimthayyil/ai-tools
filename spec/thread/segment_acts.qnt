// The act that adds a segment to a stack: Open a segment.
//
// It has a condition, `canOpenSegment`, which says when it is possible, and a
// change, which gives the sessions and the thread after it.
module segment_acts {
  import turn.Id from "./turn"
  import turn.Item from "./turn"
  import session.Session from "./session"
  import session.hasANameOfItsOwn from "./session"
  import segment.Open from "./segment"
  import branch.Stack from "./branch"
  import branch.hasOpenSegment from "./branch"
  import list.beginsWith from "./list"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import sessions_and_thread.sessionById from "./sessions_and_thread"
  import sessions_and_thread.withStack from "./sessions_and_thread"
  import sessions_and_thread.withTurns from "./sessions_and_thread"
  import thread_segments.isNamedIn from "./thread_segments"
  import thread_segments.turnsOutside from "./thread_segments"

  // Whether the last segment of a stack names this session.
  pure def isNamedLastIn(session: Session, stack: Stack): bool =
    stack.length() > 0 and stack[stack.length() - 1].sessionId == session.id

  // Whether a session is this known one, with nothing changed but for turns
  // that may have come after the known ones.
  pure def goesOnFrom(session: Session, known: Session): bool = and {
    { ...session, turns: known.turns } == known,
    session.turns.beginsWith(known.turns),
  }

  // Open a segment: On one of a thread's branches, if its stack has no open
  // segment: adds an open segment to the end of the stack. Its session is one
  // that no segment of the thread names, or the one that the last segment of
  // the stack names. The segment holds the turns of that session that are in no
  // segment, and one new turn, which holds one item. The new turn is added to
  // the end of the session.
  //
  // A session that no segment names is given with the turns that it already
  // has, if any. This act adds it to the sessions. One that goes on is given
  // with the turns that the thread has of it, and after them those that wait in
  // the harness, if any: said after a fold, or while the branch was deleted.
  // That the ids of turns that come in are new, and those of their items, is
  // not checked, as with every new id.
  //
  // That no other session has its harness and name is asked because the
  // definition of Session says it.
  //
  // The spec knows one thread. Whether another thread has the session is not
  // asked.
  pure def canOpenSegment(before: SessionsAndThread, name: str,
      session: Session): bool = and {
    before.thread.branches.keys().contains(name),
    not(hasOpenSegment(before.thread.branches.get(name).stack)),
    or {
      not(session.isNamedIn(before.thread)),
      and {
        session.isNamedLastIn(before.thread.branches.get(name).stack),
        session.goesOnFrom(before.sessions.sessionById(session.id)),
      },
    },
    session.hasANameOfItsOwn(before.sessions),
  }

  pure def openSegment(before: SessionsAndThread, name: str, session: Session,
      segmentId: Id, turnId: Id, first: Item): SessionsAndThread = {
    pure val turn = { id: turnId, items: List(first) }
    pure val segment = {
      id: segmentId,
      sessionId: session.id,
      state: Open,
      turns: session.turnsOutside(before.thread).append(turn),
    }
    pure val stack = before.thread.branches.get(name).stack
    {
      sessions:
        before.sessions.withTurns(session, session.turns.append(turn)),
      thread: before.thread.withStack(name, stack.append(segment)),
    }
  }
}
