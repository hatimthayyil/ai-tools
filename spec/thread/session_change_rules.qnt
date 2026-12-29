// The rules about change for sessions: what one operation may do to them, and
// that no operation changes them and the thread together.
//
// Each compares what was there before an operation with what is there after it.
// What every operation keeps is kept for good.
module session_change_rules {
  import turn.Ended from "./turn"
  import turn.Turn from "./turn"
  import session.Session from "./session"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import list.beginsWith from "./list"
  import rule_helpers.turnsOfSessions from "./rule_helpers"

  // No operation changes both the sessions and the thread.
  //
  // It does not see an operation of the thread that changes a session alone.
  // The thread's operations cannot do that, as they give back a thread and
  // nothing else. `aSyncWritesToNoSessionTest` shows it of Sync on the machine.
  pure def noOperationChangesBoth(before: SessionsAndThread,
      after: SessionsAndThread): bool =
    after.sessions == before.sessions or after.thread == before.thread

  // A session stays, and keeps its harness and its key.
  pure def aSessionKeepsItsHarnessAndKey(before: Set[Session],
      after: Set[Session]): bool =
    before.forall(old => after.exists(now => and {
      now.id == old.id,
      now.harness == old.harness,
      now.key == old.key,
    }))

  // Whether some turns only grew, at the end: the last turn may have more items
  // at its end, and may have ended, and more turns may follow it.
  pure def grewAtTheEnd(before: List[Turn], after: List[Turn]): bool =
    before == List() or {
      pure val last = before.length() - 1
      and {
        before.length() <= after.length(),
        after.slice(0, last) == before.slice(0, last),
        after[last].id == before[last].id,
        after[last].items.beginsWith(before[last].items),
        before[last].state == Ended implies after[last] == before[last],
      }
    }

  // A session's turns only grow, at the end.
  pure def aSessionGrowsAtItsEnd(before: Set[Session],
      after: Set[Session]): bool =
    before.forall(old => after.exists(now =>
      now.id == old.id and grewAtTheEnd(old.turns, now.turns)))

  // An ended turn never changes, and never opens again.
  //
  // This follows from `aSessionGrowsAtItsEnd`, with
  // `onlyTheLastTurnOfASessionMayBeOpen`. It is kept because it is the third of
  // the three things assumed of every harness.
  pure def anEndedTurnNeverChanges(before: Set[Session],
      after: Set[Session]): bool =
    turnsOfSessions(before).filter(turn => turn.state == Ended)
      .subseteq(turnsOfSessions(after))
}
