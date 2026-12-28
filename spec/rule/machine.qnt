// The machine: one rule book and one word list, changed by one operation at a
// time.
//
// The operations are Add, Change, Remove, Set the patterns of an act, and Ask
// the hook. A refused operation is a step too: it changes only what was told.
module machine {
  import rule.Rule from "./rule"
  import rule.RuleBook from "./rule"
  import rule_book from "./rule_book"
  import rule_book.Refusal from "./rule_book"
  import rule_book.Result from "./rule_book"
  import rule_book.NewBook from "./rule_book"
  import rule_book.Refused from "./rule_book"
  import word_list from "./word_list"
  import word_list.Pattern from "./word_list"
  import word_list.ToolCall from "./word_list"
  import word_list.WordList from "./word_list"
  import hook from "./hook"
  import hook.Answer from "./hook"
  import outcome.* from "./outcome"

  // What `step` chooses from. A test may give other values.
  const NAMES: Set[str]
  const RULES: Set[Rule]
  // The acts whose patterns `step` sets. A rule may name another act.
  const ACTS: Set[str]
  const PATTERNS: Set[Pattern]

  var book: RuleBook
  var wordList: WordList
  // What the last operation told the one who asked for it.
  var outcome: Outcome

  // No rules and no patterns yet.
  action init: bool = all {
    book' = Map(),
    wordList' = Map(),
    outcome' = Done,
  }

  // Sets the book to what an operation gives, and tells `told`. If the
  // operation is refused, leaves the book as it is and tells why.
  action setBook(result: Result, told: Outcome): bool = all {
    book' = match result {
      | NewBook(after) => after
      | Refused(_) => book
    },
    wordList' = wordList,
    outcome' = match result {
      | NewBook(_) => told
      | Refused(why) => NotDone(why)
    },
  }

  action addRule(name: str, added: Rule): bool =
    setBook(rule_book::addRule(book, name, added),
      Added(rule_book::rulesOn(book, added.act)))

  action changeRule(name: str, changed: Rule): bool =
    setBook(rule_book::changeRule(book, name, changed), Done)

  action removeRule(name: str): bool =
    setBook(rule_book::removeRule(book, name), Done)

  action setPatterns(act: str, patterns: Set[Pattern]): bool = all {
    book' = book,
    wordList' = word_list::setPatterns(wordList, act, patterns),
    outcome' = Done,
  }

  action askHook(call: ToolCall): bool = all {
    book' = book,
    wordList' = wordList,
    outcome' = Answered(
      { call: call, answer: hook::answerTo(book, wordList, call) }),
  }

  // Any one operation. A tool call may match any of the patterns, or none.
  action step: bool = {
    nondet name = NAMES.oneOf()
    nondet given = RULES.oneOf()
    nondet act = ACTS.oneOf()
    nondet patterns = PATTERNS.powerset().oneOf()
    any {
      addRule(name, given),
      changeRule(name, given),
      removeRule(name),
      setPatterns(act, patterns),
      askHook(patterns),
    }
  }
}
