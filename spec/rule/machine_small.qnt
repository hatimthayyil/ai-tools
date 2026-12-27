// The machine at a small size: what always holds, and what a run should reach.
//
// `quint run` checks every invariant here in every state of a run, and counts
// the runs that reach each observation.
module machine_small {
  import rule.* from "./rule"
  import rule_book.* from "./rule_book"
  import word_list.WordList from "./word_list"
  import word_list.ToolCall from "./word_list"
  import word_list.actsOf from "./word_list"
  import hook.* from "./hook"
  import outcome.* from "./outcome"

  // Rules made up for this file. Among the first five is one of each hukm. The
  // sixth is on an act that no pattern identifies. The last two are invalid.
  pure val rules: Set[Rule] = Set(
    { act: "commit", hukm: Wajib, says: "Name the files to commit.",
      shart: "", mani: "", hikma: "Other files may be someone else's." },
    { act: "commit", hukm: Mubah, says: "Commit as often as you like.",
      shart: "", mani: "", hikma: "" },
    { act: "push", hukm: Haram, says: "Do not push over another's commits.",
      shart: "", mani: "The branch is yours alone.", hikma: "" },
    { act: "push", hukm: Makruh, says: "Avoid pushing half-done work.",
      shart: "Others read the branch.", mani: "", hikma: "" },
    { act: "commit", hukm: Mandub, says: "Say why in the message.",
      shart: "", mani: "", hikma: "" },
    { act: "delete a file", hukm: Haram, says: "Do not delete unsaved work.",
      shart: "", mani: "", hikma: "" },
    { act: "", hukm: Wajib, says: "Run the tests.",
      shart: "", mani: "", hikma: "" },
    { act: "push", hukm: Wajib, says: "",
      shart: "", mani: "", hikma: "" },
  )

  import machine(
    // "" is no valid name.
    NAMES = Set("a", "b", ""),
    RULES = rules,
    ACTS = Set("commit", "push"),
    PATTERNS = Set("git commit", "but commit", "git push")
  ) as small from "./machine"

  // The rule book and the word list as they were before the last step. Empty
  // until the first step. It is no part of the model: the machine does not know
  // of it.
  var before: Set[{ book: RuleBook, wordList: WordList }]

  action init: bool = all {
    small::init,
    before' = Set(),
  }

  action step: bool = all {
    before' = Set({ book: small::book, wordList: small::wordList }),
    small::step,
  }

  // What the properties look through.
  val book = small::book
  val wordList = small::wordList

  // What the last step told, each empty if the step told something else.
  val refusals: Set[Refusal] = match small::outcome {
    | NotDone(why) => Set(why)
    | _ => Set()
  }
  val reports: Set[RuleBook] = match small::outcome {
    | Added(others) => Set(others)
    | _ => Set()
  }
  val answers: Set[{ call: ToolCall, answer: Answer }] =
    match small::outcome {
      | Answered(asked) => Set(asked)
      | _ => Set()
    }

  // The names in the book that were not in it before the last step.
  def newNames(old: { book: RuleBook, wordList: WordList }): Set[str] =
    book.keys().exclude(old.book.keys())

  // ----- What always holds -----

  // Every rule in the book has a name, an act and something to say.
  invariant everyRuleIsValid = book.keys().forall(name => and {
    name != "",
    book.get(name).act != "",
    book.get(name).says != "",
  })

  // Every act in the word list has a pattern.
  invariant everyListedActHasAPattern =
    wordList.keys().forall(act => wordList.get(act) != Set())

  // The hook shows only rules that are in the book, as they are there.
  invariant theHookShowsOnlyTheBook = answers.forall(asked =>
    asked.answer.keys().forall(name => and {
      book.keys().contains(name),
      asked.answer.get(name).shown == book.get(name),
    }))

  // The hook never shows a Mubah rule.
  invariant theHookShowsNoMubahRule = answers.forall(asked =>
    asked.answer.keys().forall(name =>
      asked.answer.get(name).shown.hukm != Mubah))

  // The hook shows a rule that is not Mubah if some pattern of its act matches
  // the tool call, and only then.
  invariant theHookShowsTheRulesOfTheCall = answers.forall(asked =>
    book.keys().filter(name => book.get(name).hukm != Mubah).forall(name =>
      asked.answer.keys().contains(name) iff
        wordList.keys().exists(act => and {
          act == book.get(name).act,
          wordList.get(act).exists(pattern => asked.call.contains(pattern)),
        })))

  // A refused operation changes neither the book nor the word list.
  invariant aRefusalChangesNothing = before.forall(old =>
    refusals != Set() implies
      (old.book == book and old.wordList == wordList))

  // Asking the hook changes neither.
  invariant askingChangesNothing = before.forall(old =>
    answers != Set() implies
      (old.book == book and old.wordList == wordList))

  // A step adds, changes or removes at most one rule.
  invariant aStepChangesAtMostOneRule = before.forall(old =>
    old.book.keys().union(book.keys()).filter(name => not(and {
      old.book.keys().contains(name),
      book.keys().contains(name),
      old.book.get(name) == book.get(name),
    })).size() <= 1)

  // Add brings one new name into the book, and nothing else brings any. So Add
  // never replaces a rule, and Change never enters one.
  invariant onlyAddBringsANewName = before.forall(old =>
    newNames(old).size() == reports.size())

  // Add tells of every other rule on the act of the new one, and of no more.
  invariant addTellsOfTheRulesOnItsAct = before.forall(old =>
    reports.forall(others => newNames(old).forall(added => and {
      others.keys() == book.keys().exclude(Set(added))
        .filter(name => book.get(name).act == book.get(added).act),
      others.keys().forall(name => others.get(name) == book.get(name)),
    })))

  // ----- What a run should reach -----

  // One for each reason to refuse.
  observation anInvalidRuleWasRefused = refusals.contains(RuleIsInvalid)
  observation aTakenNameWasRefused = refusals.contains(NameIsTaken)
  observation anAbsentNameWasRefused = refusals.contains(NameIsAbsent)

  // Each operation on the book or the word list was done.
  observation addToldOfAnotherRule =
    reports.exists(others => others.keys() != Set())
  observation aRuleWasChanged = before.exists(old =>
    old.book.keys().intersect(book.keys()).exists(name =>
      old.book.get(name) != book.get(name)))
  observation aRuleWasRemoved = before.exists(old =>
    old.book.keys().exclude(book.keys()) != Set())
  observation anActWasTakenOutOfTheList = before.exists(old =>
    old.wordList.keys().exclude(wordList.keys()) != Set())

  // A tool call was recognised as two acts, and rules on both were shown.
  observation aCallWasTwoActs = answers.exists(asked => and {
    actsOf(wordList, asked.call).size() == 2,
    asked.answer.keys().map(name => asked.answer.get(name).shown.act).size()
      == 2,
  })

  // Whether the hook has just shown a rule of this hukm.
  def wasShown(hukm: Hukm): bool = answers.exists(asked =>
    asked.answer.keys().exists(name =>
      asked.answer.get(name).shown.hukm == hukm))

  observation aHaramRuleWasShown = wasShown(Haram)
  observation aWajibRuleWasShown = wasShown(Wajib)
  observation aMakruhRuleWasShown = wasShown(Makruh)
  observation aMandubRuleWasShown = wasShown(Mandub)

  // A tool call was recognised as the act of a Mubah rule, so only its hukm
  // keeps the rule from being shown.
  observation aMubahRuleWasLeftOut = answers.exists(asked =>
    book.keys().exists(name => and {
      book.get(name).hukm == Mubah,
      actsOf(wordList, asked.call).contains(book.get(name).act),
    }))

  // The hook showed a rule while the book had another whose act is not in the
  // word list.
  observation aRuleOutsideTheListWasLeftOut = answers.exists(asked => and {
    asked.answer.keys() != Set(),
    book.keys().exists(name =>
      not(wordList.keys().contains(book.get(name).act))),
  })
}
