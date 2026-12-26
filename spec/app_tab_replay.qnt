/// Fixed sequences of the steps of `app_tab.qnt`, for a test to repeat on the machine that holds the
/// tabs. Every step is given its values, so a sequence always runs the same. After each step every
/// property of `app_tab.qnt` is checked, for every input that could come next too.
///
/// `quint test spec/app_tab_replay.qnt --max-samples 1` runs them without the machine.
module app_tab_replay {
  import app_core as core from "./app_core"
  import app_tab.* from "./app_tab"

  /// What the machine gives for an input. A drawing has the view of a core that was given `took`.
  type Told = {
    answer: Answer, ends: List[int], reads: List[Read],
    drawing: Sent,
  }
  type Sent = Nothing | Drew({ tab: SomeTab, took: List[core::Event], show: Sight })

  /// What the last step did, for the test to do the same.
  type Step =
    | Begun({ name: str, reads: int, idle: int, hours: int, bound: int, index: core::Event })
    | Happened({ input: Input, told: Told })
    // Every input that could come now, each by itself, with what it would give.
    | Tried({ told: Input -> Told })

  // Quint Connect reads each step from this variable.
  var lastAction: Step

  def toldFor(i: Input): Told = {
    val out = after(tabs, i)
    {
      answer: out.answer, ends: out.ends, reads: out.reads,
      drawing: match out.drawing {
        | NoNews => Nothing
        | Drawn(d) => Drew({ tab: d.tab, show: d.show, took: match i {
            | Draw(s) => tabs.held.keys().filter(id => streamsOf(tabs.held.get(id)) == [s])
                .fold([], (_, id) => tabs.held.get(id).took)
            | _ => []
          } })
      },
    }
  }

  run begins(name) = all {
    begin,
    lastAction' = Begun({
      name: name, reads: READS, idle: IDLE, hours: HOURS, bound: BOUND, index: INDEX,
    }),
  }.expect(everyRuleHolds)
  run happens(i) = all { happen(i), lastAction' = Happened({ input: i, told: toldFor(i) }) }
    .expect(everyRuleHolds)
  /// Nothing changes: it says what would be.
  run triesAll = all {
    tabs' = tabs, posts' = posts, attached' = attached, drawings' = drawings,
    closed' = closed, clock' = clock,
    lastAction' = Tried({
      told: inputsNow(tabs).filter(i => isPossible(tabs, i)).mapBy(i => toldFor(i)),
    }),
  }

  /// A page asks for its first stream, with a thread in its address.
  run comesAt(t) = happens(Attach({ tab: NotSaid, address: core::At(t), shown: 0 }))
  /// Its address names no thread.
  run comes = happens(Attach({ tab: NotSaid, address: core::Nowhere, shown: 0 }))
  /// A page asks for another stream. `shown` is the last request for sight it carried out.
  run comesBack(id, t, shown) =
    happens(Attach({ tab: IsTab(id), address: core::At(t), shown: shown }))
  run hides(stream) = happens(StreamEnded(stream))
  run draws(stream) = happens(Draw(stream))
  run picks(id, n, t) = happens(Post({ tab: id, number: n, event: core::Open(core::At(t)) }))
  /// The oldest of the reads that were asked for and are going on is done: two blocks from `from`.
  run isRead(from) = happens(ReadDone({ read: firstRead, said: core::Blocks(core::listOf(from, [2])) }))
  run fails = happens(ReadDone({ read: firstRead, said: core::Failure("damaged") }))
  def firstRead: Read = tabs.reading.fold({ number: 0, tab: 0, request: core::ForIndex({ number: 0 }) },
    (l, r) => if (l.number == 0 or r.number < l.number) r else l)

  def told(ok: Told => bool): bool = match lastAction { | Happened(h) => ok(h.told) | _ => false }
  def answers(a: Answer): bool = told(t => t.answer == a)
  def asksToRead(numbers: List[int]): bool = told(t => core::mapped(t.reads, r => r.number) == numbers)
  /// Whether the last step drew, with this id and this request for sight.
  def drew(tab: SomeTab, show: Sight): bool = told(t => match t.drawing {
    | Drew(d) => d.tab == tab and d.show == show
    | Nothing => false
  })
  def drewNothing: bool = told(t => t.drawing == Nothing)

  // ----- A page and its streams -----

  /// The page is hidden while its thread is on it. While it is away its last click arrives, and the
  /// thread is read. When it is back, the page is told all of it, and nothing twice.
  run aPageIsHiddenAndShownTest = begins("a page is hidden and shown")
    .then(comesAt(KILN))
    .expect(answers(Attached(1)) and asksToRead([1]))
    .then(draws(1))
    .expect(drew(IsTab(1), NoBlock))
    .then(isRead(10))
    .then(draws(1))
    .expect(drew(NotSaid, Block({ number: 1, block: 12 })))
    .then(draws(1))
    .expect(drewNothing)
    .then(triesAll)
    .then(hides(1))
    .then(picks(1, 1, OVEN))
    .expect(answers(Taken) and asksToRead([2]))
    .then(isRead(20))
    .then(comesBack(1, KILN, 1))
    .expect(answers(Attached(2)) and asksToRead([]))
    .then(draws(2))
    .expect(drew(IsTab(1), Block({ number: 2, block: 22 })))
    .then(hides(2))
    .then(comesBack(1, OVEN, 2))
    .then(draws(3))
    .expect(drew(IsTab(1), NoBlock))
    .then(triesAll)

  /// The stream ends with a drawing in it that the page never had. The page says so by what it carried
  /// out, and is told again.
  run aDrawingIsLostTest = begins("a drawing is lost")
    .then(comesAt(KILN))
    .then(draws(1))
    .then(isRead(10))
    .then(draws(1))
    .expect(drew(NotSaid, Block({ number: 1, block: 12 })))
    .then(hides(1))
    .then(comesBack(1, KILN, 0))
    .then(draws(2))
    .expect(drew(IsTab(1), Block({ number: 1, block: 12 })))
    .then(draws(2))
    .expect(drewNothing)

  /// The page has a new stream before the end of the old one is noticed.
  run twoStreamsAtOnceTest = begins("two streams at once")
    .then(comes)
    .then(draws(1))
    .then(comesBack(1, KILN, 0))
    .expect(answers(Attached(2)) and told(t => t.ends == [1]))
    .then(draws(1))
    .expect(drewNothing)
    .then(hides(1))
    .then(picks(1, 1, OVEN))
    .then(draws(2))
    .expect(drew(IsTab(1), NoBlock))
    .then(triesAll)

  /// A stream has no room while the user picks two threads and both are read. It is then told how
  /// things are, and only the latest block to bring into sight.
  run aStreamIsBehindTest = begins("a stream is behind")
    .then(comesAt(KILN))
    .then(isRead(10))
    .then(picks(1, 1, OVEN))
    .then(isRead(20))
    .then(picks(1, 2, KILN))
    .then(draws(1))
    .expect(drew(IsTab(1), Block({ number: 3, block: 12 })))
    .then(draws(1))
    .expect(drewNothing)

  // ----- Events -----

  /// The answer to the first event is lost, so it comes again: at once, and when its thread could not
  /// be read, which a core that got it twice would ask for again. The third comes before the second.
  run anEventIsSentAgainTest = begins("an event is sent again")
    .then(comes)
    .then(picks(1, 1, KILN))
    .expect(answers(Taken) and asksToRead([1]))
    .then(picks(1, 1, KILN))
    .expect(answers(Taken) and asksToRead([]))
    .then(fails)
    .then(picks(1, 1, KILN))
    .expect(answers(Taken) and asksToRead([]))
    .then(picks(1, 3, ASIDE))
    .expect(answers(TooEarly))
    .then(picks(1, 2, OVEN))
    .then(picks(1, 3, ASIDE))
    .then(picks(1, 1, KILN))
    .expect(answers(Taken))
    .then(draws(1))
    .then(triesAll)

  // ----- The end of a tab -----

  /// A page is unloaded with its stream open, and another without. Who names their tabs after that
  /// gets a new one, which opens the thread in the address and counts events from 1.
  run aPageIsUnloadedTest = begins("a page is unloaded")
    .then(comes)
    .then(comes)
    .then(happens(Leave(1)))
    .expect(told(t => t.ends == [1]))
    .then(hides(1))
    .then(hides(2))
    .then(happens(Leave(2)))
    .expect(told(t => t.ends == []))
    .then(happens(Leave(2)))
    .then(picks(1, 1, KILN))
    .expect(answers(NoTab))
    .then(comesBack(1, OVEN, 4))
    .expect(answers(Attached(3)) and asksToRead([1]))
    .then(draws(3))
    .expect(drew(IsTab(3), NoBlock))
    .then(picks(3, 1, KILN))
    .expect(answers(Taken))
    .then(triesAll)

  /// Of three tabs without a stream the one longest without ends. An event does not keep it. A tab that
  /// had a stream again meanwhile is not that one.
  run tooManyTabsAreHiddenTest = begins("too many tabs are hidden")
    .then(comes).then(comes).then(comes)
    .then(hides(1))
    .then(hides(2))
    .then(comesBack(1, KILN, 0))
    .then(hides(4))
    .then(picks(2, 1, OVEN))
    .then(hides(3))
    .then(picks(2, 2, KILN))
    .expect(answers(NoTab))
    .then(picks(1, 1, KILN))
    .expect(answers(Taken))
    .then(triesAll)

  /// The first tab is without a stream for as long as it may be. The second is hidden later, and the
  /// third is not.
  run aTabIsHiddenForLongTest = begins("a tab is hidden for long")
    .then(comes).then(comes).then(comes)
    .then(hides(1))
    .then(happens(Clock(2)))
    .then(hides(2))
    .then(picks(1, 1, KILN))
    .expect(answers(Taken))
    .then(happens(Clock(3)))
    .then(picks(1, 2, OVEN))
    .expect(answers(NoTab))
    .then(happens(Clock(4)))
    .then(picks(2, 1, KILN))
    .expect(answers(Taken))
    .then(happens(Clock(9)))
    .then(picks(2, 2, OVEN))
    .expect(answers(NoTab))
    .then(picks(3, 1, OVEN))
    .expect(answers(Taken))

  /// A page had two blocks brought into sight, and then its tab ends for being hidden too long. The
  /// new core counts its requests from 1 again, so the first of them counts, though the page names 2.
  run aPageOutlivesItsTabTest = begins("a page outlives its tab")
    .then(comesAt(KILN))
    .then(isRead(10))
    .then(draws(1))
    .then(picks(1, 1, OVEN))
    .then(isRead(20))
    .then(draws(1))
    .expect(drew(NotSaid, Block({ number: 2, block: 22 })))
    .then(hides(1))
    .then(happens(Clock(3)))
    .then(comesBack(1, OVEN, 2))
    .then(draws(2))
    .expect(drew(IsTab(2), NoBlock))
    .then(isRead(30))
    .then(draws(2))
    .expect(drew(NotSaid, Block({ number: 1, block: 32 })))
    .then(picks(2, 1, KILN))
    .expect(answers(Taken))

  // ----- Reads -----

  /// Two threads are read at once, and the others wait. The first tab ends: what waits for it is
  /// dropped, and what is being read for it holds its place until it is done, and then goes to nobody.
  run manyThreadsAreReadTest = begins("many threads are read")
    .then(comesAt(KILN))
    .then(comesAt(KILN))
    .expect(asksToRead([2]))
    .then(picks(1, 1, OVEN))
    .expect(asksToRead([]))
    .then(picks(2, 1, OVEN))
    .then(picks(2, 2, ASIDE))
    .then(triesAll)
    .then(happens(Leave(1)))
    .expect(asksToRead([]))
    .then(isRead(10))
    .expect(asksToRead([4]))
    .then(fails)
    .expect(asksToRead([5]))
    .then(draws(2))
    .then(isRead(20))
    .then(isRead(30))
    .then(draws(2))
    .expect(drew(NotSaid, Block({ number: 1, block: 32 })))
    .then(picks(2, 3, KILN))
    .expect(asksToRead([6]))
}
