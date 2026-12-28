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

  // The things in a list, in their order, without the one at this position.
  pure def withoutPosition(things: List[a], position: int): List[a] =
    things.slice(0, position)
      .concat(things.slice(position + 1, things.length()))
}
