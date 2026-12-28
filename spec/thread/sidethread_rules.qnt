// The rules about sidethreads and their links.
//
// That a sidethread's segment is on no stack and not on the trunk is in
// `aSegmentIsInOnePlace`.
module sidethread_rules {
  import segment.Open from "./segment"
  import session.Session from "./session"
  import sidethread.Link from "./sidethread"
  import sidethread.idsOfLink from "./sidethread"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import thread_segments.itemIdsOfThread from "./thread_segments"

  // A sidethread's segment is open. So no act ends it.
  pure def aSidethreadIsOpen(thread: Thread): bool =
    thread.sidethreads.forall(sidethread => sidethread.segment.state == Open)

  // A sidethread's session holds the turns of its segment, and no others.
  pure def aSidethreadHasItsSessionToItself(sessions: Set[Session],
      thread: Thread): bool =
    thread.sidethreads.forall(sidethread => sessions.exists(session => and {
      session.id == sidethread.segment.sessionId,
      session.turns == sidethread.segment.turns,
    }))

  // A sidethread has a link, and its first link holds the id of the first item
  // of its segment.
  pure def aSidethreadsFirstItemIsLinked(thread: Thread): bool =
    thread.sidethreads.forall(sidethread => and {
      sidethread.links.length() > 0,
      idsOfLink(sidethread.links[0])
        .contains(sidethread.segment.turns[0].items[0].id),
    })

  // Each link of a sidethread has the id of one item in its segment and the id
  // of one item outside it, in another segment of the thread.
  pure def aLinkHasOneItemOutside(thread: Thread): bool =
    thread.sidethreads.forall(sidethread =>
      asSet(sidethread.links).forall(link => {
        pure val inside = itemIdsOfSegment(sidethread.segment)
        and {
          idsOfLink(link).intersect(inside).size() == 1,
          idsOfLink(link).exclude(inside).size() == 1,
          idsOfLink(link).subseteq(itemIdsOfThread(thread)),
        }
      }))

  // The links of a thread, in all its sidethreads.
  pure def linksOf(thread: Thread): List[Link] =
    thread.sidethreads.fold(List(), (links, sidethread) =>
      links.concat(sidethread.links))

  // No two links of a thread have the same two ids, whichever is first.
  pure def noTwoLinksHaveTheSameIds(thread: Thread): bool =
    asSet(linksOf(thread)).map(link => idsOfLink(link)).size()
      == linksOf(thread).length()
}
