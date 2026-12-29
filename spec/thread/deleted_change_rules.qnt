// The rules about change for deleted branches: what one operation may do to
// them, and how a branch comes to be deleted and comes back.
//
// Each compares the thread before an operation with the thread after it.
module deleted_change_rules {
  import turn.Ended from "./turn"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import list.beginsWith from "./list"
  import rule_helpers.idsOf from "./rule_helpers"

  // The branches that stay deleted stay as they are, and in their order. One
  // that is newly deleted comes after them.
  //
  // That no operation changes more than one is in
  // `anOperationChangesAtMostOneBranch`.
  pure def deletedBranchesStayAsTheyAre(before: Thread,
      after: Thread): bool = {
    pure val stillDeleted = idsOf(asSet(after.deletedBranches))
    after.deletedBranches.beginsWith(before.deletedBranches
      .select(branch => stillDeleted.contains(branch.id)))
  }

  // A branch that is deleted keeps its count, its name, its base and its stack,
  // with every segment of the stack ended. A segment that held no turn is
  // taken away.
  pure def aBranchIsDeletedAsItIs(before: Thread, after: Thread): bool =
    tuples(before.branches, asSet(after.deletedBranches))
      .filter(((old, now)) => old.id == now.id)
      .forall(((old, now)) => now == {
        ...old,
        stack: old.stack.select(segment => segment.turns.length() > 0)
          .foldl(List(), (done, segment) =>
            done.append({ ...segment, state: Ended })),
      })

  // A branch that is restored is as it was among the deleted ones.
  pure def aBranchIsRestoredAsItWas(before: Thread, after: Thread): bool =
    tuples(asSet(before.deletedBranches), after.branches)
      .filter(((old, now)) => old.id == now.id)
      .forall(((old, now)) => now == old)
}
