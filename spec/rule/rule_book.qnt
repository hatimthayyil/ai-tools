// The operations on the rule book: Add, Change and Remove.
//
// Each gives the book after it, or the reason why it is refused.
module rule_book {
  import rule.Rule from "./rule"
  import rule.RuleBook from "./rule"
  import rule.isValid from "./rule"

  // Refusal: Why an operation is refused.
  type Refusal =
    // The name, the act or what the rule says is empty.
    | RuleIsInvalid
    | NameIsTaken
    | NameIsAbsent

  // Result: What an operation gives.
  type Result = NewBook(RuleBook) | Refused(Refusal)

  // Add: Enters a valid rule under a name that no rule in the book has.
  pure def addRule(book: RuleBook, name: str, added: Rule): Result =
    if (not(isValid(name, added))) Refused(RuleIsInvalid)
    else if (book.keys().contains(name)) Refused(NameIsTaken)
    else NewBook(book.put(name, added))

  // Change: Puts a valid rule in the place of the one that has this name.
  pure def changeRule(book: RuleBook, name: str, changed: Rule): Result =
    if (not(isValid(name, changed))) Refused(RuleIsInvalid)
    else if (not(book.keys().contains(name))) Refused(NameIsAbsent)
    else NewBook(book.set(name, changed))

  // Remove: Takes the rule that has this name out of the book.
  pure def removeRule(book: RuleBook, name: str): Result =
    if (not(book.keys().contains(name))) Refused(NameIsAbsent)
    else NewBook(book.keys().exclude(Set(name)).mapBy(other => book.get(other)))

  // The rules in the book on this act. Add tells its author which rules were on
  // the act of the new one before it.
  pure def rulesOn(book: RuleBook, act: str): RuleBook =
    book.keys().filter(name => book.get(name).act == act)
      .mapBy(name => book.get(name))
}
