// A turn: one step of the conversation, with the items in it. The ids that all
// things have are here too.
//
// Begin with this file. Read first what the things are: turn, session, segment,
// trunk, branch, sidethread, number, thread. Then read the acts, in the files
// whose names end in `_acts`, then `machine.qnt`, which runs them, and then the
// rules.
//
// The comment on each concept opens with its definition. A type gives the parts
// that the definition names. In this file and the others, a type may not
// enforce the rest, such as that no two things have the same id. That is for
// the rules, in the files whose names end in `_rules`.
module turn {
  // Id: A value given to a thing when it is made. The thing keeps it, and no
  // other thing is ever given the same value.
  type Id = int

  // Item: An id and a content.
  type Item = { id: Id, content: str }

  // Turn: An id and an ordered list of items.
  type Turn = { id: Id, items: List[Item] }

  // The last of some turns. There must be one.
  pure def lastTurnOf(turns: List[Turn]): Turn = turns[turns.length() - 1]

  // The turns with one more item, at the end of the last turn.
  pure def withItem(turns: List[Turn], added: Item): List[Turn] =
    turns.replaceAt(turns.length() - 1,
      { ...lastTurnOf(turns), items: lastTurnOf(turns).items.append(added) })
}
