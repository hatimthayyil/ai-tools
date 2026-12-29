// The rules about sidethreads and their links.
//
// That a sidethread's segment is on no stack and not on the trunk is in
// `aSegmentIsInOnePlace`. That no other segment names its session is in
// `aSessionIsInOnePlace`.
module sidethread_rules {
  import turn.Open from "./turn"
  import session.Session from "./session"
  import session.sessionById from "./session"
  import sidethread.Link from "./sidethread"
  import sidethread.idsOfLink from "./sidethread"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import thread_segments.itemIdsOfThread from "./thread_segments"

  // A sidethread's segment is open. So no operation ends it.
  pure def aSidethreadIsOpen(thread: Thread): bool =
    thread.sidethreads.forall(sidethread => sidethread.segment.state == Open)

  // A sidethread has its session's first item, and its first link holds the id
  // of that item: the brief.
  pure def aSidethreadsFirstItemIsLinked(sessions: Set[Session],
      thread: Thread): bool =
    thread.sidethreads.forall(sidethread => {
      pure val session = sessions.sessionById(sidethread.segment.sessionId)
      and {
        sidethread.segment.turns.length() > 0,
        sidethread.links.length() > 0,
        sidethread.segment.turns[0].items[0] == session.turns[0].items[0],
        idsOfLink(sidethread.links[0])
          .contains(session.turns[0].items[0].id),
      }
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
