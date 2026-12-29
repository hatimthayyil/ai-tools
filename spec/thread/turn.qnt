// A turn: one step of the conversation, with the items in it. The ids that all
// things have are here too, and the states of turns and segments.
//
// Begin with this file. Read first what the things are: turn, copy, session,
// segment, trunk, branch, sidethread, number, address, thread. Then read the
// operations: those of the harness in `harness_operations.qnt`, and those of
// the thread in the other files whose names end in `_operations`. Then read
// `machine.qnt`, which runs them, and then the rules. `walk_test.qnt` shows how
// the harness's operations and the thread's meet, case by case.
//
// The comment on each concept opens with its definition. A type gives the parts
// that the definition names. In this file and the others, a type may not
// enforce the rest, such as that no two things have the same id. That is for
// the rules, in the files whose names end in `_rules`.
module turn {
  // Id: A value given to a thing when it is made. The thing keeps it, and no
  // other thing is ever given the same value. A copy of a thing has the id of
  // that thing.
  type Id = int

  // Item: An id and a content.
  type Item = { id: Id, content: str }

  // State: One of two values: open or ended.
  type State = Open | Ended

  // Turn: An id, a state and an ordered list of items.
  type Turn = { id: Id, state: State, items: List[Item] }

  // Whether some turn among these is open.
  pure def hasOpenTurn(turns: List[Turn]): bool =
    turns.select(turn => turn.state == Open).length() > 0
}
