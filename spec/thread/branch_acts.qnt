// The acts on a thread's branches: Start, Fold and Land. They change the thread
// and no session.
//
// Each act has a condition, `can...`, which says when it is possible, and a
// change, which gives the thread after it.
module branch_acts {
  import turn.Id from "./turn"
  import trunk.tip from "./trunk"
  import branch.hasOpenSegment from "./branch"
  import branch.withOpenSegmentEnded from "./branch"
  import thread.Thread from "./thread"

  // Start: Adds a branch to a thread's branches, under a name that none of the
  // thread's branches has. Its base is the trunk's tip and its stack is empty.
  pure def canStartBranch(thread: Thread, name: str): bool =
    not(thread.branches.keys().contains(name))

  pure def startBranch(thread: Thread, name: str, id: Id): Thread = {
    pure val branch = { id: id, base: tip(thread.trunk), stack: List() }
    { ...thread, branches: thread.branches.put(name, branch) }
  }

  // Fold: On one of a thread's branches: ends the open segment of its stack, if
  // there is one, and sets the branch's base to the trunk's tip.
  pure def canFoldBranch(thread: Thread, name: str): bool =
    thread.branches.keys().contains(name)

  pure def foldBranch(thread: Thread, name: str): Thread = {
    pure val branch = thread.branches.get(name)
    pure val folded = {
      ...branch,
      base: tip(thread.trunk),
      stack: withOpenSegmentEnded(branch.stack),
    }
    { ...thread, branches: thread.branches.set(name, folded) }
  }

  // Land: On one of a thread's branches, if its stack has no open segment:
  // moves the segments of the stack, in order, to the end of the trunk, each
  // with the branch's id, then sets the branch's base to the trunk's tip.
  pure def canLandBranch(thread: Thread, name: str): bool = and {
    thread.branches.keys().contains(name),
    not(hasOpenSegment(thread.branches.get(name).stack)),
  }

  pure def landBranch(thread: Thread, name: str): Thread = {
    pure val branch = thread.branches.get(name)
    pure val trunk = branch.stack.foldl(thread.trunk, (done, segment) =>
      done.append({ segment: segment, branchId: branch.id }))
    pure val landed = { ...branch, base: tip(trunk), stack: List() }
    { ...thread, trunk: trunk, branches: thread.branches.set(name, landed) }
  }
}
