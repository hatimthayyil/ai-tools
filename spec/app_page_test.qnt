/// Fixed sequences of the steps of `app_page.qnt`: what went wrong between the page and the server
/// before it had rules, and what could. After each step every property is checked, and for every move
/// that could come next too. The page is a script, so nothing repeats them on it.
///
/// `quint test spec/app_page_test.qnt --max-samples 1`
module app_page_test {
  import app_core as core from "./app_core"
  import app_tab as tab from "./app_tab"
  import app_page.* from "./app_page"

  pure val KILN = core::At(tab::KILN)
  pure val OVEN = core::At(tab::OVEN)
  pure val ASIDE = core::At(tab::ASIDE)
  pure val NOT_THERE: core::Thread = { project: "oven", name: "aside" }

  run loads(address, isShown) = begin(address, isShown).expect(everyRuleHolds)
  run does(m) = happen(m).expect(everyRuleHolds)
  run picks(a) = does(Picks(a))
  /// A thread that is being read is there: two blocks from `from`.
  run isRead(from) = does(IsRead({
    read: world.tabs.reading.fold({ number: 0, tab: 0, request: core::ForIndex({ number: 0 }) },
      (_, r) => r),
    said: core::Blocks(core::listOf(from, [2])),
  }))
  /// The page asks for a stream, gets it, and hears what it says first.
  run connects = does(Asks).then(does(Attaches)).then(does(Told))
  /// The first pick reaches the core, and the page hears so.
  run isTaken = does(Sends).then(does(Arrives)).then(does(Hears))
  /// The thread is on the page, and all is quiet.
  run rests(from) = isRead(from).then(does(Told)).expect(isQuiet(world))

  def showsList(t: core::Address): bool = match world.page.view {
    | Has(v) => match v.screen {
        | Showing(s) => t == core::At(s.thread) and core::isLoaded(s.list)
        | _ => false
      }
    | NoView => false
  }
  def showsScreen(screen: core::Screen): bool = match world.page.view {
    | Has(v) => v.screen == screen
    | NoView => false
  }

  /// The page is loaded, and the user picks a thread, one that is not there, and none.
  run aPageIsUsedTest = loads(KILN, true)
    .then(connects)
    .then(rests(10))
    .expect(showsList(KILN) and world.page.shown == 1)
    .then(picks(OVEN))
    .then(isTaken)
    .then(does(Told))
    .then(rests(20))
    .expect(showsList(OVEN) and world.page.shown == 2)
    .then(picks(core::At(NOT_THERE)))
    .then(isTaken)
    .then(does(Told))
    .expect(isQuiet(world) and showsScreen(core::NotFound(NOT_THERE)))
    .then(picks(core::Nowhere))
    .then(isTaken)
    .then(does(Told))
    .expect(isQuiet(world) and showsScreen(core::NoThread))

  /// A page is loaded behind another. It asks for nothing until it is shown.
  run aPageIsLoadedHiddenTest = loads(KILN, false)
    .expect(not(canBe(world, Asks)))
    .then(does(Shows))
    .then(connects)
    .then(rests(10))

  /// The page comes back, and the user picks another thread before the page has heard anything.
  run aQuickPickOnReturnTest = loads(KILN, true)
    .then(connects)
    .then(rests(10))
    .then(does(Hides))
    .then(does(Notices(1)))
    .then(does(Shows))
    .then(does(Asks))
    .then(picks(OVEN))
    .then(does(Sends))
    .then(does(Attaches))
    .then(does(Arrives))
    .then(does(Told))
    .then(does(Hears))
    .then(rests(20))
    .expect(showsList(OVEN) and world.page.shown == 2)

  /// The page is hidden right after a pick. The pick arrives, and the answer does not.
  run aPickAndThenHiddenTest = loads(KILN, true)
    .then(connects)
    .then(rests(10))
    .then(picks(OVEN))
    .then(does(Sends))
    .then(does(Hides))
    .then(does(Arrives))
    .then(does(Loses))
    .then(isRead(20))
    .then(does(Shows))
    .then(connects)
    .then(isTaken)
    .expect(isQuiet(world) and showsList(OVEN) and world.page.shown == 2)

  /// A pick is taken, and the answer is lost. The user picks another thread before it is sent again.
  run anAnswerIsLostTest = loads(KILN, true)
    .then(connects)
    .then(rests(10))
    .then(picks(OVEN))
    .then(does(Sends))
    .then(does(Arrives))
    .then(does(Loses))
    .then(picks(ASIDE))
    .then(isTaken)
    .expect(world.page.picked == [ASIDE])
    .then(isTaken)
    .expect(world.page.picked == [])

  /// The user goes back twice at once.
  run twoPicksAtOnceTest = loads(KILN, true)
    .then(connects)
    .then(rests(10))
    .then(picks(OVEN))
    .then(picks(ASIDE))
    .then(isTaken)
    .then(does(Told))
    .then(isTaken)
    .then(does(Told))
    .expect(world.page.address == ASIDE)

  /// The tab has had one pick, and ends while the page is hidden with another waiting. The user picks a
  /// third after the page has asked for a stream. The new tab begins at the second, and gets the third
  /// alone, as its first. An answer about the old tab comes in between.
  run theTabEndsWithPicksWaitingTest = loads(KILN, true)
    .then(connects)
    .then(rests(10))
    .then(picks(OVEN))
    .then(isTaken)
    .then(does(Told))
    .then(rests(20))
    .then(picks(KILN))
    .then(does(Sends))
    .then(does(Hides))
    .then(does(Notices(1)))
    .then(does(Forgets))
    .then(does(Arrives))
    .then(does(Shows))
    .then(does(Asks))
    .then(picks(ASIDE))
    .then(does(Attaches))
    .then(does(Told))
    .expect(world.page.picked == [ASIDE] and world.page.taken == 0)
    .then(does(Hears))
    .then(isTaken)
    .then(isRead(30))
    .then(rests(40))
    .expect(showsList(ASIDE) and world.page.shown == 1)

  /// The old tab took a pick, and the page hears so when it has a new tab. That answer does not count for
  /// the pick that waits.
  run anAnswerComesLateTest = loads(KILN, true)
    .then(connects)
    .then(rests(10))
    .then(picks(OVEN))
    .then(does(Sends))
    .then(does(Arrives))
    .then(does(Hides))
    .then(does(Notices(1)))
    .then(does(Forgets))
    .then(does(Shows))
    .then(does(Asks))
    .then(picks(ASIDE))
    .then(does(Attaches))
    .then(does(Told))
    .then(does(Hears))
    .expect(world.page.picked == [ASIDE] and world.page.taken == 0)
    .then(isTaken)
    .expect(world.page.address == ASIDE)

  /// The page asks for a stream, and that is slow. The user picks another thread, and the old tab takes
  /// the pick and then ends. The new tab begins at what the page asked with, so it is sent the pick again.
  run aPickIsTakenByATabThatEndsTest = loads(KILN, true)
    .then(connects)
    .then(rests(10))
    .then(does(Breaks))
    .then(does(Notices(1)))
    .then(does(Asks))
    .then(picks(OVEN))
    .then(isTaken)
    .expect(world.page.picked == [])
    .then(does(Forgets))
    .then(does(Attaches))
    .then(does(Told))
    .expect(world.page.picked == [OVEN] and world.page.tab == tab::IsTab(2))
    .then(isTaken)
    .then(does(Told))
    .then(isRead(20))
    .then(isRead(30))
    .then(rests(40))
    .expect(showsList(OVEN))

  /// The tab ends with a pick waiting, before the page asks for a stream. The new tab begins at that
  /// pick, and is sent nothing.
  run aNewTabBeginsAtThePickTest = loads(KILN, true)
    .then(connects)
    .then(rests(10))
    .then(does(Breaks))
    .then(does(Notices(1)))
    .then(picks(OVEN))
    .then(does(Forgets))
    .then(connects)
    .expect(world.page.picked == [])
    .then(rests(20))
    .expect(showsList(OVEN))

  /// A pick comes between the page's asking for its first stream and the new tab's first word.
  run aPickBeforeTheTabIsKnownTest = loads(KILN, true)
    .then(does(Asks))
    .then(picks(OVEN))
    .expect(not(canBe(world, Sends)))
    .then(does(Attaches))
    .then(does(Told))
    .expect(world.page.picked == [OVEN])
    .then(isTaken)
    .then(does(Told))
    .expect(world.page.address == OVEN)

  /// The connection is lost with what it said: which tab it is, so that the page gets another, and later
  /// the block to bring into sight. The first tab's thread is read for nobody.
  run whatIsSaidIsLostTest = loads(KILN, true)
    .then(does(Asks))
    .then(does(Attaches))
    .then(does(ToldInVain))
    .then(connects)
    .then(isRead(10))
    .then(does(ToldInVain))
    .then(connects)
    .expect(world.page.shown == 1 and world.page.tab == tab::IsTab(2))
    .then(isRead(20))
    .expect(isQuiet(world))
}
