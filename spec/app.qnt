// The specification of the server of `ai app`: which projects and threads it lists, and which requests
// it answers. The order they are shown in is the core's: `app_core.qnt`.
//
//   ai app      lists every project and thread once, prints an address with a secret, and answers
//
// `app_replay.qnt` has fixed sequences of its steps, which are to be repeated on the code. `init` and
// `step` take any steps in any order. `app_check.qnt` has examples for checking it.
module app {

  // ===== Properties =====

  // ----- What the index holds. `found` is the folders of the store as it was at the start -----
  // What makes a folder a project's, or readable, is said in full here, and not by the names that the
  // server's rules have for it, so that a fault in those cannot hide.

  // Every folder that is a project's is listed once, and no other is: it has an id, or threads.
  invariant everyProjectIsListedOnce = serving(server, readFrom, (_, index, found) => and {
    names(index, p => p.folder) ==
      found.keys().filter(f => found.get(f).id != "" or found.get(f).threads.keys() != Set()),
    index.length() == names(index, p => p.folder).size(),
  })

  // Every thread of a project that can be read is listed once, also one that cannot be read itself. A
  // project can be read if it has an id and this `ai` does not refuse it.
  invariant everyThreadIsListedOnce = serving(server, readFrom, (_, index, found) =>
    items(index).forall(p => and {
      names(p.threads, t => t.name) ==
        if (found.get(p.folder).id == "" or found.get(p.folder).isRefused) Set()
        else found.get(p.folder).threads.keys(),
      p.threads.length() == names(p.threads, t => t.name).size(),
    }))

  // An error stands exactly where something is wrong, and changes nothing beside it: a thread that is
  // whole shows its turns and its time, whatever is wrong elsewhere. What is wrong with a project is
  // that it cannot be read, or that another folder has its id.
  invariant errorsStandWhereTheyBelong = serving(server, readFrom, (_, index, found) =>
    items(index).forall(p => and {
      p.id == found.get(p.folder).id,
      p.hasError iff or {
        p.id == "", found.get(p.folder).isRefused,
        found.keys().exists(f => f != p.folder and found.get(f).id == p.id),
      },
      items(p.threads).forall(t => match found.get(p.folder).threads.get(t.name) {
        | Whole(k) => t == { name: t.name, turns: Some(k.turns), lastActive: k.newest, hasError: false }
        | NoSources(k) => t == { name: t.name, turns: Some(k.turns), lastActive: k.newest, hasError: true }
        | Damaged => t == { name: t.name, turns: None, lastActive: None, hasError: true }
      }),
    }))

  // ----- Whom the server answers. Each holds of every request that could be made now -----

  // No request without the secret is answered. The exchange needs the secret of this start, and gives
  // the cookie of this start. Every other answer needs that cookie.
  invariant nothingIsAnsweredWithoutTheSecret = everyRequest(server, (start, r, reply) => match reply {
    | Cookie(n) => n == start and r.route == Enter(SecretOf(start))
    | Refused => true
    | Blank => r.cookies.contains(CookieOf(start))
    | Index(_) => r.cookies.contains(CookieOf(start))
    | File => r.cookies.contains(CookieOf(start))
    | NothingThere => r.cookies.contains(CookieOf(start))
    | NotAsked => false
  })

  // The same over time: whoever sees the index brought the secret of this start before.
  invariant theSecretComesBeforeTheIndex = isIndex(reply) implies letIn.contains(starts)

  // A request that another page made, or that names another host, is refused whatever it brings.
  invariant noOtherPageIsAnswered = everyRequest(server, (_, r, reply) =>
    (r.host != ThisHost or r.origin == OtherOrigin or r.madeBy == OtherPage) implies reply == Refused)

  // The gate opens to the user: whoever opens the address gets the cookie, and with it the page.
  invariant theAddressLetsTheUserIn = everyRequest(server, (start, r, reply) =>
    (r.host == ThisHost and r.origin == NoOrigin and r.madeBy == TheUser) implies and {
      r.route == Enter(SecretOf(start)) implies reply == Cookie(start),
      (r.route == Page and r.cookies.contains(CookieOf(start))) implies reply == Blank,
    })

  // It opens to the page then: it gets its files, and the index on its stream, and what it sends is
  // not refused. A browser names the origin of what a page sends, and not of all that it asks for.
  invariant theOwnPageIsAnswered = everyRequest(server, (start, r, reply) => and {
      r.host == ThisHost, r.origin != OtherOrigin, r.madeBy == OwnPage,
      r.cookies.contains(CookieOf(start)),
    } implies and {
      r.route == Asset implies reply == File,
      r.route == Stream implies isIndex(reply),
      r.route == Send implies reply != Refused,
    })

  // ----- The server's life -----

  // The index is of one reading, made before the server told its address. What changes in the store
  // after that is not in any index.
  invariant everyAnswerIsOfTheStart = everyRequest(server, (_, _, reply) => match reply {
    | Index(i) => i == indexOf(foldersOf(readFrom))
    | _ => true
  })

  // It ends without an address exactly when nothing can be read: there is no folder of projects, or
  // there are projects and none is readable. No project at all is an index too, with no rows.
  invariant itEndsWhenNothingCanBeRead = {
    val found = foldersOf(readFrom)
    val projects = found.keys().filter(f =>
      found.get(f).id != "" or found.get(f).threads.keys() != Set())
    val readable = projects.filter(f => found.get(f).id != "" and not(found.get(f).isRefused))
    match server {
      | Off => true
      | Serving(_) => readFrom != NoFolder and (projects == Set() or readable != Set())
      | Ended(why) => why == (if (readFrom == NoFolder) NoProjects else NoneReadable) and
          (readFrom != NoFolder implies projects != Set() and readable == Set())
    }
  }

  // Every property, for a sequence to check at once.
  val everyRuleHolds = and {
    everyProjectIsListedOnce, everyThreadIsListedOnce, errorsStandWhereTheyBelong,
    nothingIsAnsweredWithoutTheSecret, theSecretComesBeforeTheIndex, noOtherPageIsAnswered,
    theAddressLetsTheUserIn, theOwnPageIsAnswered, everyAnswerIsOfTheStart,
    itEndsWhenNothingCanBeRead,
  }

  // ===== What is assumed or abstracted =====
  // The secret and the cookie of a start are new, and nobody guesses them: `ask` lets a request bring
  //   a cookie only once the server gave it.
  // The store is read at one moment. The code reads thread after thread and takes no lock, so what
  //   is written meanwhile can be in one row and not in another.
  // The rows stand by name here, so that there is one index to compare with. The server promises no
  //   order.
  // A time is a number from 1. An error is only there or not: its words are the code's.
  // A stream goes on for as long as its page is open. Its reply here is what it says first, and what an
  //   event does to it is in `app_tab.qnt`. So what a page sends here is for a tab that is not held.
  // A thread is read when it is opened, and its text comes later on the stream. It is not in the model.
  // The headers of an answer and the port are left out, and so are methods: `Send` is a POST, and the
  //   rest are GET. What is refused is to be refused for every method, and the test asks with each. The
  //   exchange answers GET alone, and may tell another method so (405).

  // ===== The store and the index =====

  type Number = None | Some(int)

  // What `ai` finds of a thread: all of it, all but its record of its sessions' files, or nothing.
  type Stored =
    | Whole({ turns: int, newest: Number })
    | NoSources({ turns: int, newest: Number })
    | Damaged

  // A folder of `~/ai/projects`. `id` is "" if it has none; `isRefused` if this `ai` cannot read its
  // threads, as when a later one wrote them.
  type Folder = { id: str, isRefused: bool, threads: str -> Stored }
  type Store = NoFolder | Folders(str -> Folder)

  type ThreadRow = { name: str, turns: Number, lastActive: Number, hasError: bool }
  // `id` is "" when it cannot be read, or is not there.
  type Project = { folder: str, id: str, hasError: bool, threads: List[ThreadRow] }

  // Every name of a folder or a thread, in the order of their bytes.
  pure val ALPHABET = ["anvil", "aside", "bench", "glaze", "kiln", "main", "main.pair", "oven", "wheel"]
  pure def inAlphabet(ns: Set[str]): List[str] = ALPHABET.select(n => ns.contains(n))

  // A folder with neither an id nor threads is no project's.
  pure def isProject(f: Folder): bool = f.id != "" or f.threads.keys() != Set()
  pure def isReadable(f: Folder): bool = f.id != "" and not(f.isRefused)
  pure def sharesItsId(fs: str -> Folder, name: str): bool = fs.get(name).id != "" and
    fs.keys().exists(other => other != name and fs.get(other).id == fs.get(name).id)
  pure def projectsOf(fs: str -> Folder): Set[str] = fs.keys().filter(f => isProject(fs.get(f)))
  pure def foldersOf(s: Store): str -> Folder = match s {
    | NoFolder => Map()
    | Folders(fs) => fs
  }

  pure def rowOf(name: str, kept: Stored): ThreadRow = match kept {
    | Whole(k) => { name: name, turns: Some(k.turns), lastActive: k.newest, hasError: false }
    | NoSources(k) => { name: name, turns: Some(k.turns), lastActive: k.newest, hasError: true }
    | Damaged => { name: name, turns: None, lastActive: None, hasError: true }
  }

  pure def threadsOf(f: Folder): List[ThreadRow] = if (not(isReadable(f))) [] else
    inAlphabet(f.threads.keys()).foldl([], (l, n) => l.append(rowOf(n, f.threads.get(n))))

  // A project whose id another folder holds too keeps its threads, beside the error.
  pure def indexOf(fs: str -> Folder): List[Project] =
    inAlphabet(projectsOf(fs)).foldl([], (l, name) => l.append({
      folder: name, id: fs.get(name).id,
      hasError: not(isReadable(fs.get(name))) or sharesItsId(fs, name),
      threads: threadsOf(fs.get(name)),
    }))

  // ===== The gate =====

  // What a request can bring as a secret or a cookie: those of the start with a number, or neither.
  type Value = SecretOf(int) | CookieOf(int) | Guess

  // `Enter` is the address that is printed: it exchanges the secret for the cookie.
  // `Page` is the page, at any thread's address too, and `Stream` what it shows. `Send` is an event of
  // the page, or its goodbye. `Asset` is a style sheet or a script.
  type Route = Page | Stream | Send | Asset | NoSuchPath | Enter(Value)

  // What the headers say. `OtherHost` is also `localhost`, no `Host`, and two of them. `OtherOrigin`
  // is also another port of this machine. `madeBy` is `Sec-Fetch-Site`: `TheUser` opened the address
  // himself (`none`), `OtherPage` is a page of this site too if it has another origin.
  type Host = ThisHost | OtherHost
  type Origin = NoOrigin | ThisOrigin | OtherOrigin
  type MadeBy = NotSaid | TheUser | OwnPage | OtherPage

  // `cookies` are those with this server's name: another server of this machine can set one too.
  type HttpRequest = { route: Route, cookies: Set[Value], host: Host, origin: Origin, madeBy: MadeBy }

  type Reply =
    | NotAsked
    | Refused
    | Cookie(int)              // and the browser is sent on to the page
    | Blank                    // the page before its stream said anything: nothing of the store
    | Index(List[Project])     // on the page's stream
    | File
    | NothingThere

  // Whether the request is made to this server, and by no other page. What a header does not say is
  // no reason to refuse: a program that is no browser sends none, and needs the cookie all the same.
  pure def isOwn(r: HttpRequest): bool = and {
    r.host == ThisHost,
    r.origin == NoOrigin or r.origin == ThisOrigin,
    r.madeBy != OtherPage,
  }

  pure def replyTo(start: int, index: List[Project], r: HttpRequest): Reply =
    if (not(isOwn(r))) Refused
    else match r.route {
      | Enter(v) => if (v == SecretOf(start)) Cookie(start) else Refused
      | Page => ifLetIn(start, r, Blank)
      | Stream => ifLetIn(start, r, Index(index))
      | Send => ifLetIn(start, r, NothingThere)
      | Asset => ifLetIn(start, r, File)
      | NoSuchPath => ifLetIn(start, r, NothingThere)
    }
  pure def ifLetIn(start: int, r: HttpRequest, reply: Reply): Reply =
    if (r.cookies.contains(CookieOf(start))) reply else Refused

  // Every request that differs in something that matters, for the server's start `n`.
  pure def requestsAt(n: int): Set[HttpRequest] = tuples(
      Set(Page, Stream, Send, Asset, NoSuchPath, Enter(SecretOf(n)), Enter(SecretOf(n - 1)),
        Enter(CookieOf(n)), Enter(Guess)),
      Set(Set(), Set(CookieOf(n)), Set(CookieOf(n - 1)), Set(SecretOf(n)), Set(Guess, CookieOf(n))),
      Set(ThisHost, OtherHost), Set(NoOrigin, ThisOrigin, OtherOrigin),
      Set(NotSaid, TheUser, OwnPage, OtherPage))
    .map(((r, c, h, o, m)) => { route: r, cookies: c, host: h, origin: o, madeBy: m })

  // ===== The server's life =====

  type Why = NoProjects | NoneReadable
  type Server =
    | Off
    | Ended(Why)               // with an error, and no address
    | Serving({ start: int, index: List[Project] })   // it has read the store and told its address

  var store: Store             // as it is now
  var readFrom: Store          // as it was when the server read it
  var server: Server
  var starts: int              // how often it was started
  var letIn: Set[int]          // the starts whose cookie was given, for their secret
  var reply: Reply             // to the last request

  action init = {
    nondet s = STORES.oneOf()
    initWith(s)
  }
  action step = any {
    start,
    stop,
    { nondet s = STORES.oneOf() change(s) },
    { nondet r = requestsAt(starts).oneOf() ask(r) },
  }

  // No folder of projects, or two folders, each with one of the things that a folder can be.
  pure val STORES: Set[Store] = Set("kiln", "oven").setOfMaps(Set(
    { id: "", isRefused: false, threads: Map() },
    { id: "", isRefused: false, threads: Map("main" -> Damaged) },
    { id: "a", isRefused: false, threads: Map() },
    { id: "a", isRefused: true, threads: Map("main" -> Damaged) },
    { id: "b", isRefused: false, threads: Map(
      "main" -> Whole({ turns: 1, newest: Some(2) }), "aside" -> NoSources({ turns: 3, newest: Some(1) }),
      "bench" -> Damaged) },
  )).map(fs => Folders(fs)).union(Set(NoFolder, Folders(Map())))

  action initWith(s) = all {
    store' = s, readFrom' = s, server' = Off, starts' = 0, letIn' = Set(), reply' = NotAsked,
  }

  // Whether there are projects, and none can be read.
  pure def nothingReadable(fs: str -> Folder): bool =
    projectsOf(fs) != Set() and projectsOf(fs).forall(f => not(isReadable(fs.get(f))))
  pure def started(n: int, s: Store): Server =
    if (s == NoFolder) Ended(NoProjects)
    else if (nothingReadable(foldersOf(s))) Ended(NoneReadable)
    else Serving({ start: n, index: indexOf(foldersOf(s)) })

  // It reads the store and then tells its address, or ends. Nobody can ask it between the two.
  action start = all {
    not(isServing(server)),
    starts' = starts + 1, server' = started(starts + 1, store), readFrom' = store,
    store' = store, letIn' = letIn, reply' = NotAsked,
  }

  // A request. The exchange changes nothing in the server: the secret opens it again, for another
  // browser, until the server ends. What is new is that a browser now has the cookie.
  action ask(r) = all {
    isServing(server),
    r.cookies.union(match r.route { | Enter(v) => Set(v) | _ => Set() })
      .forall(v => match v { | CookieOf(n) => letIn.contains(n) | _ => true }),
    reply' = replyNow(server, r),
    letIn' = match replyNow(server, r) { | Cookie(n) => letIn.union(Set(n)) | _ => letIn },
    store' = store, readFrom' = readFrom, server' = server, starts' = starts,
  }

  // Something is written to the store, by other commands: the server writes nothing.
  action change(s) = all {
    store' = s,
    readFrom' = readFrom, server' = server, starts' = starts, letIn' = letIn, reply' = reply,
  }

  action stop = all {
    isServing(server), server' = Off, reply' = NotAsked,
    store' = store, readFrom' = readFrom, starts' = starts, letIn' = letIn,
  }

  // ----- What the properties are said with. Only they and the actions read the state, and give it to
  // these: Veil, with which this is checked, needs it so -----

  pure def isServing(s: Server): bool = match s {
    | Serving(_) => true
    | _ => false
  }
  pure def isIndex(r: Reply): bool = match r {
    | Index(_) => true
    | _ => false
  }
  pure def replyNow(v: Server, r: HttpRequest): Reply = match v {
    | Serving(s) => replyTo(s.start, s.index, r)
    | _ => NotAsked
  }
  pure def serving(v: Server, read: Store, p: (int, List[Project], str -> Folder) => bool): bool = match v {
    | Serving(s) => p(s.start, s.index, foldersOf(read))
    | _ => true
  }
  pure def everyRequest(v: Server, p: (int, HttpRequest, Reply) => bool): bool = match v {
    | Serving(s) => requestsAt(s.start).forall(r => p(s.start, r, replyNow(v, r)))
    | _ => true
  }

  pure def items(l: List[a]): Set[a] = l.indices().map(i => l[i])
  pure def names(l: List[a], name: (a) => str): Set[str] = items(l).map(x => name(x))
}
