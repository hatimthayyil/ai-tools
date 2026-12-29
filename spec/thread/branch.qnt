// A branch: work in progress, with its count, its name, its stack, its base and
// its view.
module branch {
  import turn.Ended from "./turn"
  import turn.Id from "./turn"
  import turn.Open from "./turn"
  import segment.Segment from "./segment"
  import trunk.Trunk from "./trunk"
  import trunk.segmentsOfTrunk from "./trunk"
  import list.lastOf from "./list"
  import list.withoutLast from "./list"

  // Stack: An ordered list of segments.
  type Stack = List[Segment]

  // Base: How many segments of a trunk, taken from its start: from 0 to its
  // tip.
  type Base = int

  // Name: A text that a person gives to a thing, and may change.
  type Name = str

  // Branch: An id, a count given by Start, a name, a base and a stack.
  type Branch = { id: Id, count: int, name: Name, base: Base, stack: Stack }

  // Whether one of these branches has this id.
  pure def hasBranch(branches: Set[Branch], id: Id): bool =
    branches.exists(branch => branch.id == id)

  // The branch with this id. There must be one.
  pure def branchById(branches: Set[Branch], id: Id): Branch =
    branches.filter(branch => branch.id == id).getOnlyElement()

  // View: Of a trunk and a branch with base n: the first n segments of the
  // trunk, then the segments of the branch's stack.
  pure def view(trunk: Trunk, branch: Branch): List[Segment] =
    segmentsOfTrunk(trunk).slice(0, branch.base).concat(branch.stack)

  // A stack's open segment, which most operations ask about or change. It is
  // the last one: Open a segment adds at the end, and only when no segment is
  // open. The rule `onlyTheLastOfAStackMayBeOpen` says so.

  // Whether a stack has an open segment.
  pure def hasOpenSegment(stack: Stack): bool =
    stack.length() > 0 and lastOf(stack).state == Open

  // The stack with another segment in the place of its open one.
  pure def withOpenSegment(stack: Stack, other: Segment): Stack =
    withoutLast(stack).append(other)

  // The stack with nothing open. If it has an open segment, that one is ended,
  // or taken away if it holds no turn.
  pure def withNothingOpen(stack: Stack): Stack =
    if (not(hasOpenSegment(stack))) stack
    else if (lastOf(stack).turns.length() == 0) withoutLast(stack)
    else stack.withOpenSegment({ ...lastOf(stack), state: Ended })
}
