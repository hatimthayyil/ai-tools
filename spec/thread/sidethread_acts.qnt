// The acts on a thread's sidethreads: Start a sidethread and Add a link.
//
// Each act has a condition, `can...`, which says when it is possible, and a
// change, which gives what is there after it. No act ends a sidethread's
// segment.
module sidethread_acts {
  import turn.Id from "./turn"
  import turn.Item from "./turn"
  import session.Session from "./session"
  import session.hasANameOfItsOwn from "./session"
  import segment.Open from "./segment"
  import sidethread.hasLinkOf from "./sidethread"
  import thread.Thread from "./thread"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import sessions_and_thread.withTurns from "./sessions_and_thread"
  import thread_segments.isNamedIn from "./thread_segments"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import thread_segments.itemIdsOfThread from "./thread_segments"
  import thread_segments.openSegmentsOf from "./thread_segments"

  // Start a sidethread: Adds a sidethread to a thread. Its segment is open and
  // holds one turn, which holds one item. Its session is one that no segment of
  // the thread names, and holds this turn only. It has one link, which holds
  // the ids of this item and of an item of another open segment of the thread.
  //
  // The link's other item is the sender: the one that the subagent or fork was
  // sent from. Its segment is the open one of a branch's stack, or another
  // sidethread's.
  //
  // The session is given with no turns. This act adds it to the sessions.
  // It holds only its own turns, for a fork too: none are copied from the
  // sender's session. That no other session has its harness and name is asked
  // because the definition of Session says it.
  pure def canStartSidethread(before: SessionsAndThread, senderId: Id,
      session: Session): bool = and {
    openSegmentsOf(before.thread).exists(open =>
      itemIdsOfSegment(open).contains(senderId)),
    not(session.isNamedIn(before.thread)),
    session.turns == List(),
    session.hasANameOfItsOwn(before.sessions),
  }

  pure def startSidethread(before: SessionsAndThread, senderId: Id,
      session: Session, sidethreadId: Id, segmentId: Id, turnId: Id,
      first: Item): SessionsAndThread = {
    pure val turns = List({ id: turnId, items: List(first) })
    pure val sidethread = {
      id: sidethreadId,
      segment: {
        id: segmentId,
        sessionId: session.id,
        state: Open,
        turns: turns,
      },
      links: List((senderId, first.id)),
    }
    {
      sessions: before.sessions.withTurns(session, turns),
      thread: {
        ...before.thread,
        sidethreads: before.thread.sidethreads.union(Set(sidethread)),
      },
    }
  }

  // Add a link: Adds a link to the end of a sidethread's links, if no
  // sidethread of the thread has a link of the same two ids.
  //
  // The rest of the condition is what Sidethread says of every link: one item
  // is in the sidethread's segment, and one is outside it. The outside item may
  // be in any other segment of the thread, open or ended.
  pure def canAddLink(thread: Thread, sidethreadId: Id,
      insideId: Id, outsideId: Id): bool = and {
    thread.sidethreads.exists(sidethread => and {
      sidethread.id == sidethreadId,
      itemIdsOfSegment(sidethread.segment).contains(insideId),
      not(itemIdsOfSegment(sidethread.segment).contains(outsideId)),
      itemIdsOfThread(thread).contains(outsideId),
    }),
    not(hasLinkOf(thread.sidethreads, Set(insideId, outsideId))),
  }

  pure def addLink(thread: Thread, sidethreadId: Id,
      insideId: Id, outsideId: Id): Thread = {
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
