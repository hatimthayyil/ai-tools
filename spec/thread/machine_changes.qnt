// The cases that some rules about change need. Such a rule says little if its
// case never comes.
//
// `quint run` counts the runs that reach each observation here. It checks the
// rules of `machine_rules` too.
module machine_changes {
  import trunk.tip from "./trunk"
  import branch.Branch from "./branch"
  import branch.hasOpenSegment from "./branch"
  import branch.view from "./branch"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import list.asSet from "./list"
  import thread_segments.deletedOf from "./thread_segments"
  import thread_segments.notDeletedOf from "./thread_segments"
  import change_rules.branchesInBoth from "./change_rules"
  import rule_helpers.idsOf from "./rule_helpers"
  // The machine, with `now` and with what was there `before` the last act.
  import machine_rules.* from "./machine_rules"

  // Two or more segments landed in one act. Only then does it matter in which
  // order they land.
  observation severalSegmentsLandedTogether = before.exists(old =>
    tip(now.thread.trunk) >= tip(old.thread.trunk) + 2)

  // The trunk grew while a branch with something in its view kept its base.
  observation theTrunkGrewPastAView = before.exists(old => and {
    tip(now.thread.trunk) > tip(old.thread.trunk),
    branchesInBoth(old.thread, now.thread).exists(((was, is)) =>
      was.base == is.base and view(old.thread.trunk, was) != List()),
  })

  // The branches that the last act deleted, as they were before it.
  def newlyDeleted(old: SessionsAndThread): Set[Branch] =
    notDeletedOf(old.thread).filter(branch =>
      idsOf(asSet(deletedOf(now.thread))).contains(branch.id))

  // A branch was deleted with a segment open.
  observation anOpenSegmentWasDeleted = before.exists(old =>
    newlyDeleted(old).exists(branch => hasOpenSegment(branch.stack)))

  // A branch was deleted with its base behind the tip. Only then does it matter
  // that Delete does not fold.
  observation aBranchBehindTheTipWasDeleted = before.exists(old =>
    newlyDeleted(old).exists(branch => branch.base < tip(old.thread.trunk)))

  // The places, among the deleted branches, of those that the last act
  // restored.
  def restoredFrom(old: SessionsAndThread): Set[int] =
    deletedOf(old.thread).indices().filter(i =>
      idsOf(notDeletedOf(now.thread)).contains(deletedOf(old.thread)[i].id))

  // A branch was restored with its base behind the tip. Restore does not fold
  // either.
  observation aBranchBehindTheTipWasRestored = before.exists(old =>
    restoredFrom(old).exists(i =>
      deletedOf(old.thread)[i].base < tip(old.thread.trunk)))

  // A branch was restored while another that had the same name stays deleted.
  observation oneOfTheSameNameStaysDeleted = before.exists(old =>
    restoredFrom(old).exists(i =>
      asSet(now.thread.deletedBranches).exists(((name, _)) =>
        name == old.thread.deletedBranches[i]._1)))

  // A branch was restored that had two or more after it. Only then can those
  // that come after it lose their order.
  observation twoLaterOnesStayDeleted = before.exists(old =>
    restoredFrom(old).exists(i => i + 2 < deletedOf(old.thread).length()))
}
