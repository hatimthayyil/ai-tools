// What the rules use to speak of all the things that the sessions and the
// thread hold. `machine_changes.qnt` and some tests use it too. The branches
// and segments are in `thread_segments.qnt`.
module rule_helpers {
  import turn.Id from "./turn"
  import turn.Item from "./turn"
  import turn.Turn from "./turn"
  import session.Session from "./session"
  import list.asSet from "./list"

  // The ids of some things.
  pure def idsOf(things: Set[{ id: Id | rest }]): Set[Id] =
    things.map(thing => thing.id)

  // The ids of the things in a list, in the same order.
  pure def idsInOrder(things: List[{ id: Id | rest }]): List[Id] =
    things.foldl(List(), (ids, thing) => ids.append(thing.id))

  // Whether every thing in a list is there only once.
  pure def eachOnce(things: List[{ id: Id | rest }]): bool =
    idsOf(asSet(things)).size() == things.length()

  // The turns of the sessions.
  pure def turnsOfSessions(sessions: Set[Session]): Set[Turn] =
    sessions.map(session => asSet(session.turns)).flatten()

  // The items of some turns. An item in two turns is in the list twice.
  pure def itemsOf(turns: Set[Turn]): List[Item] =
    turns.fold(List(), (items, turn) => items.concat(turn.items))
}
