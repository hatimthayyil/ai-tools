/// Fixed sequences of the steps of `app_core.qnt`, for the tests of `crates/app-core` to repeat on
/// the core. Every step is given its values, so a sequence always runs the same. After each step
/// every property of `app_core.qnt` is checked, for the step taken and for every other event that
/// could come next.
///
/// `quint test spec/app_core_replay.qnt --max-samples 1` runs them without the core.
module app_core_replay {
  import app as shelf from "./app"
  import app_core.* from "./app_core"

  /// What the last step did, for the tests to do the same, and what the core gives after it.
  type Step =
    | Begun({ name: str })     // a new core, for the sequence of this name
    | Happened({ event: Event, view: View, asks: List[Request] })
    // Every event that could come now, each by itself, with what it would lead to.
    | Tried({ outcomes: Event -> { view: View, asks: List[Request] } })

  // Quint Connect reads each step from this variable.
  var lastAction: Step

  run begins(name) = all { begin, lastAction' = Begun({ name: name }) }.expect(everyRuleHolds)
  run happens(e) = all {
    happen(e),
    lastAction' = Happened({
      event: e, view: viewOf(after(core, e).core), asks: after(core, e).asks,
    }),
  }.expect(everyRuleHolds)
  /// Nothing changes: the outcomes are those that would be.
  run triesAll = all {
    core' = core, made' = made, came' = came,
    lastAction' = Tried({ outcomes: eventsNow(core, made).mapBy(e =>
      { view: viewOf(after(core, e).core), asks: after(core, e).asks }) }),
  }

  run starts(name, bound) = begins(name).then(happens(Start(bound)))
  run opens(t) = happens(Open(At(t)))
  run opensNothing = happens(Open(Nowhere))
  run indexComes(ps) = happens(Answer({ to: ForIndex({ number: 1 }), said: Projects(ps) }))
  run comes(n, t, blocks) =
    happens(Answer({ to: ForList({ number: n, thread: t }), said: Blocks(blocks) }))
  run fails(n, t, error) =
    happens(Answer({ to: ForList({ number: n, thread: t }), said: Failure(error) }))

  // ----- The index of most sequences, and what a sequence says of the screen -----

  pure def row(name, turns, time) =
    { name: name, turns: shelf::Some(turns), lastActive: shelf::Some(time), hasError: false }
  pure def empty(name) = { name: name, turns: shelf::Some(0), lastActive: shelf::None, hasError: false }
  pure def project(folder, threads) =
    { folder: folder, id: folder, hasError: false, threads: threads }

  /// "kiln" and "oven" both have a thread "main". "wheel" has none.
  pure val two = [
    project("kiln", [row("main", 3, 5), row("aside", 1, 4)]), project("oven", [row("main", 2, 3)]),
  ]
  pure val kiln = { project: "kiln", name: "main" }
  pure val aside = { project: "kiln", name: "aside" }
  pure val oven = { project: "oven", name: "main" }

  run startsWithIndex(name, bound) = starts(name, bound).then(indexComes(two))

  /// Whether the page shows the list of `t` loaded, with these blocks, the last one selected.
  def shows(t, above, ids) = match viewOf(core).screen {
    | Showing(s) => s.thread == t and match s.list {
        | Loaded(l) => l.above == above and l.below == 0 and
            mapped(l.window, b => (b.id, b.isSelected)) ==
              mapped(ids, i => (i, i == ids[ids.length() - 1]))
        | _ => false
      }
    | _ => false
  }
  def isAt(t, list) = viewOf(core).screen == Showing({ thread: t, list: list })
  def asksOf(l: List[Request]): bool = match lastAction {
    | Happened(h) => h.asks == l
    | _ => false
  }

  // ----- Opening -----

  /// The user opens a thread before the start, before the index is there, and then again. The list
  /// comes with two turns, and the window begins inside the second. A second start does nothing.
  run aThreadIsOpenedTest = begins("a thread is opened")
    .then(opens(kiln))
    .expect(viewOf(core) == { index: Waiting, screen: NoThread } and asksOf([]))
    .then(triesAll)
    .then(happens(Start(3)))
    .expect(viewOf(core) == { index: Waiting, screen: NoThread } and
      asksOf([ForIndex({ number: 1 })]))
    .then(opens(kiln))
    .expect(viewOf(core) == { index: Waiting, screen: NoThread } and asksOf([]))
    .then(triesAll)
    .then(indexComes(two))
    .expect(viewOf(core).screen == NoThread)
    .then(opens(kiln))
    .expect(isAt(kiln, Waiting) and asksOf([ForList({ number: 2, thread: kiln })]))
    .then(triesAll)
    .then(comes(2, kiln, listOf(10, [1, 4])))
    .expect(shows(kiln, 2, [13, 14, 15]) and
      asksOf([IntoSight({ number: 1, block: 15 })]))
    .then(happens(Start(5)))
    .expect(shows(kiln, 2, [13, 14, 15]) and asksOf([]))
    .then(triesAll)

  /// An empty list, one shorter than the bound, one as long, and one longer by a block. In the last
  /// the window begins with a turn.
  run listsAroundTheBoundTest = startsWithIndex("lists around the bound", 5)
    .then(opens(kiln))
    .then(comes(2, kiln, []))
    .expect(isAt(kiln, Loaded({ above: 0, window: [], below: 0, turn: NoTurn })) and asksOf([]))
    .then(opens(aside))
    .then(comes(3, aside, listOf(20, [2, 2])))
    .expect(shows(aside, 0, [21, 22, 23, 24]))
    .then(opens(oven))
    .then(comes(4, oven, listOf(30, [2, 1, 2])))
    .expect(shows(oven, 0, [31, 32, 33, 34, 35]))
    .then(opens(kiln))
    .expect(asksOf([]))
    .then(triesAll)
    .then(starts("a list one longer than the bound", 5))
    .then(indexComes(two))
    .then(opens(kiln))
    .then(comes(2, kiln, listOf(10, [1, 3, 2])))
    .expect(shows(kiln, 1, [12, 13, 14, 15, 16]))

  /// The index does not hold a thread of another project's name, nor one of a project it does not
  /// have. The page says so in place of the thread that was open, and nothing is asked for. That
  /// thread's list comes meanwhile, and is there when the page goes back to it.
  run aThreadThatIsNotThereTest = startsWithIndex("a thread that is not there", 3)
    .then(opens({ project: "oven", name: "aside" }))
    .expect(viewOf(core).screen == NotFound({ project: "oven", name: "aside" }) and asksOf([]))
    .then(opens(oven))
    .then(opens({ project: "wheel", name: "main" }))
    .expect(viewOf(core).screen == NotFound({ project: "wheel", name: "main" }) and asksOf([]))
    .then(comes(2, oven, listOf(30, [2])))
    .expect(viewOf(core).screen == NotFound({ project: "wheel", name: "main" }) and asksOf([]))
    .then(opens({ project: "wheel", name: "main" }))
    .then(triesAll)
    .then(opens(oven))
    .expect(shows(oven, 0, [31, 32]) and asksOf([IntoSight({ number: 1, block: 32 })]))

  /// The user goes back to the address that names no thread, and forward again. The list of the thread
  /// is still there.
  run anAddressWithoutAThreadTest = startsWithIndex("an address without a thread", 3)
    .then(opensNothing)
    .expect(viewOf(core).screen == NoThread)
    .then(opens(kiln))
    .then(opensNothing)
    .expect(viewOf(core).screen == NoThread and asksOf([]))
    .then(comes(2, kiln, listOf(10, [2])))
    .expect(viewOf(core).screen == NoThread and asksOf([]))
    .then(opens(kiln))
    .expect(shows(kiln, 0, [11, 12]) and asksOf([IntoSight({ number: 1, block: 12 })]))
    .then(opensNothing)
    .then(triesAll)

  // ----- The order things come in -----

  /// Three threads are opened, and their lists come in another order. Only the one of the open
  /// thread shows. Going back to a list that is there asks the server for nothing, and the page is
  /// asked to bring its selection into sight again.
  run answersInAnyOrderTest = startsWithIndex("answers in any order", 3)
    .then(opens(kiln))
    .then(opens(oven))
    .then(opens(aside))
    .then(comes(3, oven, listOf(30, [4])))
    .expect(isAt(aside, Waiting) and asksOf([]))
    .then(comes(4, aside, listOf(20, [2])))
    .expect(shows(aside, 0, [21, 22]) and asksOf([IntoSight({ number: 1, block: 22 })]))
    .then(comes(2, kiln, listOf(10, [1, 1])))
    .expect(shows(aside, 0, [21, 22]) and asksOf([]))
    .then(triesAll)
    .then(opens(oven))
    .expect(shows(oven, 1, [32, 33, 34]) and asksOf([IntoSight({ number: 2, block: 34 })]))
    .then(opens(aside))
    .expect(shows(aside, 0, [21, 22]) and asksOf([IntoSight({ number: 3, block: 22 })]))

  /// Opening a thread again changes nothing while its list is waited for, nor once it is there. Going
  /// back to one that is waited for asks no more.
  run aThreadIsOpenedAgainTest = startsWithIndex("a thread is opened again", 3)
    .then(opens(kiln))
    .then(opens(kiln))
    .expect(isAt(kiln, Waiting) and asksOf([]))
    .then(opens(oven))
    .then(opens(kiln))
    .expect(isAt(kiln, Waiting) and asksOf([]))
    .then(comes(2, kiln, listOf(10, [2])))
    .then(opens(kiln))
    .expect(shows(kiln, 0, [11, 12]) and asksOf([]))

  // ----- What goes wrong -----

  /// The open thread's list fails, and the user opens it again. A second answer to the first request
  /// comes while the second is waited for, and again when the list is there: neither counts.
  run aFailedListIsAskedForAgainTest = startsWithIndex("a failed list is asked for again", 3)
    .then(opens(kiln))
    .then(fails(2, kiln, "damaged"))
    .expect(isAt(kiln, Failed("damaged")) and asksOf([]))
    .then(comes(2, kiln, listOf(10, [1])))
    .expect(isAt(kiln, Failed("damaged")) and asksOf([]))
    .then(triesAll)
    .then(opens(kiln))
    .expect(isAt(kiln, Waiting) and asksOf([ForList({ number: 3, thread: kiln })]))
    .then(comes(2, kiln, listOf(10, [1])))
    .expect(isAt(kiln, Waiting) and asksOf([]))
    .then(comes(3, kiln, listOf(40, [2])))
    .expect(shows(kiln, 0, [41, 42]))
    .then(fails(2, kiln, "damaged"))
    .then(comes(3, kiln, listOf(10, [3])))
    .expect(shows(kiln, 0, [41, 42]) and asksOf([]))
    .then(triesAll)

  /// The list of a thread fails after the user has left it. Nothing on screen says so, and going back
  /// asks for it again.
  run aListFailsOutOfSightTest = startsWithIndex("a list fails out of sight", 3)
    .then(opens(kiln))
    .then(opens(oven))
    .then(fails(2, kiln, "damaged"))
    .expect(isAt(oven, Waiting) and asksOf([]))
    .then(opens(kiln))
    .expect(isAt(kiln, Waiting) and asksOf([ForList({ number: 4, thread: kiln })]))
    .then(fails(3, oven, "gone"))
    .then(fails(4, kiln, "damaged still"))
    .expect(isAt(kiln, Failed("damaged still")))

  // ----- The sidebar -----

  /// The index fails, and what comes after it does not count.
  run theIndexFailsTest = starts("the index fails", 3)
    .then(happens(Answer({ to: ForIndex({ number: 1 }), said: Failure("no projects") })))
    .expect(viewOf(core) == { index: Failed("no projects"), screen: NoThread })
    .then(opens(kiln))
    .then(indexComes(two))
    .expect(viewOf(core) == { index: Failed("no projects"), screen: NoThread })
    .then(triesAll)

  /// The index comes in the wrong order. Two threads of "oven" were active at the same time, and so
  /// were "bench" and "oven". What has no time comes last: an empty thread, a damaged one, a project
  /// of empty threads and one without any. "anvil" and "glaze" have one id. A second index does not
  /// count.
  run theSidebarIsInOrderTest = {
    val damaged = { name: "bench", turns: shelf::None, lastActive: shelf::None, hasError: true }
    val anvil = { folder: "anvil", id: "a", hasError: true, threads: [] }
    val glaze = { folder: "glaze", id: "a", hasError: true, threads: [empty("main")] }
    starts("the sidebar is in order", 3)
      .then(indexComes([
        glaze, project("wheel", [row("main", 1, 9)]),
        project("oven", [row("aside", 1, 2), empty("kiln"), row("main.pair", 4, 5), damaged,
          row("main", 1, 5)]),
        anvil, project("bench", [row("main", 1, 5)]),
      ]))
      .expect(viewOf(core).index == Loaded([
        project("wheel", [row("main", 1, 9)]), project("bench", [row("main", 1, 5)]),
        project("oven", [row("main", 1, 5), row("main.pair", 4, 5), row("aside", 1, 2), damaged,
          empty("kiln")]),
        anvil, glaze,
      ]))
      .then(opens({ project: "oven", name: "bench" }))
      .expect(isAt({ project: "oven", name: "bench" }, Waiting))
      .then(indexComes(two))
      .expect(isAt({ project: "oven", name: "bench" }, Waiting) and asksOf([]))
      .then(triesAll)
  }

  /// There is no project. That is an index too, and no thread can be opened.
  run anEmptyIndexTest = starts("an empty index", 3)
    .then(indexComes([]))
    .expect(viewOf(core) == { index: Loaded([]), screen: NoThread })
    .then(triesAll)
}
