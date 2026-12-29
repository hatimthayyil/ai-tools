// A thread: one long conversation and all its work in progress.
module thread {
  import turn.Id from "./turn"
  import trunk.Trunk from "./trunk"
  import branch.Branch from "./branch"
  import sidethread.Sidethread from "./sidethread"

  // Thread: An id, a trunk, a set of branches, an ordered list of deleted
  // branches, and a set of sidethreads. No two of its branches and deleted
  // branches have the same count. No two of its sidethreads have the same
  // count. The segments of a thread are those of its trunk, of the stacks of
  // its branches and deleted branches, and of its sidethreads.
  //
  // `segmentsOf`, in `thread_segments.qnt`, gives the segments of a thread.
  type Thread = {
    id: Id,
    trunk: Trunk,
    branches: Set[Branch],
    // In the order in which they were deleted.
    deletedBranches: List[Branch],
    sidethreads: Set[Sidethread],
  }

  // The thread with one of its branches changed. The branch has the id of the
  // one whose place it takes.
  pure def withBranch(thread: Thread, changed: Branch): Thread = {
    ...thread,
    branches: thread.branches.map(branch =>
      if (branch.id == changed.id) changed else branch),
  }
}
