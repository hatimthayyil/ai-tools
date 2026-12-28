// A thread: one long conversation and all its work in progress.
module thread {
  import turn.Id from "./turn"
  import trunk.Trunk from "./trunk"
  import branch.Branch from "./branch"
  import sidethread.Sidethread from "./sidethread"

  // Thread: An id, a trunk, a set of branches, an ordered list of deleted
  // branches, and a set of sidethreads. Each of its branches has its own name.
  // Each deleted branch has the name it had.
  type Thread = {
    id: Id,
    trunk: Trunk,
    // By name, so that no two have the same one.
    branches: str -> Branch,
    // Each with the name it had, in the order in which they were deleted. Two
    // of them may have had the same name.
    deletedBranches: List[(str, Branch)],
    sidethreads: Set[Sidethread],
  }

  // Branches and their names, for Delete and Restore.

  // The branches without the one of this name.
  pure def withoutName(branches: str -> Branch, name: str): str -> Branch =
    branches.keys().exclude(Set(name)).mapBy(other => branches.get(other))

  // The position of the last branch in a list that has this name. The list must
  // have one.
  pure def lastPositionOf(named: List[(str, Branch)], name: str): int =
    named.indices().filter(i => named[i]._1 == name)
      .fold(0, (latest, i) => if (i > latest) i else latest)
}
