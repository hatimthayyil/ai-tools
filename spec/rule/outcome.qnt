// What an operation tells the one who asked for it.
module outcome {
  import rule.RuleBook from "./rule"
  import rule_book.Refusal from "./rule_book"
  import word_list.ToolCall from "./word_list"
  import hook.Answer from "./hook"

  type Outcome =
    // Change, Remove or Set the patterns was done. There is no more to tell.
    | Done
    // Add was done. These rules were already on the act of the new one.
    | Added(RuleBook)
    // Add, Change or Remove was refused.
    | NotDone(Refusal)
    // The hook was asked about this tool call, and gave this answer.
    | Answered({ call: ToolCall, answer: Answer })
}
