// The word list: how a tool call is recognised as one or more acts.
module word_list {
  // Pattern: What identifies an act in a tool call, such as "git commit". Here
  // it is only a name. How it matches the text of a call is not modelled.
  type Pattern = str

  // Word list: Acts, each with the patterns that identify it. A pattern may
  // identify several acts.
  type WordList = str -> Set[Pattern]

  // Tool call: The patterns that match it. Nothing else about it matters here.
  type ToolCall = Set[Pattern]

  // Set the patterns of an act: Puts these in the place of those that it has,
  // if any. With no patterns, the act is taken out of the list.
  pure def setPatterns(list: WordList, act: str,
      patterns: Set[Pattern]): WordList =
    if (patterns == Set())
      list.keys().exclude(Set(act)).mapBy(other => list.get(other))
    else list.put(act, patterns)

  // The acts that a tool call is recognised as: those with at least one pattern
  // that matches it.
  pure def actsOf(list: WordList, call: ToolCall): Set[str] =
    list.keys().filter(act => list.get(act).intersect(call) != Set())
}
