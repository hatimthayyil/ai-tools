// The rules about change for sidethreads: how one starts, and what one
// operation may do to them and their links.
//
// Each compares what was there before an operation with what is there after it.
// That no sidethread is taken away is in `noIdIsLost`.
module sidethread_change_rules {
  import session.sessionById from "./session"
  import sidethread.Sidethread from "./sidethread"
  import sidethread.idsOfLink from "./sidethread"
  import thread.Thread from "./thread"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import list.beginsWith from "./list"
  import thread_segments.itemIdsOfThread from "./thread_segments"
  import rule_helpers.idsOf from "./rule_helpers"

  // The sidethreads that were not there before.
  pure def newSidethreads(before: Thread, after: Thread): Set[Sidethread] =
    after.sidethreads.filter(sidethread =>
      not(idsOf(before.sidethreads).contains(sidethread.id)))

  // The segment of a new sidethread holds a whole copy of each turn of its
  // session, and there is one. The count of the sidethread is how many there
  // were.
  pure def aNewSidethreadHoldsItsWholeSession(before: Thread,
      after: SessionsAndThread): bool =
    newSidethreads(before, after.thread).forall(sidethread => and {
      sidethread.count == before.sidethreads.size(),
      sidethread.segment.turns.length() > 0,
      sidethread.segment.turns
        == after.sessions.sessionById(sidethread.segment.sessionId).turns,
    })

  // A new sidethread has one link, to its sender: an item that the thread had
  // before.
  pure def aNewSidethreadHasOneLinkToItsSender(before: Thread,
      after: Thread): bool =
    newSidethreads(before, after).forall(sidethread => and {
      sidethread.links.length() == 1,
      idsOfLink(sidethread.links[0]).intersect(itemIdsOfThread(before))
        != Set(),
    })

  // A sidethread's links only grow, at the end. So no link changes or goes.
  pure def aSidethreadsLinksGrowAtTheEnd(before: Thread, after: Thread): bool =
    before.sidethreads.forall(old => after.sidethreads.exists(now =>
      now.id == old.id and now.links.beginsWith(old.links)))

  // A sidethread changes alone: an operation that changes one, or starts one,
  // changes no other sidethread, no branch and not the trunk.
  pure def aSidethreadChangesAlone(before: Thread, after: Thread): bool = {
    pure val changed = before.sidethreads.exclude(after.sidethreads)
      .union(after.sidethreads.exclude(before.sidethreads))
    changed == Set() or and {
      idsOf(changed).size() == 1,
      after == { ...before, sidethreads: after.sidethreads },
    }
  }
}
