// A sidethread: the work of a subagent or fork, and its links to the rest of
// the thread.
module sidethread {
  import turn.Id from "./turn"
  import segment.Segment from "./segment"

  // Link: The ids of two items from two different segments.
  type Link = (Id, Id)

  // Sidethread: An id, a segment and an ordered list of links. Each link has
  // the id of one item in that segment and the id of one item outside it.
  type Sidethread = { id: Id, segment: Segment, links: List[Link] }
}
