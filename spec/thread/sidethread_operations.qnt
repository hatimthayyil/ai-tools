// The operations on a thread's sidethreads: Start a sidethread and Add a link.
// Start a sidethread reads the sessions. Both change the thread and no session.
//
// Each operation has a condition, `can...`, which says when it is possible, and
// a change, which gives the thread after it. No operation ends a sidethread's
// segment.
module sidethread_operations {
  import turn.Id from "./turn"
  import turn.Open from "./turn"
  import session.Session from "./session"
  import session.hasSession from "./session"
  import session.sessionById from "./session"
  import sidethread.hasLinkOf from "./sidethread"
  import thread.Thread from "./thread"
  import thread_segments.isNamedIn from "./thread_segments"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import thread_segments.itemIdsOfThread from "./thread_segments"

  // Start a sidethread: Adds a sidethread to a thread. Its count is how many
  // sidethreads the thread had before it. Its segment is open, names a session
  // that no segment of the thread names and that has an item, and holds a whole
  // copy of each of that session's turns. It has one link, which holds the id
  // of that session's first item and the id of an item of another segment of
  // the thread.
  //
  // The other item is the sender: the one that the subagent or fork was sent
  // from. Its segment may be of any kind, open or ended, in a deleted branch
  // too. Before the operation the new segment is not there, so every segment of
  // the thread is another one.
  //
  // A turn has at least one item, so a session has an item when it has a turn.
  pure def canStartSidethread(sessions: Set[Session], thread: Thread,
      sessionId: Id, senderId: Id): bool = and {
    sessions.hasSession(sessionId),
    not(sessionId.isNamedIn(thread)),
    sessions.sessionById(sessionId).turns.length() > 0,
    itemIdsOfThread(thread).contains(senderId),
  }

  pure def startSidethread(sessions: Set[Session], thread: Thread,
      sessionId: Id, senderId: Id, sidethreadId: Id,
      segmentId: Id): Thread = {
    pure val session = sessions.sessionById(sessionId)
    pure val sidethread = {
      id: sidethreadId,
      count: thread.sidethreads.size(),
      segment: {
        id: segmentId,
        sessionId: sessionId,
        state: Open,
        turns: session.turns,
      },
      links: List((session.turns[0].items[0].id, senderId)),
    }
    { ...thread, sidethreads: thread.sidethreads.union(Set(sidethread)) }
  }

  // Add a link: Adds a link to the end of a sidethread's links, if no
  // sidethread of the thread has a link of the same two ids. The link holds the
  // id of an item of the sidethread's segment and the id of an item of another
  // segment of the thread.
  //
  // The other segment may be of any kind, open or ended.
  pure def canAddLink(thread: Thread, sidethreadId: Id, insideId: Id,
      outsideId: Id): bool = and {
    thread.sidethreads.exists(sidethread => and {
      sidethread.id == sidethreadId,
      itemIdsOfSegment(sidethread.segment).contains(insideId),
      not(itemIdsOfSegment(sidethread.segment).contains(outsideId)),
    }),
    itemIdsOfThread(thread).contains(outsideId),
    not(hasLinkOf(thread.sidethreads, Set(insideId, outsideId))),
  }

  pure def addLink(thread: Thread, sidethreadId: Id, insideId: Id,
      outsideId: Id): Thread = {
    ...thread,
    sidethreads: thread.sidethreads.map(sidethread =>
      if (sidethread.id == sidethreadId)
        {
          ...sidethread,
          links: sidethread.links.append((insideId, outsideId)),
        }
      else sidethread),
  }
}
