// The hook: which rules an agent is shown for a tool call that it makes. It
// reads them beside the call's result.
module hook {
  import rule.* from "./rule"
  import word_list.WordList from "./word_list"
  import word_list.ToolCall from "./word_list"
  import word_list.actsOf from "./word_list"

  // Kind: How a rule is put to the agent.
  type Kind = Warning | Reminder | Note

  // Answer: The rules that the hook shows, by name, each with its kind.
  type Answer = str -> { kind: Kind, shown: Rule }

  // The kind that each hukm gives. Mubah has none, and such a rule is not
  // shown.
  pure val kindOf: Hukm -> Kind = Map(
    Haram -> Warning,
    Wajib -> Reminder,
    Makruh -> Note,
    Mandub -> Note,
  )

  // The hook's answer for a tool call: every rule in the book whose act the
  // call is recognised as, and whose hukm has a kind.
  pure def answerTo(book: RuleBook, list: WordList, call: ToolCall): Answer =
    book.keys()
      .filter(name => and {
        actsOf(list, call).contains(book.get(name).act),
        kindOf.keys().contains(book.get(name).hukm),
      })
      .mapBy(name =>
        { kind: kindOf.get(book.get(name).hukm), shown: book.get(name) })
}
