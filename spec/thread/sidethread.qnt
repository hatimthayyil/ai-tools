// A sidethread: the work of a subagent or fork, and its links to the rest of
// the thread.
module sidethread {
  import turn.Id from "./turn"
  import segment.Segment from "./segment"
  import list.asSet from "./list"

  // Link: The ids of two items from two different segments.
  type Link = (Id, Id)

  // The two ids of a link. The operations put the item in the sidethread first,
  // but which of them is first has no meaning.
  pure def idsOfLink(link: Link): Set[Id] = Set(link._1, link._2)

  // Sidethread: An id, a count given by Start a sidethread, a segment and an
  // ordered list of links. Each link has the id of one item in that segment and
  // the id of one item outside it.
  type Sidethread =
    { id: Id, count: int, segment: Segment, links: List[Link] }

  // Whether one of some sidethreads has a link of these two ids.
  pure def hasLinkOf(sidethreads: Set[Sidethread], ids: Set[Id]): bool =
    sidethreads.exists(sidethread =>
      asSet(sidethread.links).exists(link => idsOfLink(link) == ids))
}
