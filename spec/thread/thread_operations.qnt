// The operation that makes a thread: New thread. It is always possible, so it
// has no condition.
module thread_operations {
  import turn.Id from "./turn"
  import thread.Thread from "./thread"

  // New thread: Makes a thread with an empty trunk, no branches, no deleted
  // branches and no sidethreads.
  pure def newThread(id: Id): Thread = {
    id: id,
    trunk: List(),
    branches: Set(),
    deletedBranches: List(),
    sidethreads: Set(),
  }
}
