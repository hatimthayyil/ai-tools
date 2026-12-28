// The rules about change for sidethreads: how one starts, and what one act may
// do to them and their links.
//
// Each compares the thread before an act with the thread after it. That no
// sidethread is taken away is in `noIdIsLost`.
module sidethread_change_rules {
  import sidethread.idsOfLink from "./sidethread"
  import thread.Thread from "./thread"
  import list.beginsWith from "./list"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import thread_segments.openSegmentsOf from "./thread_segments"
  import rule_helpers.idsOf from "./rule_helpers"

  // The segment of a new sidethread holds one turn, which holds one item.
  pure def aNewSidethreadHoldsOneItem(before: Thread, after: Thread): bool =
    after.sidethreads
      .filter(sidethread =>
        not(idsOf(before.sidethreads).contains(sidethread.id)))
      .forall(sidethread => and {
        sidethread.segment.turns.length() == 1,
        sidethread.segment.turns[0].items.length() == 1,
      })

  // A new sidethread has one link, to its sender: an item that was in an open
  // segment of the thread.
  pure def aNewSidethreadHasOneLinkToItsSender(before: Thread,
      after: Thread): bool =
    after.sidethreads
      .filter(sidethread =>
        not(idsOf(before.sidethreads).contains(sidethread.id)))
      .forall(sidethread => and {
        sidethread.links.length() == 1,
        openSegmentsOf(before).exists(open =>
          itemIdsOfSegment(open).intersect(idsOfLink(sidethread.links[0]))
            != Set()),
      })

  // A sidethread's links only grow, at the end. So no link changes or goes.
  pure def aSidethreadsLinksGrowAtTheEnd(before: Thread, after: Thread): bool =
    before.sidethreads.forall(old => after.sidethreads.exists(now =>
      now.id == old.id and now.links.beginsWith(old.links)))

  // A sidethread changes alone: an act that changes one, or starts one, changes
  // no other sidethread and no branch.
  pure def aSidethreadChangesAlone(before: Thread, after: Thread): bool = {
    pure val changed = before.sidethreads.exclude(after.sidethreads)
      .union(after.sidethreads.exclude(before.sidethreads))
    changed == Set() or and {
      idsOf(changed).size() == 1,
      after.branches == before.branches,
      after.deletedBranches == before.deletedBranches,
    }
  }
}
