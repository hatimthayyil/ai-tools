// A copy of a turn: what a thread holds of a turn that the harness wrote.
//
// Copy of a turn: A turn with the id of the other, whose items are the first
// items of the other, one or more, each with the same id and content, in the
// same order. It is whole when it has every item that the other now has, and
// the other's state. A copy that is not whole is open.
//
// A copy is a turn, so it has the type of one. Nothing in it says that it is a
// copy: the turns of sessions are the harness's, and the turns of segments are
// copies.
module copy {
  import turn.Open from "./turn"
  import turn.Turn from "./turn"
  import list.asSet from "./list"
  import list.beginsWith from "./list"

  // Whether a turn is a whole copy of another. Its id, its state and all its
  // items are then the same, so the two are equal as values. An operation makes
  // a whole copy of a turn by taking its value.
  pure def isWholeCopyOf(turn: Turn, other: Turn): bool = turn == other

  // Whether a turn is a copy of another, whole or behind.
  pure def isCopyOf(turn: Turn, other: Turn): bool = and {
    turn.id == other.id,
    turn.items.length() > 0,
    other.items.beginsWith(turn.items),
    isWholeCopyOf(turn, other) or turn.state == Open,
  }

  // Whether some turns have a copy of this one among them. The id says so.
  pure def haveACopyOf(turns: List[Turn], other: Turn): bool =
    asSet(turns).exists(turn => turn.id == other.id)
}
