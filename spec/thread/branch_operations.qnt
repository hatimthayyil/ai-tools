// The operations on a thread's branches: Start, Rename, Fold, Land, Delete and
// Restore. They change the thread and no session. Fold, Land and Delete read
// the sessions.
//
// Each operation has a condition, `can...`, which says when it is possible, and
// a change, which gives the thread after it.
module branch_operations {
  import turn.Id from "./turn"
  import turn.hasOpenTurn from "./turn"
  import session.Session from "./session"
  import session.sessionById from "./session"
  import trunk.tip from "./trunk"
  import branch.Name from "./branch"
  import branch.branchById from "./branch"
  import branch.hasBranch from "./branch"
  import branch.hasOpenSegment from "./branch"
  import branch.withNothingOpen from "./branch"
  import thread.Thread from "./thread"
  import thread.withBranch from "./thread"
  import list.asSet from "./list"
  import list.lastOf from "./list"
  import thread_segments.asSyncWouldMakeIt from "./thread_segments"
  import thread_segments.isAllIn from "./thread_segments"

  // Start: Adds a branch to a thread's branches. Its count is how many branches
  // and deleted branches the thread had before it. Its name is given. Its base
  // is the trunk's tip and its stack is empty.
  //
  // It is always possible, so it has no condition.
  pure def startBranch(thread: Thread, id: Id, name: Name): Thread = {
    pure val branch = {
      id: id,
      count: thread.branches.size() + thread.deletedBranches.length(),
      name: name,
      base: tip(thread.trunk),
      stack: List(),
    }
    { ...thread, branches: thread.branches.union(Set(branch)) }
  }

  // Rename: Changes the name of one of a thread's branches.
  //
  // The new name may be one that another branch has, or the one it had.
  pure def canRenameBranch(thread: Thread, branchId: Id): bool =
    thread.branches.hasBranch(branchId)

  pure def renameBranch(thread: Thread, branchId: Id, name: Name): Thread =
    thread.withBranch(
      { ...thread.branches.branchById(branchId), name: name })

  // Fold: On one of a thread's branches, if the open segment of its stack, when
  // there is one, is as Sync would make it and holds no open turn: ends that
  // segment, or takes it away if it holds no turn; and sets the branch's base
  // to the trunk's tip.
  pure def canFoldBranch(sessions: Set[Session], thread: Thread,
      branchId: Id): bool = and {
    thread.branches.hasBranch(branchId),
    {
      pure val stack = thread.branches.branchById(branchId).stack
      not(hasOpenSegment(stack)) or and {
        lastOf(stack) == lastOf(stack).asSyncWouldMakeIt(sessions, thread),
        not(hasOpenTurn(lastOf(stack).turns)),
      }
    },
  }

  pure def foldBranch(thread: Thread, branchId: Id): Thread = {
    pure val branch = thread.branches.branchById(branchId)
    thread.withBranch({
      ...branch,
      base: tip(thread.trunk),
      stack: withNothingOpen(branch.stack),
    })
  }

  // Land: On one of a thread's branches, if its stack has no open segment and,
  // when the stack is not empty, every turn of the session that its last
  // segment names has a copy in the thread: moves the segments of the stack, in
  // order, to the end of the trunk, each with the branch's id, then sets the
  // branch's base to the trunk's tip.
  pure def canLandBranch(sessions: Set[Session], thread: Thread,
      branchId: Id): bool = and {
    thread.branches.hasBranch(branchId),
    {
      pure val stack = thread.branches.branchById(branchId).stack
      and {
        not(hasOpenSegment(stack)),
        stack.length() == 0
          or sessions.sessionById(lastOf(stack).sessionId).isAllIn(thread),
      }
    },
  }

  pure def landBranch(thread: Thread, branchId: Id): Thread = {
    pure val branch = thread.branches.branchById(branchId)
    pure val trunk = branch.stack.foldl(thread.trunk, (done, segment) =>
      done.append({ segment: segment, branchId: branchId }))
    { ...thread, trunk: trunk }
      .withBranch({ ...branch, base: tip(trunk), stack: List() })
  }

  // Delete: On one of a thread's branches, under the condition of Fold: ends
  // the open segment of its stack, or takes it away if it holds no turn; and
  // moves the branch from the thread's branches to the end of its deleted
  // branches. The base stays.
  //
  // The session of the last segment can go on only when the branch is restored.
  // A deleted branch stays in the thread, so links into its segments still
  // hold.
  pure def canDeleteBranch(sessions: Set[Session], thread: Thread,
      branchId: Id): bool =
    canFoldBranch(sessions, thread, branchId)

  pure def deleteBranch(thread: Thread, branchId: Id): Thread = {
    pure val branch = thread.branches.branchById(branchId)
    pure val deleted = { ...branch, stack: withNothingOpen(branch.stack) }
    {
      ...thread,
      branches: thread.branches.exclude(Set(branch)),
      deletedBranches: thread.deletedBranches.append(deleted),
    }
  }

  // Restore: Moves one of a thread's deleted branches back to its branches.
  //
  // The branch has the count, the name, the base and the stack that it was
  // deleted with. The other deleted branches keep their order.
  pure def canRestoreBranch(thread: Thread, branchId: Id): bool =
    asSet(thread.deletedBranches).hasBranch(branchId)

  pure def restoreBranch(thread: Thread, branchId: Id): Thread = {
    pure val restored = asSet(thread.deletedBranches).branchById(branchId)
    {
      ...thread,
      branches: thread.branches.union(Set(restored)),
      deletedBranches:
        thread.deletedBranches.select(deleted => deleted.id != branchId),
    }
  }
}
