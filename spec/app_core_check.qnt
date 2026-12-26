// Examples of `app_core.qnt` for checking it, and no part of the specification.
//
//   app_core_small   two threads and up to eight requests: Veil goes through every state of it
//   app_core_wide    any index and lists of some size: for random runs
//
// Each has its own first state and steps, `exampleInit` and `exampleStep`.
// A random run checks the seven properties of an event for every event in `eventsNow`, at each state that
// it reaches. It does not check them for the event that it takes, if that has another bound, index or
// list than those there. What such an event leads to is checked by the other nine.
//
//   quint verify spec/app_core_check.qnt --backend veil --main app_core_small \
//     --init exampleInit --step exampleStep --invariants <the names in everyRuleHolds>
module app_core_small {
  import app as shelf from "./app"
  import app_core.* from "./app_core"

  pure val MOST = 8    // requests
  pure def one(folder: str, time: int): shelf::Project = {
    folder: folder, id: folder, hasError: false,
    threads: [{ name: "main", turns: shelf::Some(1), lastActive: shelf::Some(time), hasError: false }],
  }
  pure val INDEX: List[shelf::Project] = [one("oven", 1), one("kiln", 2)]

  // Two bounds, both threads, one that is not there, and none. Lists shorter and longer than a bound.
  pure def eventsOf(requests: List[Request]): Set[Event] = Set(
    Start(3), Start(5), Open(Nowhere), Open(At({ project: "kiln", name: "main" })),
    Open(At({ project: "oven", name: "main" })), Open(At({ project: "oven", name: "aside" })),
  ).union(items(requests).filter(r => isToServer(r)).map(r => match r {
    | ForIndex(_) => Set(Projects(INDEX), Projects([]), Failure("x"))
    | _ => Set(Blocks([]), Blocks(listOf(10, [1, 1])), Blocks(listOf(20, [1, 3])), Failure("x"))
  }.map(s => Answer({ to: r, said: s }))).flatten())

  action exampleInit = begin
  action exampleStep = {
    nondet e = eventsOf(made).oneOf()
    all { made.length() + after(core, e).asks.length() <= MOST, happen(e) }
  }
}

module app_core_wide {
  import app as shelf from "./app"
  import app_core.* from "./app_core"

  // What a random run should reach, or it says little.
  val aListIsOnScreen = onScreen(viewOf(core)) != Set()
  val aListFailedAndCameLater = asked(made).exists(t => isLoaded(shownIn(core, t)) and
    items(made).exists(r => isForList(r) and threadOf(r) == t and numberOf(r) < latest(made, t)))
  val aWindowIsCut = asked(made).exists(t =>
    match shownIn(core, t) { | Loaded(l) => l.above > 0 | _ => false })
  val twoListsAreThere = asked(made).filter(t => isLoaded(shownIn(core, t))).size() > 1
  val aThreadIsNotFound = match viewOf(core).screen { | NotFound(_) => true | _ => false }

  // Every list without repetition of members of `s`, up to three long.
  pure def orders(s: Set[str]): Set[List[str]] = Set(1, 2, 3).fold(Set([]), (l, _) =>
    l.union(l.map(o => s.filter(x => not(items(o).contains(x))).map(x => o.append(x))).flatten()))
  pure val FOLDERS: Set[List[str]] = orders(Set("kiln", "oven", "wheel"))
  // The threads of a project, each damaged (0) or active at a time from 1 to 3.
  pure val ROWS: Set[List[shelf::ThreadRow]] = orders(Set("main", "aside", "bench")).map(l =>
    l.indices().setOfMaps(Set(0, 1, 2, 3)).map(times => range(0, l.length()).foldl([], (rows, i) =>
      rows.append(if (times.get(i) == 0)
        { name: l[i], turns: shelf::None, lastActive: shelf::None, hasError: true }
      else {
        name: l[i], turns: shelf::Some(1), lastActive: shelf::Some(times.get(i)), hasError: false,
      })))).flatten()
  // Up to four turns, each of one to three blocks.
  pure val TURNS: Set[List[int]] = Set(1, 2, 3, 4).fold(Set([]), (l, _) =>
    l.union(l.map(t => Set(1, 2, 3).map(n => t.append(n))).flatten()))

  action exampleInit = begin
  action exampleStep = {
    nondet kind = 1.to(12).oneOf()
    nondet t = THREADS.oneOf()
    nondet bound = Set(3, 4, 5, 7).oneOf()
    nondet i = 0.to(11).oneOf()
    nondet folders = FOLDERS.oneOf()
    nondet rows = Set("kiln", "oven", "wheel").setOfMaps(ROWS).oneOf()
    nondet turns = TURNS.oneOf()
    nondet from = Set(0, 50).oneOf()
    val asks = made.select(r => isToServer(r))
    happen(
      if (kind == 1) Start(bound)
      else if (kind == 2) Open(Nowhere)
      else if (kind <= 5) Open(At(t))
      else if (asks == []) Start(bound)
      else {
        // One of the two latest requests more often than an earlier one.
        val ago = if (i < 6) i % min(2, asks.length()) else i % asks.length()
        val r = asks[asks.length() - 1 - ago]
        Answer({ to: r, said:
          if (kind == 6 or (kind == 7 and numberOf(r) > 1)) Failure("x")
          else if (isForList(r)) Blocks(listOf(100 * numberOf(r) + from, turns))
          else Projects(mapped(folders, f =>
            { folder: f, id: f, hasError: false, threads: rows.get(f) })) })
      })
  }
}
