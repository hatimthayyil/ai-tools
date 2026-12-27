// What the spec needs of a list, beyond what Quint has.
module list {
  // Whether a list begins with all of another.
  pure def beginsWith(longer: List[a], shorter: List[a]): bool = and {
    shorter.length() <= longer.length(),
    longer.slice(0, shorter.length()) == shorter,
  }

  // The things in a list, without their order.
  pure def asSet(things: List[a]): Set[a] =
    things.indices().map(i => things[i])
}
