// The sessions and the thread, which some acts change together.
//
// The sessions are those that have a segment in the thread, each with the turns
// that the thread has of it.
//
// A turn is in its session and in a segment of the thread, so an act that adds
// what is said changes both, in one step.
//
// A harness may write a turn while its session has no open segment. The turn
// waits there, and is not here: Open a segment is given the session with its
// waiting turns, and takes them in. While a segment is open, the delay between
// the harness writing a turn and the thread taking it in is left out.
module sessions_and_thread {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"
  import session.Session from "./session"
  import branch.Stack from "./branch"
  import thread.Thread from "./thread"

  // The sessions, and the thread beside them.
  type SessionsAndThread = { sessions: Set[Session], thread: Thread }

  // The session with this id. There must be one.
  pure def sessionById(sessions: Set[Session], id: Id): Session =
    sessions.filter(session => session.id == id).getOnlyElement()

  // The sessions with this one, holding these turns. It takes the place of the
  // one that has its id, if there is one.
  pure def withTurns(sessions: Set[Session], session: Session,
      turns: List[Turn]): Set[Session] =
    sessions.filter(other => other.id != session.id)
      .union(Set({ ...session, turns: turns }))

  // The thread with the stack of one branch replaced.
  pure def withStack(thread: Thread, name: str, stack: Stack): Thread =
    { ...thread, branches: thread.branches.setBy(name, branch =>
      { ...branch, stack: stack }) }
}
