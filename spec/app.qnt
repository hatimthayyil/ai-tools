// The specification of `ai app` as far as its first piece goes: which projects and threads the server
// lists, in what order, and which requests it answers.
//
//   ai app      reads every project and thread once, prints an address with a secret, and answers
//
// `app_replay.qnt` has fixed sequences of its steps, which are to be repeated on the code.
module app {

  // ===== Properties =====

  // ----- What the index holds. `found` is the folders of the store as it was at the start -----

  // Every folder that is a project's is listed once, and no other is.
  invariant everyProjectIsListedOnce = serving((_, index, found) => and {
    names(index, p => p.folder) == found.keys().filter(f => isProject(found.get(f))),
    index.length() == names(index, p => p.folder).size(),
  })

  // Every thread of a project that can be read is listed once, also one that cannot be read itself.
  invariant everyThreadIsListedOnce = serving((_, index, found) => items(index).forall(p => and {
    names(p.threads, t => t.name) ==
      if (isReadable(found.get(p.folder))) found.get(p.folder).threads.keys() else Set(),
    p.threads.length() == names(p.threads, t => t.name).size(),
  }))

  // An error stands exactly where something is wrong, and changes nothing beside it: a thread that is
  // whole shows its turns and its time, whatever is wrong elsewhere.
  invariant errorsStandWhereTheyBelong = serving((_, index, found) => items(index).forall(p => and {
    p.id == found.get(p.folder).id,
    p.hasError iff not(isReadable(found.get(p.folder))) or sharesItsId(found, p.folder),
    items(p.threads).forall(t => match found.get(p.folder).threads.get(t.name) {
      | Whole(k) => t == { name: t.name, turns: Some(k.turns), lastActive: k.newest, hasError: false }
      | NoSources(k) => t == { name: t.name, turns: Some(k.turns), lastActive: k.newest, hasError: true }
      | Damaged => t == { name: t.name, turns: None, lastActive: None, hasError: true }
    }),
  }))

  // The thread active last comes first, those without a time come last, and the name decides between
  // equals. So does the project whose newest thread is the newest, and then its folder. Only one
  // order is possible.
  invariant theLastActiveComesFirst = serving((_, index, _) => and {
    inOrder(index.foldl([], (l, p) => l.append(
      { name: p.folder, time: max(items(p.threads).map(t => timeOf(t.lastActive))) }))),
    items(index).forall(p => inOrder(p.threads.foldl([], (l, t) => l.append(
      { name: t.name, time: timeOf(t.lastActive) })))),
  })

  // ----- Whom the server answers. Each holds of every request that could be made now -----

  // No request without the secret is answered. The exchange needs the secret of this start, and gives
  // the cookie of this start. Every other answer needs that cookie.
  invariant nothingIsAnsweredWithoutTheSecret = everyRequest((start, r, reply) => match reply {
    | Cookie(n) => n == start and r.route == Enter(SecretOf(start))
    | Refused => true
    | Index(_) => r.cookies.contains(CookieOf(start))
    | Style => r.cookies.contains(CookieOf(start))
    | NothingThere => r.cookies.contains(CookieOf(start))
    | NotAsked => false
  })

  // The same over time: whoever sees the index brought the secret of this start before.
  invariant theSecretComesBeforeTheIndex = isIndex(reply) implies letIn.contains(starts)

  // A request that another page made, or that names another host, is refused whatever it brings.
  invariant noOtherPageIsAnswered = everyRequest((_, r, reply) =>
    (r.host != ThisHost or r.origin == OtherOrigin or r.madeBy == OtherPage) implies reply == Refused)

  // The gate opens: whoever opens the address gets the cookie, and with it the index.
  invariant theAddressLetsTheUserIn = everyRequest((start, r, reply) =>
    (r.host == ThisHost and r.origin == NoOrigin and r.madeBy == TheUser) implies and {
      r.route == Enter(SecretOf(start)) implies reply == Cookie(start),
      (r.route == Page and r.cookies.contains(CookieOf(start))) implies isIndex(reply),
    })

  // ----- The server's life -----

  // The server answers from one reading, made before it told its address. What changes in the store
  // after that is not in any answer.
  invariant everyAnswerIsOfTheStart = everyRequest((_, _, reply) => match reply {
    | Index(i) => i == indexOf(foldersOf(readFrom))
    | _ => true
  })

  // It ends without an address exactly when nothing can be read: there is no folder of projects, or
  // there are projects and none is readable. No project at all is an index too, with no rows.
  invariant itEndsWhenNothingCanBeRead = match server {
    | Off => true
    | Serving(_) => match readFrom {
        | NoFolder => false
        | Folders(fs) => projectsOf(fs) == Set() or projectsOf(fs).exists(f => isReadable(fs.get(f)))
      }
    | Ended(why) => match readFrom {
        | NoFolder => why == NoProjects
        | Folders(fs) => why == NoneReadable and projectsOf(fs) != Set() and
            projectsOf(fs).forall(f => not(isReadable(fs.get(f))))
      }
  }

  // Every property, for a sequence to check at once.
  val everyRuleHolds = and {
    everyProjectIsListedOnce, everyThreadIsListedOnce, errorsStandWhereTheyBelong,
    theLastActiveComesFirst, nothingIsAnsweredWithoutTheSecret, theSecretComesBeforeTheIndex,
    noOtherPageIsAnswered, theAddressLetsTheUserIn, everyAnswerIsOfTheStart,
    itEndsWhenNothingCanBeRead,
  }

  // ===== What is assumed or abstracted =====
  // The secret and the cookie of a start are new, and nobody guesses them: `ask` lets a request bring
  //   a cookie only once the server gave it.
  // The store is read at one moment. The code reads thread after thread and takes no lock, so what
  //   is written meanwhile can be in one row and not in another.
  // A time is a number from 1. An error is only there or not: its words are the code's.
  // Methods other than GET, the headers of an answer, and the port are left out. The test asks with
  //   POST too for what is refused, but not for the exchange, which answers GET alone and tells
  //   another method so (405).

  // ===== The store and the index =====

  type Number = None | Some(int)

  // What `ai` finds of a thread: all of it, all but its record of its sessions' files, or nothing.
  type Kept =
    | Whole({ turns: int, newest: Number })
    | NoSources({ turns: int, newest: Number })
    | Damaged

  // A folder of `~/ai/projects`. `id` is "" if it has none; `isRefused` if this `ai` cannot read its
  // threads, as when a later one wrote them.
  type Folder = { id: str, isRefused: bool, threads: str -> Kept }
  type Store = NoFolder | Folders(str -> Folder)

  type Thread = { name: str, turns: Number, lastActive: Number, hasError: bool }
  // `id` is "" when it cannot be read, or is not there.
  type Project = { folder: str, id: str, hasError: bool, threads: List[Thread] }

  // Every name of a folder or a thread, in the order of their bytes.
  pure val ALPHABET = ["anvil", "aside", "bench", "glaze", "kiln", "main", "main.pair", "oven", "wheel"]
  pure def placeOf(n: str): int =
    ALPHABET.indices().fold(0, (acc, i) => if (ALPHABET[i] == n) acc + i else acc)
  pure def inAlphabet(ns: Set[str]): List[str] = ALPHABET.select(n => ns.contains(n))

  pure def timeOf(n: Number): int = match n {
    | None => 0
    | Some(t) => t
  }
  pure def max(ts: Set[int]): int = ts.fold(0, (a, b) => if (a > b) a else b)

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

  pure def rowOf(name: str, kept: Kept): Thread = match kept {
    | Whole(k) => { name: name, turns: Some(k.turns), lastActive: k.newest, hasError: false }
    | NoSources(k) => { name: name, turns: Some(k.turns), lastActive: k.newest, hasError: true }
    | Damaged => { name: name, turns: None, lastActive: None, hasError: true }
  }

  // The rows by their times, the latest first. Equals stay in the order they come in.
  pure def byTime(l: List[{ time: int, row: a }]): List[a] = l.foldl([], (sorted, e) => {
      val before = sorted.select(x => x.time >= e.time)
      before.append(e).concat(sorted.slice(before.length(), sorted.length()))
    }).foldl([], (rows, e) => rows.append(e.row))

  pure def threadsOf(f: Folder): List[Thread] = if (not(isReadable(f))) [] else
    byTime(inAlphabet(f.threads.keys()).foldl([], (l, n) => {
      val row = rowOf(n, f.threads.get(n))
      l.append({ time: timeOf(row.lastActive), row: row })
    }))

  // A project whose id another folder holds too keeps its threads, beside the error.
  pure def indexOf(fs: str -> Folder): List[Project] =
    byTime(inAlphabet(projectsOf(fs)).foldl([], (l, name) => {
      val threads = threadsOf(fs.get(name))
      val hasError = not(isReadable(fs.get(name))) or sharesItsId(fs, name)
      l.append({
        time: if (threads.length() == 0) 0 else timeOf(threads[0].lastActive),
        row: { folder: name, id: fs.get(name).id, hasError: hasError, threads: threads },
      })
    }))

  // ===== The gate =====

  // What a request can bring as a secret or a cookie: those of the start with a number, or neither.
  type Value = SecretOf(int) | CookieOf(int) | Guess

  // `Enter` is the address that is printed: it exchanges the secret for the cookie.
  type Route = Page | Json | Sheet | NoSuchPath | Enter(Value)

  // What the headers say. `OtherHost` is also `localhost`, no `Host`, and two of them. `OtherOrigin`
  // is also another port of this machine. `madeBy` is `Sec-Fetch-Site`: `TheUser` opened the address
  // himself (`none`), `OtherPage` is a page of this site too if it has another origin.
  type Host = ThisHost | OtherHost
  type Origin = NoOrigin | ThisOrigin | OtherOrigin
  type MadeBy = NotSaid | TheUser | OwnPage | OtherPage

  // `cookies` are those with this server's name: another server of this machine can set one too.
  type Request = { route: Route, cookies: Set[Value], host: Host, origin: Origin, madeBy: MadeBy }

  type Reply =
    | NotAsked
    | Refused
    | Cookie(int)              // and the browser is sent on to the page
    | Index(List[Project])     // as the page, or as JSON
    | Style
    | NothingThere

  // Whether the request is made to this server, and by no other page. What a header does not say is
  // no reason to refuse: a program that is no browser sends none, and needs the cookie all the same.
  pure def isOwn(r: Request): bool = and {
    r.host == ThisHost,
    r.origin == NoOrigin or r.origin == ThisOrigin,
    r.madeBy != OtherPage,
  }

  pure def replyTo(start: int, index: List[Project], r: Request): Reply =
    if (not(isOwn(r))) Refused
    else match r.route {
      | Enter(v) => if (v == SecretOf(start)) Cookie(start) else Refused
      | Page => ifLetIn(start, r, Index(index))
      | Json => ifLetIn(start, r, Index(index))
      | Sheet => ifLetIn(start, r, Style)
      | NoSuchPath => ifLetIn(start, r, NothingThere)
    }
  pure def ifLetIn(start: int, r: Request, reply: Reply): Reply =
    if (r.cookies.contains(CookieOf(start))) reply else Refused

  // Every request that differs in something that matters, for the server's start `n`.
  pure def requestsAt(n: int): Set[Request] = tuples(
      Set(Page, Json, Sheet, NoSuchPath, Enter(SecretOf(n)), Enter(SecretOf(n - 1)),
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
    reply' = replyNow(r),
    letIn' = match replyNow(r) { | Cookie(n) => letIn.union(Set(n)) | _ => letIn },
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

  // ----- What the properties are said with -----

  pure def isServing(s: Server): bool = match s {
    | Serving(_) => true
    | _ => false
  }
  pure def isIndex(r: Reply): bool = match r {
    | Index(_) => true
    | _ => false
  }
  def replyNow(r: Request): Reply = match server {
    | Serving(s) => replyTo(s.start, s.index, r)
    | _ => NotAsked
  }
  def serving(p: (int, List[Project], str -> Folder) => bool): bool = match server {
    | Serving(s) => p(s.start, s.index, foldersOf(readFrom))
    | _ => true
  }
  def everyRequest(p: (int, Request, Reply) => bool): bool = serving((start, _, _) =>
    requestsAt(start).forall(r => p(start, r, replyNow(r))))

  pure def items(l: List[a]): Set[a] = l.indices().map(i => l[i])
  pure def names(l: List[a], name: (a) => str): Set[str] = items(l).map(x => name(x))
  pure def inOrder(l: List[{ name: str, time: int }]): bool =
    l.indices().forall(i => l.indices().forall(j => i < j implies or {
      l[i].time > l[j].time,
      l[i].time == l[j].time and placeOf(l[i].name) < placeOf(l[j].name),
    }))
}
