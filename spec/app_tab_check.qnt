// An example of `app_tab.qnt` for checking it, and no part of the specification: a few inputs, so that
// Veil goes through every state of it. Random runs take `init` and `step` of `app_tab.qnt` itself.
//
//   quint verify spec/app_tab_check.qnt --backend veil --main app_tab_small \
//     --init exampleInit --step exampleStep --invariants <the names in everyRuleHolds>
module app_tab_small {
  import app_core as core from "./app_core"
  import app_tab.* from "./app_tab"

  // The most of each: the numbers in `app_tab.qnt` grow without end.
  pure val STREAMS = 2
  pure val POSTS = 2
  pure val DRAWINGS = 1

  // A page opens one thread and picks another, and comes back having brought one block into sight. A
  // read has two blocks: what a failed one does is in `app_core_check.qnt`, and in the random runs here.
  pure def inputsOf(s: Tabs): Set[Input] = Set(
    Set({ tab: NotSaid, shown: 0 }, { tab: IsTab(1), shown: 1 })
      .map(a => Attach({ tab: a.tab, address: core::At(KILN), shown: a.shown })),
    1.to(s.streams).map(n => StreamEnded(n)), 1.to(s.streams).map(n => Draw(n)), Set(Leave(1)),
    Set(1, 2).map(n => Post({ tab: 1, number: n, event: core::Open(core::At(OVEN)) })),
    s.reading.map(r => ReadDone({ read: r, said: core::Blocks(core::listOf(50, [2])) })),
    Set(Clock(HOURS)),
  ).flatten()

  action exampleInit = begin
  action exampleStep = {
    nondet i = inputsOf(tabs).oneOf()
    all {
      match i {
        | Attach(_) => attached.length() < STREAMS
        | Post(_) => posts.length() < POSTS
        | Draw(_) => drawings.length() < DRAWINGS
        | _ => true
      },
      happen(i),
    }
  }
}
