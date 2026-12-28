// A rule, and the book that holds the rules. This is the first file of the
// specification of `ai rule`.
//
// The specification models a rule book: a small list of rules that Hatim and
// his agents keep. When an agent makes a tool call, a hook shows the rules that
// speak to what the call does, and the agent reads them beside the call's
// result. The hook only shows them. It does not allow or refuse a call.
//
//   rule.qnt            a rule and the book
//   rule_book.qnt       Add, Change and Remove
//   word_list.qnt       which acts a tool call is recognised as
//   hook.qnt            which rules the hook shows for a tool call
//   outcome.qnt         what an operation tells the one who asked for it
//   machine.qnt         all of it, changed by one operation at a time
//   machine_small.qnt   the machine at a small size, with what always holds
//   machine_replay.qnt  runs of the machine for a test to repeat in Rust
//
// What it leaves out:
// - What shart, mani and hikma say. They are words for the agent to read, and
//   nothing here depends on them.
// - How a pattern matches the text of a tool call, and the order and the
//   wording in which rules are shown.
// - Whether two rules clash. Add gives the rules that are already on the same
//   act, and the author judges.
// - Principles, links and exceptions between rules, rukhsa, where a rule comes
//   from, when, where and whom it binds, whether it is confirmed, and any
//   blocking of a tool call.
//
// Where there was a choice:
// - A refused operation is a step of the machine. It gives a reason and changes
//   nothing.
// - An invalid rule is refused as invalid, whether or not its name is taken.
// - A rule may name an act that the word list does not have. The hook does not
//   show it until the list has the act.
// - Taking an act out of the word list when it is not there is not refused. It
//   changes nothing.
module rule {
  // Hukm: How binding a rule is.
  type Hukm = Wajib | Mandub | Mubah | Makruh | Haram

  // Rule: What to show an agent about something that it does. In shart, mani
  // and hikma, "" means none.
  type Rule = {
    // What the agent is about to do, such as "commit". It triggers the rule.
    // Quint keeps the word "action" for itself.
    act: str,
    hukm: Hukm,
    // The rule in plain words, shown to the agent.
    says: str,
    // A condition that must hold.
    shart: str,
    // Something that stops the rule.
    mani: str,
    // The reason.
    hikma: str,
  }

  // Rule book: Rules by name, so that no two have the same one.
  type RuleBook = str -> Rule

  // Whether a rule can be in a book under this name.
  pure def isValid(name: str, given: Rule): bool = and {
    name != "",
    given.act != "",
    given.says != "",
  }
}
