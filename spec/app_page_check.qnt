// An example of `app_page.qnt` for checking it, and no part of the specification: a few moves, so that
// Veil goes through every state of it. Random runs take `init` and `step` of `app_page.qnt` itself.
//
//   quint verify spec/app_page_check.qnt --backend veil --main app_page_small \
//     --init exampleInit --step exampleStep --invariants <the names in everyRuleHolds>
module app_page_small {
  import app_core as core from "./app_core"
  import app_tab as tab from "./app_tab"
  import app_page.* from "./app_page"

  // The most of each: the numbers in `app_page.qnt` grow without end.
  pure val STREAMS = 2
  pure val EVENTS = 1
  pure val PICKS = 1       // that wait

  // The page is loaded at one thread, and the user picks another. Threads are read in turn, and each has
  // two blocks. No event is lost and the page is not hidden: the properties ask of every state what
  // either would do in it.
  pure def movesOf(w: World): Set[Move] = Set(
    Set(Asks, Attaches, Told, ToldInVain, Breaks),
    Set(Sends, Arrives, Hears, Forgets, Picks(core::At(tab::OVEN))),
    w.closed.map(s => Notices(s)),
    w.tabs.reading.filter(r => w.tabs.reading.forall(x => r.number <= x.number)).map(r =>
      IsRead({ read: r, said: core::Blocks(core::listOf(50, [2])) })),
  ).flatten().filter(m => canBe(w, m))

  action exampleInit = begin(core::At(tab::KILN), true)
  action exampleStep = {
    nondet m = movesOf(world).oneOf()
    all {
      match m {
        | Picks(_) => world.page.picked.length() < PICKS
        | Attaches => world.tabs.streams < STREAMS
        | Sends => sent.length() < EVENTS
        | _ => true
      },
      happen(m),
    }
  }
}
