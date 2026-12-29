// The operations that take in what the harness wrote: Open a segment and Sync.
// They read the sessions and change the thread.
//
// Each operation has a condition, `can...`, which says when it is possible, and
// a change, which gives the thread after it.
module segment_operations {
  import turn.Id from "./turn"
  import turn.Open from "./turn"
  import session.Session from "./session"
  import session.hasSession from "./session"
  import session.sessionById from "./session"
  import branch.Stack from "./branch"
  import branch.branchById from "./branch"
  import branch.hasBranch from "./branch"
  import branch.hasOpenSegment from "./branch"
  import thread.Thread from "./thread"
  import thread.withBranch from "./thread"
  import list.lastOf from "./list"
  import thread_segments.asSyncWouldMakeIt from "./thread_segments"
  import thread_segments.copiesOfTheRest from "./thread_segments"
  import thread_segments.isAllIn from "./thread_segments"
  import thread_segments.isNamedIn from "./thread_segments"
  import thread_segments.openSegmentById from "./thread_segments"
  import thread_segments.openSegmentsOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import thread_segments.withSegment from "./thread_segments"

  // Open a segment: On one of a thread's branches, if its stack has no open
  // segment: adds an open segment to the end of the stack. If the stack was
  // empty, its session is one that no other segment of the thread names. If
  // not, its session is the one that the segment before it names; or, if every
  // turn of that session has a copy in the thread, one that no other segment of
  // the thread names. The new segment holds a whole copy of each turn of its
  // session that no other segment of the thread has a copy of, in the session's
  // order; there may be none.
  //
  // Before the operation the new segment is not there, so every segment of the
  // thread is another one.
  //
  // The spec knows one thread. Whether another thread has the session is not
  // asked.
  //
  // Nor is it asked whether the session is a subagent's: the sessions do not
  // tell. Such a session, once it has spoken on a branch, can never become a
  // sidethread, as a segment names it for good. So the code, which knows a
  // subagent's session, must not open one on a branch.
  pure def canOpenSegment(sessions: Set[Session], thread: Thread, branchId: Id,
      sessionId: Id): bool = and {
    thread.branches.hasBranch(branchId),
    sessions.hasSession(sessionId),
    not(hasOpenSegment(thread.branches.branchById(branchId).stack)),
    mayComeNextOn(thread.branches.branchById(branchId).stack, sessions, thread,
      sessionId),
  }

  // Whether the session with this id may be the session of a new segment, at
  // the end of a stack of this thread.
  pure def mayComeNextOn(stack: Stack, sessions: Set[Session], thread: Thread,
      sessionId: Id): bool =
    if (stack.length() == 0) not(sessionId.isNamedIn(thread))
    else or {
      sessionId == lastOf(stack).sessionId,
      and {
        sessions.sessionById(lastOf(stack).sessionId).isAllIn(thread),
        not(sessionId.isNamedIn(thread)),
      },
    }

  pure def openSegment(sessions: Set[Session], thread: Thread, branchId: Id,
      sessionId: Id, segmentId: Id): Thread = {
    pure val branch = thread.branches.branchById(branchId)
    pure val segment = {
      id: segmentId,
      sessionId: sessionId,
      state: Open,
      turns: sessions.sessionById(sessionId)
        .copiesOfTheRest(segmentsOf(thread)),
    }
    thread.withBranch({ ...branch, stack: branch.stack.append(segment) })
  }

  // Sync: On an open segment of a thread: makes its turns whole copies of those
  // turns of its session that no other segment of the thread has a copy of, in
  // the session's order.
  //
  // The segment is a branch's or a sidethread's. The operation does not ask
  // which. It is possible also when there is nothing to take in.
  pure def canSync(thread: Thread, segmentId: Id): bool =
    openSegmentsOf(thread).exists(open => open.id == segmentId)

  pure def sync(sessions: Set[Session], thread: Thread,
      segmentId: Id): Thread =
    thread.withSegment(
      openSegmentById(thread, segmentId).asSyncWouldMakeIt(sessions, thread))
}
