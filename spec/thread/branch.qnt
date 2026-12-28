// A branch: work in progress, with its stack, its base and its view.
module branch {
  import turn.Id from "./turn"
  import segment.Ended from "./segment"
  import segment.Open from "./segment"
  import segment.Segment from "./segment"
  import trunk.Trunk from "./trunk"
  import trunk.segmentsOfTrunk from "./trunk"

  // Stack: An ordered list of segments.
  type Stack = List[Segment]

  // Base: A count of segments from the start of a trunk, from 0 to its tip.
  type Base = int

  // Branch: An id, a base and a stack.
  type Branch = { id: Id, base: Base, stack: Stack }

  // View: Of a trunk and a branch with base n: the first n segments of the
  // trunk, then the segments of the branch's stack.
  pure def view(trunk: Trunk, branch: Branch): List[Segment] =
    segmentsOfTrunk(trunk).slice(0, branch.base).concat(branch.stack)

  // A stack's open segment, which most acts ask about or change. A stack has
  // at most one: Open a segment sees to that.

  // Whether a stack has an open segment.
  pure def hasOpenSegment(stack: Stack): bool =
    stack.select(segment => segment.state == Open).length() > 0

  // The open segment of a stack that has one.
  pure def openSegmentOf(stack: Stack): Segment =
    stack.select(segment => segment.state == Open).head()

  // The stack with another segment in the place of its open one.
  pure def withOpenSegment(stack: Stack, other: Segment): Stack =
    stack.foldl(List(), (done, segment) =>
      done.append(if (segment.state == Open) other else segment))

  // The stack with its open segment ended, if it has one.
  pure def withOpenSegmentEnded(stack: Stack): Stack =
    if (hasOpenSegment(stack))
      stack.withOpenSegment({ ...openSegmentOf(stack), state: Ended })
    else stack
}
