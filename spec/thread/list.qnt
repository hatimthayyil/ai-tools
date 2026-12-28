// What the spec needs of a list, beyond what Quint has.
module list {
  // Whether a list begins with all of another.
  pure def beginsWith(longer: List[a], shorter: List[a]): bool = and {
    shorter.length() <= longer.length(),
    longer.slice(0, shorter.length()) == shorter,
  }

  // The last thing in a list. There must be one.
  pure def lastOf(things: List[a]): a = things[things.length() - 1]

  // The list without the last thing in it. There must be one.
  pure def withoutLast(things: List[a]): List[a] =
    things.slice(0, things.length() - 1)

  // The things in a list, without their order.
  pure def asSet(things: List[a]): Set[a] =
    things.indices().map(i => things[i])
}
