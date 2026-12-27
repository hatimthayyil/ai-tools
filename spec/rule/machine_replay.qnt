// Runs of the machine for the test in `src/rule/replay.rs` to repeat in Rust.
//
// Each operation is the machine's own. After each one the run takes a look: a
// step that changes nothing and says what the machine is then. The Rust does
// the operations, and is compared at each look.
module machine_replay {
  import rule.* from "./rule"
  import rule_book.RuleIsInvalid from "./rule_book"
  import rule_book.NameIsTaken from "./rule_book"
  import rule_book.NameIsAbsent from "./rule_book"
  import word_list.Pattern from "./word_list"
  import word_list.WordList from "./word_list"
  import word_list.ToolCall from "./word_list"
  import hook.* from "./hook"
  import outcome.* from "./outcome"

  // The rules of `machine_small.qnt`, each with a name for the runs to use. The
  // last two are invalid.
  pure val wajibOnCommit: Rule =
    { act: "commit", hukm: Wajib, says: "Name the files to commit.",
      shart: "", mani: "", hikma: "Other files may be someone else's." }
  pure val mubahOnCommit: Rule =
    { act: "commit", hukm: Mubah, says: "Commit as often as you like.",
      shart: "", mani: "", hikma: "" }
  pure val haramOnPush: Rule =
    { act: "push", hukm: Haram, says: "Do not push over another's commits.",
      shart: "", mani: "The branch is yours alone.", hikma: "" }
  pure val makruhOnPush: Rule =
    { act: "push", hukm: Makruh, says: "Avoid pushing half-done work.",
      shart: "Others read the branch.", mani: "", hikma: "" }
  pure val mandubOnCommit: Rule =
    { act: "commit", hukm: Mandub, says: "Say why in the message.",
      shart: "", mani: "", hikma: "" }
  pure val haramOnDelete: Rule =
    { act: "delete a file", hukm: Haram, says: "Do not delete unsaved work.",
      shart: "", mani: "", hikma: "" }
  pure val onNoAct: Rule =
    { act: "", hukm: Wajib, says: "Run the tests.",
      shart: "", mani: "", hikma: "" }
  pure val saysNothing: Rule =
    { act: "push", hukm: Wajib, says: "",
      shart: "", mani: "", hikma: "" }

  pure val rules: Set[Rule] = Set(wajibOnCommit, mubahOnCommit, haramOnPush,
    makruhOnPush, mandubOnCommit, haramOnDelete, onNoAct, saysNothing)

  import machine(
    // "" is no valid name.
    NAMES = Set("a", "b", "c", ""),
    RULES = rules,
    ACTS = Set("commit", "push"),
    PATTERNS = Set("git commit", "but commit", "git push")
  ).* from "./machine"

  // An operation with all that it is given, or a look.
  type Action =
    | Begun
    | AddRule({ name: str, added: Rule })
    | ChangeRule({ name: str, changed: Rule })
    | RemoveRule({ name: str })
    | SetPatterns({ act: str, patterns: Set[Pattern] })
    | AskHook({ call: ToolCall })
    // Changes nothing, and says what the machine is then.
    | Look({ book: RuleBook, wordList: WordList, outcome: Outcome })

  // Quint Connect reads each step from this variable.
  var lastAction: Action

  // The operations.

  action begins: bool = all {
    init,
    lastAction' = Begun,
  }

  action adds(name: str, added: Rule): bool = all {
    addRule(name, added),
    lastAction' = AddRule({ name: name, added: added }),
  }

  action changes(name: str, changed: Rule): bool = all {
    changeRule(name, changed),
    lastAction' = ChangeRule({ name: name, changed: changed }),
  }

  action removes(name: str): bool = all {
    removeRule(name),
    lastAction' = RemoveRule({ name: name }),
  }

  action sets(act: str, patterns: Set[Pattern]): bool = all {
    setPatterns(act, patterns),
    lastAction' = SetPatterns({ act: act, patterns: patterns }),
  }

  action asks(call: ToolCall): bool = all {
    askHook(call),
    lastAction' = AskHook({ call: call }),
  }

  // The look.
  action looks: bool = all {
    book' = book,
    wordList' = wordList,
    outcome' = outcome,
    lastAction' = Look({ book: book, wordList: wordList, outcome: outcome }),
  }

  // Every reason to refuse. An invalid rule is refused as invalid under a name
  // that is taken, too.
  run everyRefusalTest =
    begins.then(looks)
      .then(adds("a", wajibOnCommit)).expect(outcome == Added(Map()))
      .then(looks)
      .then(adds("a", haramOnPush)).expect(outcome == NotDone(NameIsTaken))
      .then(looks)
      .then(adds("a", onNoAct)).expect(outcome == NotDone(RuleIsInvalid))
      .then(looks)
      .then(adds("", haramOnPush)).expect(outcome == NotDone(RuleIsInvalid))
      .then(looks)
      .then(changes("b", haramOnPush)).expect(outcome == NotDone(NameIsAbsent))
      .then(looks)
      .then(changes("a", saysNothing)).expect(outcome == NotDone(RuleIsInvalid))
      .then(looks)
      .then(removes("b")).expect(outcome == NotDone(NameIsAbsent))
      .then(looks)

  // Add tells of the rules that are on the act then, and of no others.
  run aRuleIsAddedChangedAndRemovedTest =
    begins.then(looks)
      .then(adds("a", wajibOnCommit)).expect(outcome == Added(Map()))
      .then(looks)
      .then(adds("b", mubahOnCommit))
      .expect(outcome == Added(Map("a" -> wajibOnCommit)))
      .then(looks)
      .then(changes("b", haramOnPush)).expect(outcome == Done)
      .then(looks)
      .then(adds("c", mandubOnCommit))
      .expect(outcome == Added(Map("a" -> wajibOnCommit)))
      .then(looks)
      .then(removes("a")).expect(outcome == Done)
      .then(looks)

  // The hook's answers as the word list changes, with a rule of each hukm in
  // the book, and one on an act that the list never has.
  run theHookAnswersTest =
    begins.then(looks)
      .then(adds("wajib", wajibOnCommit)).expect(outcome == Added(Map()))
      .then(looks)
      .then(adds("mubah", mubahOnCommit))
      .expect(outcome == Added(Map("wajib" -> wajibOnCommit)))
      .then(looks)
      .then(adds("haram", haramOnPush)).expect(outcome == Added(Map()))
      .then(looks)
      .then(adds("makruh", makruhOnPush))
      .expect(outcome == Added(Map("haram" -> haramOnPush)))
      .then(looks)
      .then(adds("mandub", mandubOnCommit))
      .expect(outcome ==
        Added(Map("wajib" -> wajibOnCommit, "mubah" -> mubahOnCommit)))
      .then(looks)
      .then(adds("unlisted", haramOnDelete)).expect(outcome == Added(Map()))
      .then(looks)
      .then(asks(Set("but commit")))
      .expect(outcome == Answered({ call: Set("but commit"), answer: Map() }))
      .then(looks)
      .then(sets("commit", Set("git commit", "but commit")))
      .expect(outcome == Done)
      .then(looks)
      .then(sets("push", Set("git push"))).expect(outcome == Done)
      .then(looks)
      .then(asks(Set()))
      .expect(outcome == Answered({ call: Set(), answer: Map() }))
      .then(looks)
      .then(asks(Set("but commit")))
      .expect(outcome == Answered({ call: Set("but commit"), answer: Map(
        "wajib" -> { kind: Reminder, shown: wajibOnCommit },
        "mandub" -> { kind: Note, shown: mandubOnCommit },
      ) }))
      .then(looks)
      .then(asks(Set("but commit", "git push")))
      .expect(outcome == Answered({
        call: Set("but commit", "git push"),
        answer: Map(
          "wajib" -> { kind: Reminder, shown: wajibOnCommit },
          "mandub" -> { kind: Note, shown: mandubOnCommit },
          "haram" -> { kind: Warning, shown: haramOnPush },
          "makruh" -> { kind: Note, shown: makruhOnPush },
        ),
      }))
      .then(looks)
      .then(sets("commit", Set())).expect(outcome == Done)
      .then(looks)
      .then(asks(Set("but commit")))
      .expect(outcome == Answered({ call: Set("but commit"), answer: Map() }))
      .then(looks)

  // Any one operation, as the machine's `step` picks it.
  action anyAct: bool = {
    nondet name = NAMES.oneOf()
    nondet given = RULES.oneOf()
    nondet act = ACTS.oneOf()
    nondet patterns = PATTERNS.powerset().oneOf()
    any {
      adds(name, given),
      changes(name, given),
      removes(name),
      sets(act, patterns),
      asks(patterns),
    }
  }

  // Any sequence of the operations. A look is a step too, so 20 operations are
  // 40 steps.
  action anyStep: bool = match lastAction {
    | Look(_) => anyAct
    | _ => looks
  }
}
