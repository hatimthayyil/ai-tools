// The specification of the tabs of `ai app`: what stands on the server between a page and its core.
//
//   a stream attaches        the page is told its tab's id and all that it shows
//   the page sends an event  the core gets it, and the stream says what has changed
//   the page is hidden       its stream ends, and the tab goes on without
//   the page is shown again  another stream attaches, and everything is as it was
//
// The tabs are one machine. Streams, posts, reads and the clock are around it, and tell it what
// happens. What a core does is in `app_core.qnt`: here it takes what it is given, and has a view and
// requests. `app_page.qnt` has the page's side. `app_tab_replay.qnt` has fixed sequences of the steps
// here, to be repeated on the code. `init` and `step` take any steps in any order.
// `app_tab_check.qnt` has an example for checking it.
module app_tab {
  import app as shelf from "./app"
  import app_core as core from "./app_core"

  // ===== Properties =====

  // ----- Events. `took` is all that a tab's core was given -----

  // A core is started and has the index and the address that its page had, before any event.
  invariant aCoreBeginsAtTheAddress = everyTab(tabs, (id, tab) =>
    tab.took.length() >= 3 and
      tab.took.slice(0, 3) == [core::Start(BOUND), INDEX, core::Open(addressOf(attached, id))])

  // After the address it has got each event that was acknowledged, once and in the order of the numbers,
  // and nothing else from the page.
  invariant everyEventReachesTheCoreOnce = everyTab(tabs, (id, tab) => {
    val sent = posts.select(p => p.tab == id and p.answer == Taken)
    val last = sent.foldl(0, (n, p) => core::max(n, p.number))
    val first = core::Open(addressOf(attached, id))
    tab.took.select(e => isOpen(e)) == range(1, last + 1).foldl([first], (l, n) =>
      l.append(sent.select(p => p.number == n)[0].event))
  })

  // An event is acknowledged if the core has it by then, and refused if one before it is missing.
  invariant anEventIsAnsweredForWhatItIs = everyInput(tabs, (i, out) => match i {
    | Post(p) => out.answer ==
        if (not(isHeld(tabs, p.tab))) NoTab
        else if (range(1, p.number).foldl(true, (l, n) => l and wasTaken(posts, p.tab, n))) Taken
        else TooEarly
    | _ => true
  })

  // ----- Streams -----

  // A stream that names a held tab is that tab's, and its core is told nothing, so nothing moves.
  invariant attachingTellsTheCoreNothing = everyInput(tabs, (i, out) => match i {
    | Attach(a) => tabs.held.keys().forall(id => and {
        out.tabs.held.get(id).took == tabs.held.get(id).took,
        a.tab == IsTab(id) implies out.answer == Attached(tabs.streams + 1) and
          streamsOf(out.tabs.held.get(id)) == [tabs.streams + 1],
      })
    | _ => true
  })

  // A stream says first which tab it is of. All that it says is of the present: the view as it is now.
  invariant aStreamShowsThePresent = everyInput(tabs, (i, out) => match i {
    | Draw(s) => match out.drawing {
        | Drawn(d) => ofStream(tabs, s, (id, tab) => d.view == viewOf(tab) and
            d.tab == if (drawings.select(x => x.stream == s) == []) IsTab(id) else NotSaid)
        | NoNews => true
      }
    | _ => true
  })

  // While a stream has nothing to say, its page has the present view.
  invariant aSilentStreamHasSaidItAll = everyInput(tabs, (i, out) => match i {
    | Draw(s) => out.drawing == NoNews implies ofStream(tabs, s, (_, tab) => {
        val said = drawings.select(x => x.stream == s)
        said != [] and said[said.length() - 1].drawing.view == viewOf(tab)
      })
    | _ => true
  })

  // The page is told to bring a block into sight exactly when it has not carried out the core's latest
  // request to: that is newer than the one it named when it attached, and than all that this stream
  // told it. What it named does not count for a new tab, since it was of another core.
  invariant aBlockIsBroughtIntoSightOnce = everyInput(tabs, (i, out) => match i {
    | Draw(s) => ofStream(tabs, s, (_, tab) => {
        val had = drawings.select(x => x.stream == s).foldl(shownAt(attached, s), (n, x) =>
          core::max(n, numberOf(x.drawing.show)))
        match out.drawing {
          | Drawn(d) => d.show == if (numberOf(latest(tab)) > had) latest(tab) else NoBlock
          | NoNews => numberOf(latest(tab)) <= had
        }
      })
    | _ => true
  })

  // Who asks for a stream is told its number, which no stream had, and one tab has it. A tab has one
  // stream, the last that attached to it. The one before is told to end, as is the stream of a page that
  // is unloaded. What is heard of such an end later changes nothing.
  invariant aTabHasOneStream = everyInput(tabs, (i, out) => match i {
    | Attach(a) => and {
        out.answer == Attached(attached.length() + 1),
        out.tabs.held.keys().filter(id =>
          streamsOf(out.tabs.held.get(id)) == [attached.length() + 1]).size() == 1,
        out.ends == match a.tab {
          | IsTab(id) => if (isHeld(tabs, id)) streamsOf(tabs.held.get(id)) else []
          | NotSaid => []
        },
      }
    | Leave(id) => isHeld(tabs, id) implies out.ends == streamsOf(tabs.held.get(id))
    | StreamEnded(s) => tabs.held.keys().forall(id => streamsOf(tabs.held.get(id)) != [s]) implies
        out.tabs == tabs
    | _ => true
  })

  // ----- The end of a tab -----

  // A tab ends when its page says so. Otherwise it ends only without a stream: when that has lasted for
  // `HOURS`, whatever its page sent meanwhile, or as the one longest without when there are more than
  // `IDLE`. It ends then and not later.
  invariant aTabEndsForAReason = everyInput(tabs, (i, out) => {
    val away = hidden(tabs, attached, closed)
    tabs.held.keys().exclude(out.tabs.held.keys()) == match i {
      | Leave(id) => tabs.held.keys().intersect(Set(id))
      | Clock(now) => items(away).filter(h => now - h.at >= HOURS).map(h => h.tab)
      | StreamEnded(s) => if (away.length() == IDLE and tabs.held.keys().exists(id =>
            streamsOf(tabs.held.get(id)) == [s])) Set(away[0].tab) else Set()
      | _ => Set()
    }
  })

  // So the tabs without a stream are few, and none has been so for long.
  invariant fewTabsGoWithoutAStream = {
    val away = hidden(tabs, attached, closed)
    away.length() <= IDLE and items(away).forall(h => clock - h.at < HOURS)
  }

  // The id of a tab that ended is not held again: who names it gets a new tab, with an id that none
  // has had.
  invariant anEndedTabStaysEnded = everyInput(tabs, (_, out) =>
    out.tabs.held.keys().forall(id => isHeld(tabs, id) or not(items(attached).exists(a => a.tab == id))))

  // ----- Reads -----

  // Every request of a core to the server is answered: it was already, or its thread is being read, or
  // it waits its turn while as many are read as may be.
  invariant everyRequestIsAnswered = everyTab(tabs, (id, tab) => {
    val unanswered = requestsOf(tab).filter(r => core::isToServer(r) and not(items(tab.took).exists(e =>
      match e { | Answer(a) => a.to == r | _ => false })))
    unanswered == items(tabs.queue).union(tabs.reading).filter(r => r.tab == id).map(r => r.request)
  }) and (tabs.queue != [] implies tabs.reading.size() == READS)

  // No more threads are read at once than may be, and none is still to be read for a tab that ended.
  invariant fewThreadsAreReadAtOnce = tabs.reading.size() <= READS and
    items(tabs.queue).forall(r => isHeld(tabs, r.tab))

  // A read that begins is told to, once, and none begins before one that was asked for earlier.
  invariant readsBeginInTurn = everyInput(tabs, (_, out) => and {
    items(out.reads) == out.tabs.reading.exclude(tabs.reading),
    items(out.reads).forall(r => items(out.tabs.queue).forall(x => r.number < x.number)),
  })

  // What is read for a tab goes to that tab alone, and to none if it has ended.
  invariant aReadIsForItsTab = everyInput(tabs, (i, out) => match i {
    | ReadDone(d) => tabs.held.keys().forall(id => out.tabs.held.get(id).took ==
        tabs.held.get(id).took.concat(if (d.read.tab != id) [] else
          [core::Answer({ to: d.read.request, said: d.said })]))
    | _ => true
  })

  // Every property, for a sequence to check at once.
  val everyRuleHolds = and {
    aCoreBeginsAtTheAddress, everyEventReachesTheCoreOnce, anEventIsAnsweredForWhatItIs,
    attachingTellsTheCoreNothing,
    aStreamShowsThePresent, aSilentStreamHasSaidItAll, aBlockIsBroughtIntoSightOnce,
    aTabHasOneStream, aTabEndsForAReason, fewTabsGoWithoutAStream, anEndedTabStaysEnded,
    everyRequestIsAnswered, fewThreadsAreReadAtOnce, readsBeginInTurn, aReadIsForItsTab,
  }

  // ===== What is assumed or abstracted =====
  // A page sends an event again unchanged, with its number, until it is answered.
  // A stream can be lost with a drawing in it. So a page says, when it attaches, which request to bring
  //   a block into sight it carried out last.
  // An id is a number here. The code puts a name of the start before it, so that a page left open from
  //   an earlier start names no tab of this one.
  // The index is in memory when the first tab is made, and is the same for all.
  // A timer says what time it is, also when nothing else happens. A tab ends when it is next heard.

  // ===== The tabs =====

  // The program has 4, 8 and 8.
  pure val READS = 2           // the most threads that are read at once
  pure val IDLE = 2            // the most tabs without a stream
  pure val HOURS = 3           // how long a tab goes on without one
  pure val BOUND = 3           // of a core's window

  type SomeTab = NotSaid | IsTab(int)
  type Sight = NoBlock | Block({ number: int, block: int })
  type Drawing = { tab: SomeTab, view: core::View, show: Sight }

  // `drew` is the last view it was given, `shown` the last request for sight that its page has.
  type LastView = NoView | Has(core::View)
  type Stream = { number: int, drew: LastView, shown: int }

  type Tab = {
    took: List[core::Event],   // what the core was given, the first first
    last: int,                 // the number of the page's last event
    stream: List[Stream],      // one, or none
  }
  type Read = { number: int, tab: int, request: core::Request }

  type Tabs = {
    held: int -> Tab,
    idle: List[{ tab: int, since: int }],   // the tabs without a stream, the one longest without first
    reading: Set[Read], queue: List[Read],
    now: int,
    made: int, streams: int, asked: int,    // how many tabs, streams and reads there have been
  }

  type Input =
    | Attach({ tab: SomeTab, address: core::Address, shown: int })
    | StreamEnded(int)
    | Post({ tab: int, number: int, event: core::Event })
    | ReadDone({ read: Read, said: core::Said })
    | Leave(int)               // the page is unloaded
    | Clock(int)
    | Draw(int)                // the stream has room

  type Answer = NoAnswer | Attached(int) | Taken | TooEarly | NoTab
  type News = NoNews | Drawn(Drawing)
  type Output = { tabs: Tabs, answer: Answer, ends: List[int], reads: List[Read], drawing: News }

  pure def after(s: Tabs, i: Input): Output = match i {
    | Attach(a) => withStream(s, a.tab, a.address, a.shown)
    | StreamEnded(n) => only(withoutStream(s, n))
    | Post(p) => posted(s, p.tab, p.number, p.event)
    | ReadDone(d) => {
        val rest = { ...s, reading: s.reading.exclude(Set(d.read)) }
        val answer = core::Answer({ to: d.read.request, said: d.said })
        begun(if (s.held.keys().contains(d.read.tab)) given(rest, d.read.tab, answer) else rest)
      }
    | Leave(id) => if (not(s.held.keys().contains(id))) only(s)
        else { ...only(ended(s, id)), ends: streamsOf(s.held.get(id)) }
    | Clock(now) => only(s.idle.select(x => now - x.since >= HOURS)
        .foldl({ ...s, now: now }, (l, x) => ended(l, x.tab)))
    | Draw(n) => drawn(s, n)
  }

  pure def only(s: Tabs): Output =
    { tabs: s, answer: NoAnswer, ends: [], reads: [], drawing: NoNews }

  // A stream of a tab that is not held gets a new one, whose core is started, has the index, and is
  // given the page's address.
  pure def withStream(s: Tabs, named: SomeTab, address: core::Address, shown: int): Output = {
    val n = s.streams + 1
    val stream = { number: n, drew: NoView, shown: shown }
    match (if (s.held.keys().map(id => IsTab(id)).contains(named)) named else NotSaid) {
      | IsTab(id) => {
          ...only({
            ...s, streams: n, idle: s.idle.select(x => x.tab != id),
            held: s.held.set(id, { ...s.held.get(id), stream: [stream] }),
          }),
          answer: Attached(n), ends: streamsOf(s.held.get(id)),
        }
      | NotSaid => {
          val id = s.made + 1
          val tab = {
            took: [core::Start(BOUND), INDEX], last: 0, stream: [{ ...stream, shown: 0 }],
          }
          val made = { ...s, streams: n, made: id, held: s.held.put(id, tab) }
          { ...begun(given(made, id, core::Open(address))), answer: Attached(n) }
        }
    }
  }

  pure def withoutStream(s: Tabs, n: int): Tabs =
    s.held.keys().filter(id => streamsOf(s.held.get(id)) == [n]).fold(s, (l, id) => {
      val idle = l.idle.append({ tab: id, since: l.now })
      val later = { ...l, idle: idle, held: l.held.set(id, { ...l.held.get(id), stream: [] }) }
      if (idle.length() > IDLE) ended(later, idle[0].tab) else later
    })

  pure def ended(s: Tabs, id: int): Tabs = {
    ...s, held: s.held.keys().exclude(Set(id)).mapBy(x => s.held.get(x)),
    idle: s.idle.select(x => x.tab != id), queue: s.queue.select(r => r.tab != id),
  }

  pure def posted(s: Tabs, id: int, n: int, e: core::Event): Output =
    if (not(s.held.keys().contains(id))) { ...only(s), answer: NoTab }
    else if (n > s.held.get(id).last + 1) { ...only(s), answer: TooEarly }
    else if (n <= s.held.get(id).last) { ...only(s), answer: Taken }
    else {
      val counted = { ...s, held: s.held.set(id, { ...s.held.get(id), last: n }) }
      { ...begun(given(counted, id, e)), answer: Taken }
    }

  // The core of `id` takes `e`. What it asks the server for joins the queue.
  pure def given(s: Tabs, id: int, e: core::Event): Tabs = {
    val tab = s.held.get(id)
    val asks = core::after(coreOf(tab.took), e).asks.select(r => core::isToServer(r))
    asks.foldl({ ...s, held: s.held.set(id, { ...tab, took: tab.took.append(e) }) }, (l, r) => {
      ...l, asked: l.asked + 1, queue: l.queue.append({ number: l.asked + 1, tab: id, request: r }),
    })
  }

  // Reads begin while there is room, in the order they were asked for.
  pure def begun(s: Tabs): Output = {
    val n = core::min(READS - s.reading.size(), s.queue.length())
    val reads = s.queue.slice(0, n)
    {
      ...only({
        ...s, reading: s.reading.union(items(reads)), queue: s.queue.slice(n, s.queue.length()),
      }),
      reads: reads,
    }
  }

  pure def drawn(s: Tabs, n: int): Output =
    s.held.keys().filter(id => streamsOf(s.held.get(id)) == [n]).fold(only(s), (_, id) => {
      val tab = s.held.get(id)
      val stream = tab.stream[0]
      val show = if (numberOf(latest(tab)) > stream.shown) latest(tab) else NoBlock
      if (stream.drew == Has(viewOf(tab)) and show == NoBlock) only(s)
      else {
        val later = {
          ...stream, drew: Has(viewOf(tab)), shown: core::max(stream.shown, numberOf(show)),
        }
        {
          ...only({ ...s, held: s.held.set(id, { ...tab, stream: [later] }) }),
          drawing: Drawn({
            tab: if (stream.drew == NoView) IsTab(id) else NotSaid, view: viewOf(tab), show: show,
          }),
        }
      }
    })

  // The core that was given `took`, and what it has.
  pure def coreOf(took: List[core::Event]): core::Core =
    took.foldl(core::NEW, (c, e) => core::after(c, e).core)
  pure def viewOf(tab: Tab): core::View = core::viewOf(coreOf(tab.took))
  pure def requestsOf(tab: Tab): Set[core::Request] =
    tab.took.foldl({ core: core::NEW, asks: Set() }, (l, e) => {
      val out = core::after(l.core, e)
      { core: out.core, asks: l.asks.union(items(out.asks)) }
    }).asks
  // Its latest request to bring a block into sight.
  pure def latest(tab: Tab): Sight = requestsOf(tab).fold(NoBlock, (l, r) => match r {
    | IntoSight(x) => if (x.number > numberOf(l)) Block(x) else l
    | _ => l
  })

  // ===== The tabs at work =====

  type EventPosted = { tab: int, number: int, event: core::Event, answer: Answer }
  type StreamAttached =
    { stream: int, tab: int, isNew: bool, address: core::Address, shown: int }
  type StreamClosed = { stream: int, at: int }

  var tabs: Tabs
  // What was said on both sides, as the pages know it. The machine has no part in these, and the
  // properties are said with them.
  var posts: List[EventPosted]
  var attached: List[StreamAttached]
  var drawings: List[{ stream: int, drawing: Drawing }]
  var closed: List[StreamClosed]    // the streams whose end was heard, and when
  var clock: int

  pure val NO_TABS: Tabs = {
    held: Map(), idle: [], reading: Set(), queue: [], now: 0, made: 0, streams: 0, asked: 0,
  }

  action begin = all {
    tabs' = NO_TABS,
    posts' = [], attached' = [], drawings' = [], closed' = [], clock' = 0,
  }

  action init = begin
  action step = {
    nondet i = inputsNow(tabs).filter(i => isPossible(tabs, i)).oneOf()
    happen(i)
  }

  action happen(i) = all {
    isPossible(tabs, i),
    val out = after(tabs, i)
    all {
      tabs' = out.tabs,
      posts' = match i {
        | Post(p) => posts.append({ tab: p.tab, number: p.number, event: p.event, answer: out.answer })
        | _ => posts
      },
      attached' = match i {
        | Attach(a) => attached.append({
            stream: out.tabs.streams, isNew: out.tabs.made > tabs.made, address: a.address,
            shown: a.shown,
            tab: out.tabs.held.keys().filter(id =>
              streamsOf(out.tabs.held.get(id)) == [out.tabs.streams]).fold(0, (_, id) => id),
          })
        | _ => attached
      },
      drawings' = match i {
        | Draw(s) => match out.drawing {
            | Drawn(d) => drawings.append({ stream: s, drawing: d })
            | NoNews => drawings
          }
        | _ => drawings
      },
      closed' = match i {
        | StreamEnded(s) =>
            if (items(closed).exists(x => x.stream == s) or s > attached.length()) closed
            else closed.append({ stream: s, at: clock })
        | _ => closed
      },
      clock' = match i { | Clock(now) => now | _ => clock },
    },
  }

  pure def isPossible(s: Tabs, i: Input): bool = match i {
    | ReadDone(d) => s.reading.contains(d.read) and core::isAnswerTo(d.read.request, d.said)
    | Clock(now) => now >= s.now
    | _ => true
  }

  // Every input that could come now and differs in something that matters. One tab and one stream are
  // named that there never were.
  pure def inputsNow(s: Tabs): Set[Input] = {
    val ids = 1.to(s.made + 1)
    val streams = 1.to(s.streams + 1)
    Set(
      tuples(ids.map(id => IsTab(id)).union(Set(NotSaid)),
        Set(core::Nowhere, core::At(OVEN)), 0.to(2))
        .map(((t, a, n)) => Attach({ tab: t, address: a, shown: n })),
      streams.map(n => StreamEnded(n)), streams.map(n => Draw(n)), ids.map(id => Leave(id)),
      tuples(ids, 1.to(4), Set(core::Nowhere, core::At(KILN), core::At(OVEN)))
        .map(((id, n, a)) => Post({ tab: id, number: n, event: core::Open(a) })),
      tuples(s.reading, Set(core::Blocks(core::listOf(50, [2])), core::Failure("damaged")))
        .map(((r, a)) => ReadDone({ read: r, said: a })),
      0.to(HOURS).map(h => Clock(s.now + h)),
    ).flatten()
  }

  // The index that every core is given.
  pure val KILN: core::Thread = { project: "kiln", name: "main" }
  pure val ASIDE: core::Thread = { project: "kiln", name: "aside" }
  pure val OVEN: core::Thread = { project: "oven", name: "main" }
  pure def row(name: str): shelf::ThreadRow =
    { name: name, turns: shelf::Some(1), lastActive: shelf::Some(1), hasError: false }
  pure val PROJECTS: List[shelf::Project] = [
    { folder: "kiln", id: "k", hasError: false, threads: [row("main"), row("aside")] },
    { folder: "oven", id: "o", hasError: false, threads: [row("main")] },
  ]
  pure val INDEX: core::Event =
    core::Answer({ to: core::ForIndex({ number: 1 }), said: core::Projects(PROJECTS) })

  // ----- What the properties are said with. Only they and the actions read the state, and give it to
  // these: Veil, with which this is checked, needs it so -----

  pure def everyInput(s: Tabs, p: (Input, Output) => bool): bool =
    inputsNow(s).filter(i => isPossible(s, i)).forall(i => p(i, after(s, i)))
  pure def everyTab(s: Tabs, p: (int, Tab) => bool): bool =
    s.held.keys().forall(id => p(id, s.held.get(id)))
  // Of the tab that has stream `n`, if one has.
  pure def ofStream(s: Tabs, n: int, p: (int, Tab) => bool): bool = s.held.keys().forall(id =>
    streamsOf(s.held.get(id)) == [n] implies p(id, s.held.get(id)))

  pure def isHeld(s: Tabs, id: int): bool = s.held.keys().contains(id)
  // The held tabs whose last stream was heard to end, and when. The one hidden first is the first.
  pure def hidden(s: Tabs, streams: List[StreamAttached], ends: List[StreamClosed]):
    List[{ tab: int, at: int }] = ends.foldl([], (l, x) => {
      val whose = s.held.keys().filter(id => lastStreamOf(streams, id) == x.stream)
      if (whose == Set()) l else l.append({ tab: whose.fold(0, (_, id) => id), at: x.at })
    })
  pure def lastStreamOf(streams: List[StreamAttached], id: int): int =
    streams.select(a => a.tab == id).foldl(0, (_, a) => a.stream)
  pure def wasTaken(events: List[EventPosted], id: int, n: int): bool =
    items(events).exists(p => p.tab == id and p.number == n and p.answer == Taken)
  pure def shownAt(streams: List[StreamAttached], n: int): int =
    streams.select(a => a.stream == n and not(a.isNew)).foldl(0, (_, a) => a.shown)
  // The address that the page had when tab `id` was made.
  pure def addressOf(streams: List[StreamAttached], id: int): core::Address =
    streams.select(a => a.tab == id and a.isNew).foldl(core::Nowhere, (_, a) => a.address)

  pure def streamsOf(tab: Tab): List[int] = tab.stream.foldl([], (l, s) => l.append(s.number))
  pure def isOpen(e: core::Event): bool = match e { | Open(_) => true | _ => false }
  pure def numberOf(s: Sight): int = match s { | Block(x) => x.number | NoBlock => 0 }
  pure def items(l: List[a]): Set[a] = l.indices().map(i => l[i])
}
