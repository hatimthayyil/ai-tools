// The trunk: the settled part of a thread, shared by its branches.
module trunk {
  import turn.Id from "./turn"
  import segment.Segment from "./segment"

  // A segment on a trunk, with the id of the branch that landed it.
  type LandedSegment = { segment: Segment, branchId: Id }

  // Trunk: An ordered list of segments, each with the id of the branch that
  // landed it.
  type Trunk = List[LandedSegment]

  // The segments of a trunk, in their order, without the ids of the branches.
  pure def segmentsOfTrunk(trunk: Trunk): List[Segment] =
    trunk.foldl(List(), (segments, landed) => segments.append(landed.segment))

  // Tip: Of a trunk: how many segments it has.
  pure def tip(trunk: Trunk): int = trunk.length()
}
