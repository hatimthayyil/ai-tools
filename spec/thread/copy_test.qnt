// What is a copy of a turn, and what is not. The rules about segments ask this.
module copy_test {
  import turn.Ended from "./turn"
  import turn.Open from "./turn"
  import turn.Turn from "./turn"
  import copy.isCopyOf from "./copy"
  import copy.isWholeCopyOf from "./copy"
  import machine(MOST_BRANCHES = 0, MOST_SESSIONS = 0).* from "./machine"

  // Turn 5, with items 6 and 7, has ended.
  pure val turn: Turn = turnOf(Ended, 5, 2)

  // It is whole, or it is open and behind: by an item, or by the end alone.
  run aCopyIsWholeOrBehindTest =
    init
      .expect(isWholeCopyOf(turn, turn))
      .expect(isCopyOf(turn, turn))
      .expect(isCopyOf(turnOf(Open, 5, 1), turn))
      .expect(isCopyOf(turnOf(Open, 5, 2), turn))
      .expect(not(isWholeCopyOf(turnOf(Open, 5, 2), turn)))

  run anEndedCopyIsNotBehindTest =
    init.expect(not(isCopyOf(turnOf(Ended, 5, 1), turn)))

  run aCopyHasAnItemTest =
    init.expect(not(isCopyOf(turnOf(Open, 5, 0), turn)))

  run aCopyIsNotAheadTest =
    init.expect(not(isCopyOf(turn, turnOf(Open, 5, 1))))

  run aCopyHasTheFirstItemsTest =
    init
      .expect(not(isCopyOf({ ...turnOf(Open, 5, 0), items: List(newItem(7)) },
        turn)))
      .expect(not(isCopyOf({ ...turnOf(Open, 5, 0),
        items: List({ id: 6, content: "other" }) }, turn)))

  run aCopyHasTheIdTest =
    init.expect(not(isCopyOf({ ...turn, id: 8 }, turn)))
}
