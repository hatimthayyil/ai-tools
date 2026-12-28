// The rules about change for deleted branches: what one act may do to them, and
// how a branch comes to be deleted and comes back.
//
// Each compares the thread before an act with the thread after it.
module deleted_change_rules {
  import segment.Ended from "./segment"
  import thread.Thread from "./thread"
  import list.asSet from "./list"
  import list.beginsWith from "./list"
  import thread_segments.deletedOf from "./thread_segments"
  import thread_segments.notDeletedOf from "./thread_segments"
  import rule_helpers.idsOf from "./rule_helpers"

  // The branches that stay deleted stay as they are, each with its name, and in
  // their order. One that is newly deleted comes after them.
  //
  // That no act changes more than one is in `anActChangesAtMostOneBranch`.
  pure def deletedBranchesStayAsTheyAre(before: Thread,
      after: Thread): bool = {
    pure val stillDeleted = idsOf(asSet(deletedOf(after)))
    after.deletedBranches.beginsWith(before.deletedBranches
      .select(((_, branch)) => stillDeleted.contains(branch.id)))
  }

  // A branch that is deleted keeps its base and its stack, with every segment
  // of the stack ended.
  //
  // `aBranchKeepsItsName` says that it keeps its name.
  pure def aBranchIsDeletedAsItIs(before: Thread, after: Thread): bool =
    tuples(notDeletedOf(before), asSet(deletedOf(after)))
      .filter(((old, now)) => old.id == now.id)
      .forall(((old, now)) => now == {
        ...old,
        stack: old.stack.foldl(List(), (done, segment) =>
          done.append({ ...segment, state: Ended })),
      })

  // A branch that is restored has the base and the stack that it had among the
  // deleted ones.
  pure def aBranchIsRestoredAsItWas(before: Thread, after: Thread): bool =
    tuples(asSet(deletedOf(before)), notDeletedOf(after))
      .filter(((old, now)) => old.id == now.id)
      .forall(((old, now)) => now == old)

  // A branch that is restored was the last of the deleted ones with its name.
  pure def theLastDeletedOfItsNameIsRestored(before: Thread,
      after: Thread): bool = {
    pure val deleted = before.deletedBranches
    deleted.indices()
      .filter(i => idsOf(notDeletedOf(after)).contains(deleted[i]._2.id))
      .forall(i => deleted.indices().forall(j =>
        j > i implies deleted[j]._1 != deleted[i]._1))
  }
}
