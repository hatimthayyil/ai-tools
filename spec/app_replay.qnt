/// Fixed sequences of the steps of `app.qnt`, for the tests in `src/app/replay.rs` to repeat on a
/// store in a temporary folder and on the server's own router. Every step is given its values, so a
/// sequence always runs the same. After each step every property of `app.qnt` is checked.
///
/// `quint test spec/app_replay.qnt --max-samples 1` runs them without a store.
module app_replay {
  import app.* from "./app"

  /// What the last step did, for the tests to do the same.
  type Step =
    | Begun({ name: str, store: Store })
    | Started({ server: Server })
    | Asked({ request: HttpRequest, reply: Reply })
    // Every request that could be made, with the reply to each.
    | AskedAll({ replies: HttpRequest -> Reply })
    | Changed({ store: Store })
    | Stopped

  // Quint Connect reads each step from this variable.
  var lastAction: Step

  action beginsWith(name, s) = all { initWith(s), lastAction' = Begun({ name: name, store: s }) }

  run begins(name, s) = beginsWith(name, Folders(s)).expect(everyRuleHolds)
  run starts_ = all { start, lastAction' = Started({ server: started(starts + 1, store) }) }
    .expect(everyRuleHolds)
  run asks(r) = all { ask(r), lastAction' = Asked({ request: r, reply: replyNow(server, r) }) }
    .expect(everyRuleHolds)
  run changes(s) = all { change(s), lastAction' = Changed({ store: s }) }.expect(everyRuleHolds)
  run stops = all { stop, lastAction' = Stopped }.expect(everyRuleHolds)
  /// Nothing changes: the replies are those that would be given.
  run asksAll = all {
    change(store),
    lastAction' = AskedAll({ replies: requestsAt(starts).mapBy(r => replyNow(server, r)) }),
  }

  pure def whole(turns, newest) = Whole({ turns: turns, newest: Some(newest) })
  pure val empty = Whole({ turns: 0, newest: None })
  pure def folder(id, threads) = { id: id, isRefused: false, threads: threads }

  /// What the user's browser asks: he opens the address, and the page then has the cookie.
  pure def opens(route, cookies) =
    { route: route, cookies: cookies, host: ThisHost, origin: NoOrigin, madeBy: TheUser }
  /// What the page asks by itself.
  pure def loads(route, cookies) = { ...opens(route, cookies), madeBy: OwnPage }
  /// The names of the rows.
  def rows = match server {
    | Serving(s) => s.index.foldl([], (l, p) => l.append((p.folder,
        p.threads.foldl([], (ts, t) => ts.append(t.name)))))
    | _ => []
  }

  // ----- The index -----

  /// In "kiln", "glaze" is damaged, and "main" lost only its record of its sessions' files. "bench"
  /// is refused, "oven" has no id, and "wheel" is no project's folder. "glaze" can be read, and has no
  /// thread.
  run whatCannotBeReadIsListedTest = begins("what cannot be read is listed", Map(
      "anvil" -> folder("a", Map("main" -> whole(1, 3))),
      "bench" -> { id: "b", isRefused: true, threads: Map("main" -> whole(1, 9)) },
      "glaze" -> folder("d", Map()),
      "kiln" -> folder("c", Map("aside" -> empty, "glaze" -> Damaged,
        "main" -> NoSources({ turns: 2, newest: Some(6) }), "main.pair" -> whole(1, 4))),
      "oven" -> folder("", Map("main" -> whole(1, 8))),
      "wheel" -> folder("", Map())))
    .then(starts_)
    .expect(rows == [
      ("anvil", ["main"]), ("bench", []), ("glaze", []),
      ("kiln", ["aside", "glaze", "main", "main.pair"]), ("oven", []),
    ])

  /// Both have the error, and both keep their threads. Neither is unreadable, so the
  /// server serves though every project has an error.
  run twoFoldersShareAnIdTest = begins("two folders share an id", Map(
      "anvil" -> folder("a", Map("main" -> whole(1, 3))),
      "kiln" -> folder("a", Map("main" -> whole(2, 6)))))
    .then(starts_)
    .expect(rows == [("anvil", ["main"]), ("kiln", ["main"])])

  // ----- The server's life -----

  /// No folder of projects ends it, and so does a folder where no project can be read, be it the only
  /// one. An empty folder is an empty index. A project whose every thread is damaged is an index.
  run nothingCanBeReadTest = beginsWith("nothing can be read", NoFolder).expect(everyRuleHolds)
    .then(starts_)
    .expect(server == Ended(NoProjects))
    .then(changes(Folders(Map())))
    .then(starts_)
    .expect(server == Serving({ start: 2, index: [] }))
    .then(stops)
    .then(changes(Folders(Map("kiln" -> { id: "a", isRefused: true, threads: Map() }))))
    .then(starts_)
    .expect(server == Ended(NoneReadable))
    .then(changes(Folders(Map("kiln" -> folder("a", Map("main" -> Damaged))))))
    .then(starts_)
    .expect(rows == [("kiln", ["main"])])

  /// A turn is added and a project appears while the server runs. It shows them once it is started
  /// again.
  run theStoreChangesTest = {
    val kiln = folder("a", Map("main" -> whole(1, 3)))
    val more = Map(
      "anvil" -> folder("b", Map("main" -> whole(1, 9))),
      "kiln" -> folder("a", Map("main" -> whole(2, 8))))
    begins("the store changes", Map("kiln" -> kiln))
      .then(starts_)
      .then(asks(opens(Enter(SecretOf(1)), Set())))
      .then(changes(Folders(more)))
      .then(asks(loads(Stream, Set(CookieOf(1)))))
      .expect(reply == Index(indexOf(Map("kiln" -> kiln))))
      .then(stops)
      .then(starts_)
      .then(asks(opens(Enter(SecretOf(2)), Set(CookieOf(1)))))
      .then(asks(loads(Stream, Set(CookieOf(2)))))
      .expect(reply == Index(indexOf(more)))
  }

  // ----- The gate -----

  pure val one = Map("kiln" -> folder("a", Map("main" -> whole(1, 3))))

  /// The user opens the page and its stream too early, then the address, then the page. A second browser
  /// opens the address after him. Then every request there is, each way it can be made.
  run theSecretLetsABrowserInTest = begins("the secret lets a browser in", one)
    .then(starts_)
    .then(asks(opens(Page, Set())))
    .expect(reply == Refused)
    .then(asks(loads(Stream, Set())))
    .expect(reply == Refused)
    .then(asks(opens(Enter(Guess), Set())))
    .expect(reply == Refused and letIn == Set())
    .then(asks(opens(Enter(SecretOf(1)), Set())))
    .expect(reply == Cookie(1) and letIn == Set(1))
    .then(asks(opens(Page, Set(CookieOf(1)))))
    .expect(reply == Blank)
    .then(asks(loads(Stream, Set(CookieOf(1)))))
    .expect(isIndex(reply))
    .then(asks(opens(Enter(SecretOf(1)), Set())))
    .expect(reply == Cookie(1))
    .then(asksAll)

  /// The secret and the cookie of a start are worth nothing to the next one, on the same port.
  run anEarlierStartIsOverTest = begins("an earlier start is over", one)
    .then(starts_)
    .then(asks(opens(Enter(SecretOf(1)), Set())))
    .then(stops)
    .then(starts_)
    .then(asks(opens(Page, Set(CookieOf(1)))))
    .expect(reply == Refused)
    .then(asks(opens(Enter(SecretOf(1)), Set(CookieOf(1)))))
    .expect(reply == Refused)
    .then(asks(opens(Enter(SecretOf(2)), Set(CookieOf(1)))))
    .then(asks(opens(Page, Set(CookieOf(2)))))
    .expect(reply == Blank)
    .then(asks(loads(Stream, Set(CookieOf(2)))))
    .expect(isIndex(reply))
    .then(asksAll)
}
