// The sessions and the thread beside them.
//
// The sessions are those of the harnesses, whether or not the thread has a
// segment of them. The harness's operations change the sessions, and the
// thread's operations change the thread, so no operation changes both. In
// between, the thread may be behind: a session may hold what the thread has no
// copy of yet.
module sessions_and_thread {
  import session.Session from "./session"
  import thread.Thread from "./thread"

  // The sessions and the thread as one value, for the rules about both.
  type SessionsAndThread = { sessions: Set[Session], thread: Thread }
}
