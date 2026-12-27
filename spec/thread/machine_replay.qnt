// Runs of the machine for the tests of `crates/ai-core` to repeat in Rust.
//
// Each act is the machine's own. After each one the run takes a look: a step
// that changes nothing and says what the thread is then. The Rust does the
// acts, and is compared at each look.
module machine_replay {
  import turn.Id from "./turn"
  import turn.Item from "./turn"
  import turn.Turn from "./turn"
  import turn.withItem from "./turn"
  import session.Session from "./session"
  import segment.Segment from "./segment"
  import branch.view from "./branch"
  import thread.Thread from "./thread"
  import number.itemNumber from "./number"
  import number.segmentNumber from "./number"
  import number.turnNumber from "./number"
  import number.turnsOf from "./number"
  import list.asSet from "./list"
  import list.withoutPosition from "./list"
  import thread_segments.itemIdsOfSegment from "./thread_segments"
  import thread_segments.itemIdsOfThread from "./thread_segments"
  import thread_segments.openSegmentsOf from "./thread_segments"
  import sessions_and_thread.sessionById from "./sessions_and_thread"
  import branch_acts from "./branch_acts"
  import segment_acts from "./segment_acts"
  import turn_acts from "./turn_acts"
  import sidethread_acts from "./sidethread_acts"
  import machine(BRANCH_NAMES = Set("a", "b")).* from "./machine"

  // The number of each turn among some.
  type TurnNumbers = Id -> int

  // The view of a branch, and the number in it of each segment, turn and item.
  type Seen = {
    view: List[Segment],
    segmentNumbers: Id -> int,
    turnNumbers: TurnNumbers,
    itemNumbers: Id -> int,
  }

  // A session given to Open a segment, with these turns, and what the condition
  // says of it on each branch.
  type AskedToOpen = { session: Id, turns: List[Turn], holds: str -> bool }

  // What each act's condition says: of each name a branch can have, and of each
  // id given so far, whether or not a segment or an item has it.
  //
  // Three acts are asked about less. Open a segment: the sessions that are
  // there, and a new one. Start a sidethread: each sender, and one of those
  // sessions. Add a link, in this order: the sidethreads and an id that none
  // has, each item inside, and one item outside.
  //
  // Both acts that take a session also ask about its harness and its name, and
  // Start a sidethread whether it has turns. The Rust is not given these, so
  // here they are as they should be: a harness and a name of its own, and for a
  // sidethread no turns.
  type Conditions = {
    startBranch: str -> bool,
    openSegment: Set[AskedToOpen],
    foldBranch: str -> bool,
    landBranch: str -> bool,
    deleteBranch: str -> bool,
    restoreBranch: (str, str) -> bool,
    addTurn: Id -> bool,
    addItem: Id -> bool,
    startSidethread: (Id, Id) -> bool,
    addLink: (Id, Id, Id) -> bool,
  }

  // An act with all that it is given, or a look. Of a session, Open a segment
  // gives the id and all its turns. New thread also gives the name of the
  // sequence that it begins, for the message when the Rust fails in it.
  type Action =
    | NewThread({ id: Id, sequence: str })
    | StartBranch({ name: str, id: Id })
    | OpenSegment({ name: str, session: Id, turns: List[Turn], segment: Id,
        turn: Id, first: Item })
    | AddTurn({ segment: Id, turn: Id, first: Item })
    | AddItem({ segment: Id, added: Item })
    | FoldBranch({ name: str })
    | LandBranch({ name: str })
    | DeleteBranch({ name: str })
    | RestoreBranch({ had: str, name: str })
    | StartSidethread({ sender: Id, session: Id, sidethread: Id, segment: Id,
        turn: Id, first: Item })
    | AddLink({ sidethread: Id, inside: Id, outside: Id })
    | Look({ thread: Thread, seen: str -> Seen,
        sidethreads: Id -> TurnNumbers, conditions: Conditions })

  // Quint Connect reads each step from this variable.
  var lastAction: Action

  // The acts. The machine picks the ids, and each act here says which.

  action makesThread(sequence: str): bool = all {
    init,
    lastAction' = NewThread({ id: 0, sequence: sequence }),
  }

  action starts(name: str): bool = all {
    startBranch(name),
    lastAction' = StartBranch({ name: name, id: nextId }),
  }

  action opens(name: str, session: Session): bool = {
    val free = firstIdAfter(session)
    all {
      openSegmentWith(name, session),
      lastAction' = OpenSegment({ name: name, session: session.id,
        turns: session.turns, segment: free, turn: free + 1,
        first: newItem(free + 2) }),
    }
  }

  action addsTurn(segmentId: Id): bool = all {
    addTurn(segmentId),
    lastAction' = AddTurn({ segment: segmentId, turn: nextId,
      first: newItem(nextId + 1) }),
  }

  action addsItem(segmentId: Id): bool = all {
    addItem(segmentId),
    lastAction' = AddItem({ segment: segmentId, added: newItem(nextId) }),
  }

  action folds(name: str): bool = all {
    foldBranch(name),
    lastAction' = FoldBranch({ name: name }),
  }

  action lands(name: str): bool = all {
    landBranch(name),
    lastAction' = LandBranch({ name: name }),
  }

  action deletes(name: str): bool = all {
    deleteBranch(name),
    lastAction' = DeleteBranch({ name: name }),
  }

  action restores(oldName: str, newName: str): bool = all {
    restoreBranch(oldName, newName),
    lastAction' = RestoreBranch({ had: oldName, name: newName }),
  }

  action startsSidethread(senderId: Id, session: Session): bool = {
    val free = firstIdAfter(session)
    all {
      startSidethreadWith(senderId, session),
      lastAction' = StartSidethread({ sender: senderId, session: session.id,
        sidethread: free, segment: free + 1, turn: free + 2,
        first: newItem(free + 3) }),
    }
  }

  action addsLink(sidethreadId: Id, insideId: Id, outsideId: Id): bool = all {
    addLink(sidethreadId, insideId, outsideId),
    lastAction' = AddLink({ sidethread: sidethreadId, inside: insideId,
      outside: outsideId }),
  }

  // The look.

  pure def itemNumbersOf(turns: List[Turn]): Id -> int =
    asSet(turns).map(turn => asSet(turn.items).map(given =>
      (given.id, itemNumber(turn, given.id)))).flatten().setToMap()

  pure def turnNumbersIn(segments: List[Segment]): TurnNumbers =
    asSet(turnsOf(segments)).map(turn => turn.id)
      .mapBy(id => turnNumber(segments, id))

  pure def seenIn(segments: List[Segment]): Seen = {
    view: segments,
    segmentNumbers: asSet(segments).map(segment => segment.id)
      .mapBy(id => segmentNumber(segments, id)),
    turnNumbers: turnNumbersIn(segments),
    itemNumbers: itemNumbersOf(turnsOf(segments)),
  }

  val ids: Set[Id] = 0.to(nextId - 1)

  val sidethreadIds: Set[Id] =
    thread.sidethreads.map(sidethread => sidethread.id)

  // The sessions that are there, and a new one, which has a name that none has.
  val sessionsAndANewOne: Set[Session] =
    sessions.union(Set(newSession("claude", "new", 0)))

  // The same, and each one that is there twice more: with an item added to its
  // last turn, and without that turn. Neither goes on from the known session.
  val sessionsToOpenWith: Set[Session] = Set(
    sessionsAndANewOne,
    sessions.map(session =>
      { ...session, turns: session.turns.withItem(newItem(nextId)) }),
    sessions.map(session =>
      { ...session,
        turns: session.turns.withoutPosition(session.turns.length() - 1) }),
  ).flatten()

  def conditionsWith(session: Session, outsideId: Id): Conditions = {
    startBranch: BRANCH_NAMES.mapBy(name =>
      branch_acts::canStartBranch(thread, name)),
    openSegment: sessionsToOpenWith.map(given => {
      session: given.id,
      turns: given.turns,
      holds: BRANCH_NAMES.mapBy(name =>
        segment_acts::canOpenSegment(sessionsAndThread, name, given)),
    }),
    foldBranch: BRANCH_NAMES.mapBy(name =>
      branch_acts::canFoldBranch(thread, name)),
    landBranch: BRANCH_NAMES.mapBy(name =>
      branch_acts::canLandBranch(thread, name)),
    deleteBranch: BRANCH_NAMES.mapBy(name =>
      branch_acts::canDeleteBranch(thread, name)),
    restoreBranch: tuples(BRANCH_NAMES, BRANCH_NAMES).mapBy(((had, name)) =>
      branch_acts::canRestoreBranch(thread, had, name)),
    addTurn: ids.mapBy(id => turn_acts::canAddTurn(thread, id)),
    addItem: ids.mapBy(id => turn_acts::canAddItem(thread, id)),
    startSidethread: tuples(ids, Set({ ...session, turns: List() }))
      .map(((senderId, given)) => ((senderId, given.id),
        sidethread_acts::canStartSidethread(sessionsAndThread, senderId,
          given)))
      .setToMap(),
    addLink: tuples(sidethreadIds.union(Set(nextId)), ids, Set(outsideId))
      .mapBy(((sidethread, inside, outside)) =>
        sidethread_acts::canAddLink(thread, sidethread, inside, outside)),
  }

  // To ask about every two items would take too long. Each look picks one item
  // for the one outside, and asks about it with each item inside. It is an item
  // of the thread, or one that is nowhere. In the same way each look picks one
  // session, and asks about it with each sender.
  action looks: bool = {
    nondet session = sessionsAndANewOne.oneOf()
    nondet outsideId = itemIdsOfThread(thread).union(Set(nextId)).oneOf()
    all {
      sessions' = sessions,
      thread' = thread,
      nextId' = nextId,
      lastAction' = Look({
        thread: thread,
        seen: thread.branches.keys().mapBy(name =>
          seenIn(view(thread.trunk, thread.branches.get(name)))),
        sidethreads: thread.sidethreads.map(sidethread =>
          (sidethread.id, turnNumbersIn(List(sidethread.segment)))).setToMap(),
        conditions: conditionsWith(session, outsideId),
      }),
    }
  }

  // The sequence of `aFoldChangesTheNumbersTest` in `number_test.qnt`. Then
  // branch a lands too, after branch b. Random runs seldom land two branches.
  run aFoldChangesTheNumbersTest =
    makesThread("aFoldChangesTheNumbersTest").then(looks)
      .then(starts("a")).then(looks)
      .then(starts("b")).then(looks)
      .then(opens("a", nextSession)).then(looks)
      .then(addsTurn(4)).then(looks)
      .then(addsItem(4)).then(looks)
      .then(opens("b", nextSession)).then(looks)
      .then(folds("b")).then(looks)
      .then(lands("b")).then(looks)
      .then(folds("a")).then(looks)
      .then(lands("a")).then(looks)

  // The sequence of `aBranchIsRestoredAsItWasTest` in `branch_acts_test.qnt`. A
  // branch that is behind the tip is deleted, and restored. Random runs do that
  // seldom.
  run aBranchIsRestoredAsItWasTest =
    makesThread("aBranchIsRestoredAsItWasTest").then(looks)
      .then(starts("a")).then(looks)
      .then(starts("b")).then(looks)
      .then(opens("b", nextSession)).then(looks)
      .then(opens("a", nextSession)).then(looks)
      .then(folds("a")).then(looks)
      .then(lands("a")).then(looks)
      .then(deletes("b")).then(looks)
      .then(restores("b", "b")).then(looks)

  // The oldest of three deleted branches is restored, and the other two keep
  // their order. Random runs do that seldom too.
  run theOtherDeletedBranchesKeepTheirOrderTest =
    makesThread("theOtherDeletedBranchesKeepTheirOrderTest").then(looks)
      .then(starts("a")).then(looks)
      .then(deletes("a")).then(looks)
      .then(starts("b")).then(looks)
      .then(deletes("b")).then(looks)
      .then(starts("b")).then(looks)
      .then(deletes("b")).then(looks)
      .then(restores("a", "a")).then(looks)

  // The sequence of `aSessionComesInWholeTest` in `segment_acts_test.qnt`. A
  // session comes in with two turns from before, and goes on after a fold.
  run aSessionComesInWholeTest =
    makesThread("aSessionComesInWholeTest").then(looks)
      .then(starts("a")).then(looks)
      .then(opens("a", newSession("claude", "one", 2))).then(looks)
      .then(folds("a")).then(looks)
      .then(opens("a", sessions.sessionById(2))).then(looks)

  // The sequence of `waitingTurnsComeInAfterARestoreTest` in the same file. A
  // session goes on with two turns that waited while its branch was deleted.
  run waitingTurnsComeInAfterARestoreTest =
    makesThread("waitingTurnsComeInAfterARestoreTest").then(looks)
      .then(starts("a")).then(looks)
      .then(opens("a", nextSession)).then(looks)
      .then(deletes("a")).then(looks)
      .then(restores("a", "a")).then(looks)
      .then(opens("a", sessions.sessionById(2).withWaitingTurns(2)))
      .then(looks)

  // The places where `refusal_test.qnt` refuses session 3 a segment, one after
  // another: after the fold on branch b, after the newer session on both, and
  // after the land on both. The looks ask about it.
  run aSessionStaysInOnePlaceTest =
    makesThread("aSessionStaysInOnePlaceTest").then(looks)
      .then(starts("a")).then(looks)
      .then(starts("b")).then(looks)
      .then(opens("a", nextSession)).then(looks)
      .then(folds("a")).then(looks)
      .then(opens("a", nextSession)).then(looks)
      .then(folds("a")).then(looks)
      .then(lands("a")).then(looks)

  // The sequence of `anItemOnTheTrunkIsLinkedTest` in
  // `sidethread_acts_test.qnt`. Random runs do that seldom.
  run anItemOnTheTrunkIsLinkedTest =
    makesThread("anItemOnTheTrunkIsLinkedTest").then(looks)
      .then(starts("a")).then(looks)
      .then(opens("a", nextSession)).then(looks)
      .then(startsSidethread(5, nextSession)).then(looks)
      .then(folds("a")).then(looks)
      .then(lands("a")).then(looks)
      .then(addsItem(8)).then(looks)
      .then(addsLink(7, 11, 5)).then(looks)

  // Any sequence of the acts. A look is a step too, so 20 acts are 40 steps.
  // A session, new or not, comes with no turns that are in no segment, or with
  // two.
  action anyAct: bool = {
    nondet name = BRANCH_NAMES.oneOf()
    nondet turnCount = Set(0, 2).oneOf()
    nondet harness = HARNESSES.oneOf()
    nondet sessionName = asSet(SESSION_NAMES).oneOf()
    any {
      starts(name),
      opens(name, newSession(harness, sessionName, turnCount)),
      {
        nondet session = sessions.oneOf()
        opens(name, session.withWaitingTurns(turnCount))
      },
      { nondet open = openSegmentsOf(thread).oneOf() addsTurn(open.id) },
      { nondet open = openSegmentsOf(thread).oneOf() addsItem(open.id) },
      folds(name),
      lands(name),
      deletes(name),
      { nondet oldName = BRANCH_NAMES.oneOf() restores(oldName, name) },
      {
        nondet open = openSegmentsOf(thread).oneOf()
        nondet senderId = itemIdsOfSegment(open).oneOf()
        startsSidethread(senderId, newSession(harness, sessionName, 0))
      },
      {
        nondet sidethread = thread.sidethreads.oneOf()
        nondet insideId = itemIdsOfSegment(sidethread.segment).oneOf()
        nondet outsideId = itemIdsOfThread(thread).oneOf()
        addsLink(sidethread.id, insideId, outsideId)
      },
    }
  }

  action anyRun: bool = makesThread("a random sequence")

  action anyStep: bool = match lastAction {
    | Look(_) => anyAct
    | _ => looks
  }
}
