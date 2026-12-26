// The specification of the core of `ai app`: what a page shows, and what the core asks for, as the
// user opens threads. Each page has a core of its own. It has no file, network or clock: events go
// in, and a view and requests come out.
//
//   the index comes             the sidebar has its projects and threads
//   the address names a thread  the core asks the server for its list of blocks
//   the list comes              the page has the last blocks of it, the newest selected and in sight
//
// The address is the page's. The user changes it, by a click or by going back, and what the page shows
// follows it.
//
// It has no keys, clicks or scrolling yet, so a page shows a list's end and nothing before it.
// `app.qnt` says how the server makes the index. `app_core_replay.qnt` has fixed sequences of the
// steps here, which are to be repeated on the code. `init` and `step` take any steps in any order.
// `app_core_check.qnt` has examples for checking it.
module app_core {
  // A project and a thread of the index, as the server reads them.
  import app as shelf from "./app"

  // ===== Properties =====

  // ----- What a page shows of a list. Each holds of every list that came, also of one that is not
  // open: `shown` is what the page has if the user opens it -----

  // The page has one unbroken run of the list, each block as the server gave it.
  invariant theWindowIsOneRun = everyList(core, made, came, (blocks, shown) =>
    0.to(blocks.length()).exists(i => i + shown.window.length() <= blocks.length() and
      mapped(shown.window, b => (b.id, b.revision, b.kind)) ==
        mapped(blocks.slice(i, i + shown.window.length()), b => (b.id, b.revision, b.kind))))

  // It has as many blocks as the bound allows, or the whole list if that is shorter.
  invariant theWindowIsFull = everyList(core, made, came, (blocks, shown) =>
    shown.window.length() == min(core.bound, blocks.length()))

  // One block is selected, and the page has it. In an empty list none is.
  invariant oneBlockIsSelected = everyList(core, made, came, (blocks, shown) =>
    shown.window.select(b => b.isSelected).length() == min(1, blocks.length()))

  // The page is told how many blocks stand above the window and how many below, and with those in it
  // they are the list.
  invariant theCountsAreRight = everyList(core, made, came, (blocks, shown) => and {
    shown.above + shown.window.length() + shown.below == blocks.length(),
    shown.window.length() > 0 implies shown.window[0].id == blocks[shown.above].id,
  })

  // A block says that a turn starts, and which, exactly where one does. The page is told the turn of
  // the window's first block too, which may have started above.
  invariant everyTurnIsToldWhereItStarts = everyList(core, made, came, (blocks, shown) => and {
    items(shown.window).forall(b => items(blocks).exists(x => x.id == b.id and
      b.starts == if (blocks.select(y => y.turn == x.turn)[0] == x) TurnOf(x.turn) else NoTurn)),
    shown.turn == if (shown.window.length() == 0) NoTurn
      else TurnOf(blocks.select(x => x.id == shown.window[0].id)[0].turn),
  })

  // ----- What comes back from the server -----

  // A list is waiting exactly while the latest request for it is unanswered. After that it has
  // what came back first for that request: the blocks, of which the properties above speak, or the
  // error.
  invariant aListIsWhatCameBack = asked(made).forall(t => match back(came, latest(made, t)) {
    | Nothing => shownIn(core, t) == Waiting
    | Came(said) => match said {
        | Failure(e) => shownIn(core, t) == Failed(e)
        | _ => isLoaded(shownIn(core, t))
      }
  })

  // The index too is waiting, failed or there. When it is there, the sidebar has every project and
  // every thread that came, each as it came, and no other.
  invariant theSidebarIsWhatCameBack = match back(came, 1) {
    | Nothing => viewOf(core).index == Waiting
    | Came(said) => match said {
        | Failure(e) => viewOf(core).index == Failed(e)
        | Blocks(_) => false
        | Projects(ps) => match viewOf(core).index {
            | Loaded(rows) => and {
                isSame(mapped(rows, p => { ...p, threads: [] }),
                  mapped(ps, p => { ...p, threads: [] })),
                items(rows).forall(row => items(ps).exists(p =>
                  row.folder == p.folder and isSame(row.threads, p.threads))),
              }
            | _ => false
          }
      }
  }

  // The thread active last comes first, those without a time come last, and the name decides between
  // equals. So does the project whose newest thread is the newest, and then its folder.
  invariant theLastActiveComesFirst = match viewOf(core).index {
    | Loaded(rows) => and {
        inOrder(mapped(rows, p => { name: p.folder, time: newestOf(p) })),
        items(rows).forall(p => inOrder(
          mapped(p.threads, t => { name: t.name, time: timeOf(t.lastActive) }))),
      }
    | _ => true
  }

  // The requests to the server are numbered 1, 2, 3 as they are made, and so, apart from them, are
  // those to the page.
  invariant theRequestsAreCounted = and {
    isCounted(made.select(r => isToServer(r))), isCounted(made.select(r => not(isToServer(r)))),
  }

  // ----- What an event does. Each holds of every event that could come now -----

  // The page shows what its address names: a thread that the index holds is open, of another the page
  // says that it was not found, and no thread is no thread. Nothing else changes which it is.
  invariant theScreenFollowsTheAddress = everyEvent(core, made, (e, later, _) =>
    placeIn(viewOf(later)) == match e {
      | Open(a) => if (isIndexThere(came)) placeOf(came, a) else placeIn(viewOf(core))
      | _ => placeIn(viewOf(core))
    })

  // The server is asked for the index once, at the start. It is asked for a list exactly when the
  // address names a thread of the index whose list is not there and not on its way: it was never asked
  // for, or it failed.
  invariant theServerIsAskedForWhatIsMissing = everyEvent(core, made, (e, _, asks) => {
    val number = made.select(r => isToServer(r)).length() + 1
    asks.select(r => isToServer(r)) == match e {
      | Start(_) => if (made == []) [ForIndex({ number: number })] else []
      | Open(a) => match a {
          | At(t) => if (indexed(came).contains(t) and isMissing(made, came, t))
                [ForList({ number: number, thread: t })]
              else []
          | Nowhere => []
        }
      | Answer(_) => []
    }
  })

  // The page is asked to bring the selected block into sight exactly when a list comes on screen: it
  // came for the open thread, or a thread was opened whose list was there.
  invariant aListComesOnScreenWithItsSelectionInSight = everyEvent(core, made, (_, later, asks) =>
    mapped(asks.select(r => not(isToServer(r))), r => blockOf(r)) ==
      if (onScreen(viewOf(later)) == onScreen(viewOf(core))) []
      else selectedIn(viewOf(later)))

  // A list comes with its newest block selected, and with that block last in the window and nothing
  // below.
  invariant aListComesAtItsEnd = everyEvent(core, made, (e, later, _) => match e {
    | Answer(a) => match a.said {
        | Blocks(blocks) => (back(came, numberOf(a.to)) == Nothing) implies
            match shownIn(later, threadOf(a.to)) {
              | Loaded(l) => l.below == 0 and (blocks.length() > 0 implies
                  l.window[l.window.length() - 1].isSelected)
              | _ => false
            }
        | _ => true
      }
    | _ => true
  })

  // Opening a thread moves nothing in any list that is there: not the window, not the selection.
  invariant openingMovesNothing = everyEvent(core, made, (e, later, _) => match e {
    | Open(_) => asked(made).forall(t =>
        isLoaded(shownIn(core, t)) implies shownIn(later, t) == shownIn(core, t))
    | _ => true
  })

  // What comes for a thread that is not open changes nothing on screen.
  invariant onlyTheOpenThreadChangesTheScreen = everyEvent(core, made, (e, later, asks) => match e {
    | Answer(a) => match a.to {
        | ForList(r) => placeIn(viewOf(core)) != InThread(r.thread) implies
            viewOf(later) == viewOf(core) and asks == []
        | _ => true
      }
    | _ => true
  })

  // These change nothing at all: a second answer to a request, an address before the index is there, the
  // same address again unless its thread's list failed, and a second start.
  invariant whatDoesNotCountChangesNothing = everyEvent(core, made, (e, later, asks) => match e {
      | Open(a) => not(isIndexThere(came)) or (placeOf(came, a) == placeIn(viewOf(core)) and match a {
          | At(t) => not(indexed(came).contains(t) and isMissing(made, came, t))
          | Nowhere => true
        })
      | Answer(a) => back(came, numberOf(a.to)) != Nothing
      | Start(_) => made != []
    } implies later == core and asks == [])

  // Every property, for a sequence to check at once.
  val everyRuleHolds = and {
    theWindowIsOneRun, theWindowIsFull, oneBlockIsSelected, theCountsAreRight,
    everyTurnIsToldWhereItStarts, aListIsWhatCameBack, theSidebarIsWhatCameBack,
    theLastActiveComesFirst, theRequestsAreCounted, theScreenFollowsTheAddress,
    theServerIsAskedForWhatIsMissing, aListComesOnScreenWithItsSelectionInSight, aListComesAtItsEnd,
    openingMovesNothing, onlyTheOpenThreadChangesTheScreen, whatDoesNotCountChangesNothing,
  }

  // ===== What is assumed or abstracted =====
  // An answer comes with the request it is for, and is what the server can say to it (`isAnswerTo`). The
  //   server may never answer, may answer in any order, and may answer twice.
  // When the view changes, the core says so before anything it asks for in the same step. That is not
  //   in the requests here: the test compares it with the views.
  // The core is given its margin too, at the start. Nothing here uses it: a window at the list's end
  //   has it, as the bound is at least twice the margin and one more.
  // A block has no text here, and none in the core: the page has it from the server.

  // ===== The view =====

  // What the core has asked the server for: not back yet, failed with the error's words, or there.
  type Loading[a] = Waiting | Failed(str) | Loaded(a)

  // A thread's name is its own only within its project, and a project is its folder.
  type Thread = { project: str, name: str }

  // Whose words it is; or a run of tool calls; or what happened to the thread, as a compaction.
  type Kind = User | Agent | Assistant | Tools | Marker
  type Turn = { number: int, time: int }
  type Block = { id: int, revision: int, kind: Kind, turn: Turn }

  type SomeTurn = NoTurn | TurnOf(Turn)
  type Shown = { id: int, revision: int, kind: Kind, isSelected: bool, starts: SomeTurn }
  type Feed = { above: int, window: List[Shown], below: int, turn: SomeTurn }

  // `NotFound` is a thread that the address names and the index does not hold.
  type Screen = NoThread | NotFound(Thread) | Showing({ thread: Thread, list: Loading[Feed] })
  type View = { index: Loading[List[shelf::Project]], screen: Screen }

  // ===== The core =====

  // The window is the blocks from position `from` up to `to`, which is not in it.
  type Selection = NoBlock | Selected(int)
  type Kept = { blocks: List[Block], from: int, to: int, selection: Selection }

  // What the address of a page names.
  type Address = Nowhere | At(Thread)
  type Core = {
    bound: int,                              // the most blocks a window has; 0 before the start
    index: Loading[List[shelf::Project]],
    lists: Thread -> { number: int, list: Loading[Kept] },   // those asked for, by which request
    address: Address,                        // the last one, since the index was there
    toServer: int, toPage: int,              // how many requests it has made
  }

  // The first two are to the server, the third is to the page.
  type Request =
    | ForIndex({ number: int })
    | ForList({ number: int, thread: Thread })
    | IntoSight({ number: int, block: int })             // of the list on screen
  type Said = Projects(List[shelf::Project]) | Blocks(List[Block]) | Failure(str)

  type Event =
    | Start(int)                             // with the bound
    | Open(Address)                          // what the page's address names
    | Answer({ to: Request, said: Said })

  // What an event leads to.
  type Outcome = { core: Core, asks: List[Request] }

  pure val NEW: Core =
    { bound: 0, index: Waiting, lists: Map(), address: Nowhere, toServer: 0, toPage: 0 }

  // Before the start the index is not there and nothing was asked for, so no event does anything.
  pure def after(c: Core, e: Event): Outcome = match e {
    | Start(bound) => if (c.bound > 0) { core: c, asks: [] }
        else { core: { ...c, bound: bound, toServer: 1 }, asks: [ForIndex({ number: 1 })] }
    | Open(a) => opened(c, a)
    | Answer(a) => match a.to {
        | ForIndex(_) => { core: withIndex(c, a.said), asks: [] }
        | ForList(r) => withList(c, r.number, r.thread, a.said)
        | IntoSight(_) => { core: c, asks: [] }
      }
  }

  pure def opened(c: Core, a: Address): Outcome = {
    val there = { ...c, address: a }
    if (not(isLoaded(c.index))) { core: c, asks: [] }
    else match a {
      | Nowhere => { core: there, asks: [] }
      | At(t) =>
          if (not(holds(c, t))) { core: there, asks: [] }
          else if (isToAsk(c, t)) {
            val n = c.toServer + 1
            {
              core: { ...there, lists: c.lists.put(t, { number: n, list: Waiting }), toServer: n },
              asks: [ForList({ number: n, thread: t })],
            }
          }
          else if (c.address == a) { core: c, asks: [] }
          else onScreenNow(there, t)
    }
  }

  // An answer counts if its request is the latest for its list and is not answered yet.
  pure def withList(c: Core, n: int, t: Thread, said: Said): Outcome =
    if (c.lists.get(t) != { number: n, list: Waiting }) { core: c, asks: [] }
    else {
      val list = match said {
        | Blocks(blocks) => Loaded(atItsEnd(c.bound, blocks))
        | Failure(e) => Failed(e)
        | Projects(_) => Waiting
      }
      val later = { ...c, lists: c.lists.put(t, { number: n, list: list }) }
      if (c.address == At(t)) onScreenNow(later, t) else { core: later, asks: [] }
    }

  pure def withIndex(c: Core, said: Said): Core = if (c.index != Waiting) c else match said {
    | Projects(ps) => { ...c, index: Loaded(inRows(ps)) }
    | Failure(e) => { ...c, index: Failed(e) }
    | Blocks(_) => c
  }

  // The list of `t` came on screen: its selection is to be in sight.
  pure def onScreenNow(c: Core, t: Thread): Outcome = match c.lists.get(t).list {
    | Loaded(k) => match k.selection {
        | Selected(b) => {
            core: { ...c, toPage: c.toPage + 1 },
            asks: [IntoSight({ number: c.toPage + 1, block: b })],
          }
        | NoBlock => { core: c, asks: [] }
      }
    | _ => { core: c, asks: [] }
  }

  pure def atItsEnd(bound: int, blocks: List[Block]): Kept = {
    blocks: blocks,
    from: blocks.length() - min(bound, blocks.length()),
    to: blocks.length(),
    selection: if (blocks.length() == 0) NoBlock else Selected(blocks[blocks.length() - 1].id),
  }

  // Whether the index holds `t`.
  pure def holds(c: Core, t: Thread): bool = match c.index {
    | Loaded(ps) => threadsOf(ps).contains(t)
    | _ => false
  }
  // Whether opening `t` asks for its list.
  pure def isToAsk(c: Core, t: Thread): bool = not(c.lists.keys().contains(t)) or
    match c.lists.get(t).list { | Failed(_) => true | _ => false }

  // The index may come in any order.
  pure def inRows(ps: List[shelf::Project]): List[shelf::Project] =
    byTime(byName(ps, p => p.folder).foldl([], (l, p) => l.append({
      time: newestOf(p),
      row: { ...p, threads: byTime(mapped(byName(p.threads, t => t.name),
        t => { time: timeOf(t.lastActive), row: t })) },
    })))
  // The rows by their times, the latest first. Equals stay in the order they come in.
  pure def byTime(l: List[{ time: int, row: a }]): List[a] = l.foldl([], (sorted, e) => {
      val before = sorted.select(x => x.time >= e.time)
      before.append(e).concat(sorted.slice(before.length(), sorted.length()))
    }).foldl([], (rows, e) => rows.append(e.row))
  pure def byName(l: List[a], name: (a) => str): List[a] =
    mapped(shelf::inAlphabet(items(l).map(x => name(x))), n => l.select(x => name(x) == n)[0])

  pure def viewOf(c: Core): View = {
    index: c.index,
    screen: match c.address {
      | Nowhere => NoThread
      | At(t) => if (not(holds(c, t))) NotFound(t) else Showing({ thread: t, list: match c.lists.get(t).list {
          | Waiting => Waiting
          | Failed(e) => Failed(e)
          | Loaded(k) => Loaded(feedOf(k))
        } })
    },
  }

  pure def feedOf(k: Kept): Feed = {
    above: k.from,
    window: range(k.from, k.to).foldl([], (l, i) => {
      val b = k.blocks[i]
      l.append({
        id: b.id, revision: b.revision, kind: b.kind,
        isSelected: k.selection == Selected(b.id),
        starts: if (i == 0 or k.blocks[i - 1].turn != b.turn) TurnOf(b.turn) else NoTurn,
      })
    }),
    below: k.blocks.length() - k.to,
    turn: if (k.from == k.to) NoTurn else TurnOf(k.blocks[k.from].turn),
  }

  // ===== The core at work =====

  var core: Core
  // What went out of it and came back, as the server and the page know it. The core has no part in
  // these, and the properties are said with them.
  var made: List[Request]                    // every request, the first one first
  var came: int -> Said                      // by request to the server, what came for it first

  action begin = all { core' = NEW, made' = [], came' = Map() }

  action init = begin
  action step = {
    nondet e = eventsNow(core, made).oneOf()
    happen(e)
  }

  action happen(e) = all {
    isPossible(made, e),
    core' = after(core, e).core,
    made' = made.concat(after(core, e).asks),
    came' = match e {
      | Answer(a) => if (back(came, numberOf(a.to)) == Nothing) came.put(numberOf(a.to), a.said) else came
      | _ => came
    },
  }

  // Only what was asked for is answered.
  pure def isPossible(requests: List[Request], e: Event): bool = match e {
    | Answer(a) => items(requests).contains(a.to) and isAnswerTo(a.to, a.said)
    | _ => true
  }

  // An index has each folder once, and in it each thread. The blocks of a list have different ids, and
  // those of a turn stand together.
  pure def isAnswerTo(r: Request, said: Said): bool = match said {
    | Failure(_) => isToServer(r)
    | Projects(ps) => isToServer(r) and not(isForList(r)) and
        areDifferent(mapped(ps, p => p.folder)) and
        items(ps).forall(p => areDifferent(mapped(p.threads, t => t.name)))
    | Blocks(bs) => isForList(r) and areDifferent(mapped(bs, b => b.id)) and
        bs.indices().forall(i => bs.indices().forall(j =>
          i < j and bs[i].turn == bs[j].turn implies bs[j - 1].turn == bs[j].turn))
  }
  pure def areDifferent(l: List[a]): bool = items(l).size() == l.length()

  // Every event that could come now and differs in something that matters. `THREADS` has threads that
  // the index does not hold.
  pure def eventsNow(c: Core, requests: List[Request]): Set[Event] = Set(
    Start(3), Start(7), Open(Nowhere)).union(
    THREADS.map(t => Open(At(t)))).union(
    items(requests).filter(r => isToServer(r)).map(r => match r {
      | ForIndex(_) => Set([], SOME).map(ps => Projects(ps))
      | _ => 0.to(c.bound + 2).map(n => Blocks(listOf(200, [min(1, n), max(0, n - 1)])))
    }.union(Set(Failure("again"))).map(s => Answer({ to: r, said: s }))).flatten())

  // An index in the wrong order, with threads and without.
  pure val SOME: List[shelf::Project] = {
    pure def row(name, n) =
      { name: name, turns: shelf::Some(n), lastActive: shelf::Some(n), hasError: false }
    pure def project(name, threads) = { folder: name, id: name, hasError: false, threads: threads }
    [
      project("wheel", []), project("oven", [row("main", 1)]),
      project("kiln", [row("aside", 2), row("main", 3)]),
    ]
  }
  pure val THREADS: Set[Thread] = tuples(Set("kiln", "oven", "wheel"), Set("main", "aside", "bench"))
    .map(((p, n)) => { project: p, name: n })

  // A list of turns with these numbers of blocks. Its ids begin after `from`, and no two blocks that
  // stand together are alike in anything but their turn.
  pure def listOf(from: int, turns: List[int]): List[Block] =
    range(0, turns.length()).foldl([], (l, i) =>
      range(0, turns[i]).foldl(l, (l2, j) => {
        val n = l2.length() + 1
        l2.append({
          id: from + n, revision: 2 * n,
          kind: if (j == 0) (if (i % 2 == 0) User else Agent) else [Tools, Assistant, Marker][n % 3],
          turn: { number: i + 1, time: from + i },
        })
      }))

  // ----- What the properties are said with. Only they and the actions read the state, and give it to
  // these: Veil, with which this is checked, needs it so -----

  type Back = Nothing | Came(Said)
  pure def back(answers: int -> Said, n: int): Back =
    if (answers.keys().contains(n)) Came(answers.get(n)) else Nothing

  // The threads whose lists were asked for, and the number of the latest request for each.
  pure def asked(requests: List[Request]): Set[Thread] =
    items(requests).filter(r => isForList(r)).map(r => threadOf(r))
  pure def latest(requests: List[Request], t: Thread): int = requests.foldl(0, (n, r) =>
    if (isForList(r) and threadOf(r) == t) max(n, numberOf(r)) else n)
  // The threads of the index that came.
  pure def indexed(answers: int -> Said): Set[Thread] = match back(answers, 1) {
    | Came(said) => match said { | Projects(ps) => threadsOf(ps) | _ => Set() }
    | Nothing => Set()
  }
  // Whether the list of `t` is neither there nor on its way.
  pure def isMissing(requests: List[Request], answers: int -> Said, t: Thread): bool =
    not(asked(requests).contains(t)) or match back(answers, latest(requests, t)) {
    | Came(said) => match said { | Failure(_) => true | _ => false }
    | Nothing => false
  }

  // What a page with core `c` has of the list of `t` if `t` is the open thread.
  pure def shownIn(c: Core, t: Thread): Loading[Feed] =
    match viewOf({ ...c, address: At(t) }).screen {
      | Showing(s) => s.list
      | _ => Waiting
    }
  pure def everyList(c: Core, requests: List[Request], answers: int -> Said,
    p: (List[Block], Feed) => bool): bool =
      asked(requests).forall(t => match back(answers, latest(requests, t)) {
        | Came(said) => match said {
            | Blocks(blocks) => match shownIn(c, t) { | Loaded(feed) => p(blocks, feed) | _ => false }
            | _ => true
          }
        | Nothing => true
      })
  pure def everyEvent(c: Core, requests: List[Request], p: (Event, Core, List[Request]) => bool): bool =
    eventsNow(c, requests).forall(e => p(e, after(c, e).core, after(c, e).asks))

  // Which thread a page shows, whatever it shows of it.
  type Place = NoPlace | NotThere(Thread) | InThread(Thread)
  pure def placeIn(v: View): Place = match v.screen {
    | NoThread => NoPlace
    | NotFound(t) => NotThere(t)
    | Showing(s) => InThread(s.thread)
  }
  pure def placeOf(answers: int -> Said, a: Address): Place = match a {
    | Nowhere => NoPlace
    | At(t) => if (indexed(answers).contains(t)) InThread(t) else NotThere(t)
  }
  pure def isIndexThere(answers: int -> Said): bool = match back(answers, 1) {
    | Came(said) => match said { | Projects(_) => true | _ => false }
    | Nothing => false
  }

  pure def isLoaded(l: Loading[a]): bool = match l { | Loaded(_) => true | _ => false }
  // The thread whose list is on screen, not only waited for.
  pure def onScreen(v: View): Set[Thread] = match v.screen {
    | Showing(s) => if (isLoaded(s.list)) Set(s.thread) else Set()
    | _ => Set()
  }
  pure def selectedIn(v: View): List[int] = match v.screen {
    | Showing(s) => match s.list {
        | Loaded(l) => mapped(l.window.select(b => b.isSelected), b => b.id)
        | _ => []
      }
    | _ => []
  }

  pure def isToServer(r: Request): bool = match r { | IntoSight(_) => false | _ => true }
  pure def isForList(r: Request): bool = match r { | ForList(_) => true | _ => false }
  pure def numberOf(r: Request): int = match r {
    | ForIndex(x) => x.number
    | ForList(x) => x.number
    | IntoSight(x) => x.number
  }
  pure def threadOf(r: Request): Thread = match r {
    | ForIndex(_) => { project: "", name: "" }
    | ForList(x) => x.thread
    | IntoSight(_) => { project: "", name: "" }
  }
  pure def blockOf(r: Request): int = match r { | IntoSight(x) => x.block | _ => 0 }
  pure def isCounted(l: List[Request]): bool = l.indices().forall(i => numberOf(l[i]) == i + 1)

  pure def threadsOf(ps: List[shelf::Project]): Set[Thread] = items(ps).map(p =>
    items(p.threads).map(t => { project: p.folder, name: t.name })).flatten()
  // A row without a time is as one with time 0, which no row has.
  pure def timeOf(n: shelf::Number): int = match n {
    | None => 0
    | Some(t) => t
  }
  pure def newestOf(p: shelf::Project): int =
    items(p.threads).map(t => timeOf(t.lastActive)).fold(0, (a, b) => max(a, b))
  // Of two rows, the one with the later time stands first, and of two with one time the one whose
  // name is first in the alphabet. So only one order is possible.
  pure def inOrder(l: List[{ name: str, time: int }]): bool =
    l.indices().forall(i => l.indices().forall(j => i < j implies or {
      l[i].time > l[j].time,
      l[i].time == l[j].time and rankOf(l[i].name) < rankOf(l[j].name),
    }))
  pure def rankOf(n: str): int = shelf::ALPHABET.indices().fold(0, (acc, i) =>
    if (shelf::ALPHABET[i] == n) acc + i else acc)
  // Whether two lists without repetition hold the same, in any order.
  pure def isSame(l: List[a], m: List[a]): bool = l.length() == m.length() and items(l) == items(m)

  pure def items(l: List[a]): Set[a] = shelf::items(l)
  // Not to be used within its own `f`: Quint 0.35 then takes the inner `f` for the outer one.
  pure def mapped(l: List[a], f: (a) => b): List[b] = l.foldl([], (m, x) => m.append(f(x)))
  pure def min(a: int, b: int): int = if (a < b) a else b
  pure def max(a: int, b: int): int = if (a > b) a else b
}
