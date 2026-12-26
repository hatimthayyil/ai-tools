// The specification of a page of `ai app`, the browser's side of what `app_tab.qnt` has the server's
// side of: one page, its tab, and a connection on which anything can be lost.
//
//   the user picks a thread  the address names it at once, and the pick goes to the server
//   the page is shown        it asks for a stream, and says which tab it has and what it did
//   the stream says things   the page shows them, and brings a block into sight
//
// The page is the script `src/app/page.js`. No test repeats these steps on it: the script is kept to
// this by reading, so whoever changes one is to read the other. The server here is the machine of
// `app_tab.qnt`, whose own test repeats its steps.
// `app_page_check.qnt` has an example for checking it.
module app_page {
  import app_core as core from "./app_core"
  import app_tab as tab from "./app_tab"

  // ===== Properties =====

  // Once everything has arrived, the page shows what its address names: the thread that was picked
  // last, or that there is no such thread, or none. It has the thread's list, or why it cannot be read,
  // and the block that was to be brought into sight last has been.
  invariant thePageShowsItsAddress = isQuiet(world) implies isRight(world)

  // And everything does arrive. Whatever was lost until now, and whatever happens next, a page that is
  // shown comes to rest once nothing more is lost, and then it is right.
  invariant allArrivesInTheEnd = nowAndNext(world).forall(w => {
    val later = settled(if (w.page.isShown) w else after(w, Shows))
    isQuiet(later) and isRight(later)
  })

  // Only the user changes the address.
  invariant onlyTheUserChangesTheAddress = movesNow(world).forall(m => match m {
    | Picks(a) => after(world, m).page.address == a
    | _ => after(world, m).page.address == world.page.address
  })

  // A page that is hidden has no stream and asks for none, also when it was never shown.
  invariant aHiddenPageHasNoStream = nowAndNext(world).forall(w =>
    not(w.page.isShown) implies w.page.stream == Off and w.asking == [])

  // An event goes to a tab always with the same number, and never before the one that it follows. The
  // server relies on it.
  invariant anEventIsSentAgainUnchanged = and {
    items(sent).forall(x => items(sent).forall(y =>
      x.tab == y.tab and x.number == y.number implies x.address == y.address)),
    items(sent).forall(x => 1.to(x.number).forall(n =>
      items(sent).exists(y => y.tab == x.tab and y.number == n))),
    match world.post { | Answered(a) => a.answer != tab::TooEarly | _ => true },
  }

  // A page whose tab is still there gets a stream of that tab and not a new one, so nothing moves.
  invariant aPageKeepsItsTab = canBe(world, Attaches) and tab::isHeld(world.tabs, idOf(world.page.tab))
    implies after(world, Attaches).tabs.made == world.tabs.made

  // A new tab is sent what the address names if it began at another, and nothing else. An older pick
  // would bring back for a moment what the user has left.
  invariant aNewTabGetsNoOldPick = movesNow(world).forall(m => {
    val there = after(world, m)
    val later = there.page
    later.tab != world.page.tab implies later.picked ==
      if (startOf(there, later.tab) == core::Open(later.address)) [] else [later.address]
  })

  // A request of a core to bring a block into sight is carried out once, and none after a later one.
  invariant aBlockIsBroughtIntoSightOnce = scrolled.indices().forall(i => scrolled.indices().forall(j =>
    i < j and scrolled[i].tab == scrolled[j].tab implies scrolled[i].number < scrolled[j].number))

  // Every property, for a sequence to check at once.
  val everyRuleHolds = and {
    thePageShowsItsAddress, allArrivesInTheEnd, onlyTheUserChangesTheAddress, aHiddenPageHasNoStream,
    anEventIsSentAgainUnchanged, aPageKeepsItsTab, aNewTabGetsNoOldPick, aBlockIsBroughtIntoSightOnce,
  }

  // ===== What is assumed or abstracted =====
  // There is one page. What other pages do to it is that its tab ends (`Forgets`).
  // What a stream says arrives whole, or the connection is lost.
  // How long the page waits before it asks or sends again is not said, nor that it tells the user when
  //   the server does not answer.
  // A page that is unloaded is gone. If the browser brings it back, it is one whose tab has ended.

  // ===== The page =====

  type Line = Off | Asked | On(int)
  type Page = {
    address: core::Address,
    picked: List[core::Address],   // what the user picked and the server is not known to have
    asked: core::Address,          // what the address named when the page last asked for a stream
    tab: tab::SomeTab,             // the one its stream said last
    taken: int,                    // how many of its events that tab has
    shown: int,                    // the last request to bring a block into sight that it carried out
    isShown: bool,                 // the browser tab is in front
    stream: Line,
    view: tab::LastView,           // what it was told last
  }

  // An event on its way to the server, or the answer on its way back.
  type Post =
    | NoPost
    | Going({ tab: int, number: int, address: core::Address })
    | Answered({ tab: int, answer: tab::Answer })

  type World = {
    page: Page,
    asking: List[{ tab: tab::SomeTab, address: core::Address, shown: int }],   // one stream, or none
    post: Post,
    closed: Set[int],              // the streams that ended and the server has not noticed
    tabs: tab::Tabs,
  }

  type Move =
    | Picks(core::Address)         // by a click, or by going back or forward
    | Shows | Hides
    | Asks                         // for a stream
    | Attaches                     // what it asked arrives, and it has a stream
    | Told                         // what the stream has to say arrives
    | ToldInVain                   // it is lost, and the stream with it
    | Breaks                       // the stream is lost, or what was asked for it
    | Notices(int)                 // the server notices that a stream has ended
    | Sends                        // the first of what was picked
    | Arrives | Hears | Loses      // it arrives; the answer does; one of them is lost
    | IsRead({ read: tab::Read, said: core::Said })
    | Forgets                      // the page's tab was hidden for too long, or too many were

  pure def loaded(address: core::Address, isShown: bool): World = {
    page: {
      address: address, picked: [], asked: address, tab: tab::NotSaid, taken: 0, shown: 0,
      isShown: isShown, stream: Off, view: tab::NoView,
    },
    asking: [], post: NoPost, closed: Set(), tabs: tab::NO_TABS,
  }

  pure def after(w: World, m: Move): World = match m {
    | Picks(a) => { ...w, page: { ...w.page, address: a, picked: w.page.picked.append(a) } }
    | Shows => { ...w, page: { ...w.page, isShown: true } }
    | Hides => { val off = withoutStream(w) { ...off, page: { ...off.page, isShown: false } } }
    | Asks => {
        ...w, page: { ...w.page, stream: Asked, asked: w.page.address },
        asking: [{ tab: w.page.tab, address: w.page.address, shown: w.page.shown }],
      }
    | Attaches => {
        val out = tab::after(w.tabs, tab::Attach(w.asking[0]))
        { ...w, tabs: out.tabs, asking: [], page: { ...w.page, stream: On(out.tabs.streams) } }
      }
    | Told => {
        val out = tab::after(w.tabs, tab::Draw(streamOf(w)))
        { ...w, tabs: out.tabs, page: match out.drawing {
          | Drawn(d) => told(w.page, d)
          | NoNews => w.page
        } }
      }
    | ToldInVain => withoutStream({ ...w, tabs: tab::after(w.tabs, tab::Draw(streamOf(w))).tabs })
    | Breaks => withoutStream(w)
    | Notices(s) => {
        ...w, closed: w.closed.exclude(Set(s)), tabs: tab::after(w.tabs, tab::StreamEnded(s)).tabs,
      }
    | Sends => { ...w, post: Going({
        tab: idOf(w.page.tab), number: w.page.taken + 1, address: w.page.picked[0],
      }) }
    | Arrives => match w.post {
        | Going(p) => {
            val event = core::Open(p.address)
            val out = tab::after(w.tabs, tab::Post({ tab: p.tab, number: p.number, event: event }))
            { ...w, tabs: out.tabs, post: Answered({ tab: p.tab, answer: out.answer }) }
          }
        | _ => w
      }
    | Hears => match w.post {
        | Answered(a) => { ...w, post: NoPost, page: heard(w.page, a.tab, a.answer) }
        | _ => w
      }
    | Loses => { ...w, post: NoPost }
    | IsRead(d) => { ...w, tabs: tab::after(w.tabs, tab::ReadDone(d)).tabs }
    | Forgets => { ...w, tabs: tab::after(w.tabs, tab::Clock(w.tabs.now + tab::HOURS)).tabs }
  }

  // The page takes in what its stream says. With a new tab it counts from the beginning. That tab began
  // at the address that the page asked with. What waits is older than the address or the same, and an
  // earlier tab may have taken a pick that this one never had. So the address alone decides.
  pure def told(p: Page, d: tab::Drawing): Page = {
    val here = if (d.tab == tab::NotSaid or d.tab == p.tab) p else {
      ...p, tab: d.tab, taken: 0, shown: 0,
      picked: if (p.address == p.asked) [] else [p.address],
    }
    { ...here, view: tab::Has(d.view), shown: max(here.shown, scrolls(here, d)) }
  }
  // The request to bring a block into sight that it carries out then, or 0. It passes over one that it
  // has carried out.
  pure def scrolls(p: Page, d: tab::Drawing): int =
    if (tab::numberOf(d.show) > (if (d.tab == tab::NotSaid or d.tab == p.tab) p.shown else 0))
      tab::numberOf(d.show)
    else 0

  // An answer about a tab that the page has no more says nothing of the one it has. An event that was
  // not taken stays the first, and is sent again.
  pure def heard(p: Page, from: int, answer: tab::Answer): Page =
    if (p.tab != tab::IsTab(from) or answer != tab::Taken) p
    else { ...p, taken: p.taken + 1, picked: p.picked.slice(1, p.picked.length()) }

  pure def withoutStream(w: World): World = {
    ...w, asking: [], page: { ...w.page, stream: Off },
    closed: match w.page.stream { | On(s) => w.closed.union(Set(s)) | _ => w.closed },
  }

  pure def canBe(w: World, m: Move): bool = match m {
    | Picks(_) => w.page.isShown
    | Shows => not(w.page.isShown)
    | Hides => w.page.isShown
    | Asks => w.page.isShown and w.page.stream == Off
    | Attaches => w.asking != []
    | Told => hasNews(w)
    | ToldInVain => hasNews(w)
    | Breaks => w.page.stream != Off
    | Notices(s) => w.closed.contains(s)
    | Sends => w.post == NoPost and w.page.picked != [] and w.page.tab != tab::NotSaid
    | Arrives => match w.post { | Going(_) => true | _ => false }
    | Hears => match w.post { | Answered(_) => true | _ => false }
    | Loses => w.post != NoPost
    | IsRead(d) => w.tabs.reading.contains(d.read)
    | Forgets => w.tabs.idle != []
  }

  // Nothing is on its way, and nothing is left to do.
  pure def isQuiet(w: World): bool = and {
    w.page.isShown, streamOf(w) != 0, not(hasNews(w)),
    w.page.picked == [], w.post == NoPost, w.tabs.reading == Set(),
  }

  // The rest arrives, one thing after another, and nothing is lost. The page asks for a stream before it
  // sends to a tab that may have ended. A pick takes up to six steps: it is sent, it arrives, the answer
  // does, the thread is read, and the page is told of both.
  pure def settled(w: World): World = range(0, 30 + 6 * w.page.picked.length()).foldl(w, (l, _) => {
    val moves = [Hears, Arrives, Told, Attaches, Asks, Sends].select(m => canBe(l, m))
    if (moves != []) after(l, moves[0])
    else l.tabs.reading.fold(l, (x, r) => if (x != l) x else
      after(x, IsRead({ read: r, said: core::Blocks(core::listOf(10, [2])) })))
  })

  // ===== The page at work =====

  var world: World
  // What the page did, as nobody but the reader of this knows it.
  var sent: List[{ tab: int, number: int, address: core::Address }]
  var scrolled: List[{ tab: tab::SomeTab, number: int }]

  action begin(address, isShown) = all {
    world' = loaded(address, isShown), sent' = [], scrolled' = [],
  }

  action happen(m) = all {
    canBe(world, m),
    val later = after(world, m)
    all {
      world' = later,
      sent' = match later.post {
        | Going(p) => if (m == Sends) sent.append(p) else sent
        | _ => sent
      },
      scrolled' = match m {
        | Told => match tab::after(world.tabs, tab::Draw(streamOf(world))).drawing {
            | Drawn(d) => if (scrolls(world.page, d) == 0) scrolled
                else scrolled.append({ tab: later.page.tab, number: scrolls(world.page, d) })
            | NoNews => scrolled
          }
        | _ => scrolled
      },
    },
  }

  action init = {
    nondet address = ADDRESSES.oneOf()
    nondet isShown = Set(true, false).oneOf()
    begin(address, isShown)
  }
  action step = {
    nondet m = movesNow(world).oneOf()
    happen(m)
  }

  // A thread, another, one that the index does not hold, and none.
  pure val ADDRESSES: Set[core::Address] = Set(
    core::At(tab::KILN), core::At(tab::OVEN), core::At({ project: "oven", name: "aside" }),
    core::Nowhere)

  // Every move that could be made now.
  pure def movesNow(w: World): Set[Move] = Set(
    Set(Shows, Hides, Asks, Attaches, Told, ToldInVain, Breaks),
    Set(Sends, Arrives, Hears, Loses, Forgets),
    ADDRESSES.map(a => Picks(a)), w.closed.map(s => Notices(s)),
    tuples(w.tabs.reading, Set(core::Blocks(core::listOf(50, [1, 3])), core::Failure("damaged")))
      .map(((r, s)) => IsRead({ read: r, said: s })),
  ).flatten().filter(m => canBe(w, m))

  // ----- What the properties are said with. Only they and the actions read the state, and give it to
  // these: Veil, with which this is checked, needs it so -----

  // How things are, and how they would be after each move that could be made.
  pure def nowAndNext(w: World): Set[World] = Set(w).union(movesNow(w).map(m => after(w, m)))

  // Whether the page shows what its address names, all of it, and did what it was asked to.
  pure def isRight(w: World): bool = match w.page.view {
    | NoView => false
    | Has(view) => and {
        match w.page.address {
          | Nowhere => view.screen == core::NoThread
          | At(t) => match view.screen {
              | Showing(s) => s.thread == t and s.list != core::Waiting
              | NotFound(x) => x == t and not(core::threadsOf(tab::PROJECTS).contains(t))
              | NoThread => false
            }
        },
        w.tabs.held.keys().exists(id => w.page.tab == tab::IsTab(id) and
          w.page.shown == tab::numberOf(tab::latest(w.tabs.held.get(id)))),
      }
  }

  // The event that the core of a tab got first, after its start and the index: the address it began at.
  pure def startOf(w: World, t: tab::SomeTab): core::Event = w.tabs.held.get(idOf(t)).took[2]
  pure def streamOf(w: World): int = match w.page.stream { | On(s) => s | _ => 0 }
  pure def hasNews(w: World): bool = streamOf(w) != 0 and
    tab::after(w.tabs, tab::Draw(streamOf(w))).drawing != tab::NoNews
  pure def idOf(t: tab::SomeTab): int = match t { | IsTab(id) => id | NotSaid => 0 }
  pure def items(l: List[a]): Set[a] = l.indices().map(i => l[i])
  pure def max(a: int, b: int): int = if (a > b) a else b
}
