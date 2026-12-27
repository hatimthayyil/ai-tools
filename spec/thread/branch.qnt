// A branch: work in progress, with its stack, its base and its view.
module branch {
  import turn.Id from "./turn"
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
}
