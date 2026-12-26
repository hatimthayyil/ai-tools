// Examples of `app.qnt` for checking it, and no part of the specification.
//
//   app_small   two starts of the server and a few stores: Veil goes through every state of it
//   app_wide    any of thousands of stores: for random runs
//
// Each has its own first state and steps, `exampleInit` and `exampleStep`.
//
//   quint verify spec/app_check.qnt --backend veil --main app_small \
//     --init exampleInit --step exampleStep --invariants <the names in everyRuleHolds>
module app_small {
  import app.* from "./app"

  action exampleInit = init
  action exampleStep = any {
    all { starts < 2, start },
    stop,
    { nondet s = STORES.oneOf() change(s) },
    { nondet r = requestsAt(starts).oneOf() ask(r) },
  }
}

module app_wide {
  import app.* from "./app"

  // What a random run should reach, or it says little.
  val theIndexIsSeen = isIndex(reply)
  val theIndexIsSeenAfterARestart = isIndex(reply) and letIn.contains(starts - 1)
  val theStoreChangedSinceItWasRead = isIndex(reply) and store != readFrom
  val twoShareAnId = match server {
    | Serving(s) => items(s.index).exists(p => p.hasError and p.threads != [])
    | _ => false
  }

  // Three folders, each any of 187 things. One with the id "-" is not there.
  pure val NAMES = Set("anvil", "kiln", "wheel")
  pure val THREADS = Set(Damaged, Whole({ turns: 0, newest: None }),
    Whole({ turns: 2, newest: Some(3) }), Whole({ turns: 1, newest: Some(5) }),
    NoSources({ turns: 2, newest: Some(3) }))
  pure val FOLDERS: Set[Folder] = tuples(Set("", "a", "b"), Set(false, true),
      Set("main", "main.pair").powerset().map(ns => ns.setOfMaps(THREADS)).flatten())
    .map(((i, r, t)) => { id: i, isRefused: r, threads: t })
    .union(Set({ id: "-", isRefused: false, threads: Map() }))

  // One store in ten has no folder of projects.
  pure def storeOf(fs: str -> Folder, n: int): Store = if (n == 1) NoFolder else
    Folders(fs.keys().filter(k => fs.get(k).id != "-").mapBy(k => fs.get(k)))

  action exampleInit = {
    nondet fs = NAMES.setOfMaps(FOLDERS).oneOf()
    nondet n = 1.to(10).oneOf()
    initWith(storeOf(fs, n))
  }
  action changeAny = {
    nondet fs = NAMES.setOfMaps(FOLDERS).oneOf()
    nondet n = 1.to(10).oneOf()
    change(storeOf(fs, n))
  }
  action askAny = {
    nondet r = requestsAt(starts).oneOf()
    ask(r)
  }
  // What a browser does, so that a run often gets past the gate.
  action askWell = {
    nondet route = Set(Page, Stream).oneOf()
    val isIn = letIn.contains(starts)
    ask({ route: if (isIn) route else Enter(SecretOf(starts)), host: ThisHost, origin: NoOrigin,
      cookies: if (isIn) Set(CookieOf(starts)) else Set(), madeBy: TheUser })
  }
  action exampleStep = any { start, changeAny, askAny, askWell, askWell, stop }
}
