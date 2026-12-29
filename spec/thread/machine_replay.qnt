// Runs of the machine for the tests of `crates/ai-core` to repeat in Rust.
//
// Each operation is the machine's own. After each one the run takes a look: a
// step that changes nothing and says what is there then, and which operations
// are possible. The Rust does the operations, and is compared at each look.
module machine_replay {
  import turn.Id from "./turn"
  import turn.Turn from "./turn"
  import session.Harness from "./session"
  import session.Session from "./session"
  import branch.Name from "./branch"
  import branch.view from "./branch"
  import thread.Thread from "./thread"
  import number.ownTurnsOf from "./number"
  import number.turnsOnTrunk from "./number"
  import address.Address from "./address"
  import address.addressInSidethread from "./address"
  import address.addressOfBranch from "./address"
  import address.addressOfItem from "./address"
  import address.addressOfSidethread from "./address"
  import address.addressOnBranch from "./address"
  import address.addressOnTrunk from "./address"
  import list.asSet from "./list"
  import rule_helpers.idsInOrder from "./rule_helpers"
  import rule_helpers.idsOf from "./rule_helpers"
  import thread_segments.branchesOf from "./thread_segments"
  import harness_operations from "./harness_operations"
  import branch_operations from "./branch_operations"
  import segment_operations from "./segment_operations"
  import sidethread_operations from "./sidethread_operations"
  // The two sizes are for the machine's own `step`, which is not used here.
  import machine(MOST_BRANCHES = 0, MOST_SESSIONS = 0).* from "./machine"

  // What each operation can be given so that its condition holds. Start has no
  // condition.
  //
  // An operation that is given one thing is asked about with every id given so
  // far, whatever has it, and with the next one, which nothing has. An
  // operation that is given several is asked about with the ids of such things,
  // in the thread or not, and with the next one.
  type Possible = {
    beginSession: Set[(Harness, str)],
    beginTurn: Set[Id],
    addItem: Set[Id],
    endTurn: Set[Id],
    renameBranch: Set[Id],
    // The branch, and the session.
    openSegment: Set[(Id, Id)],
    sync: Set[Id],
    foldBranch: Set[Id],
    landBranch: Set[Id],
    deleteBranch: Set[Id],
    restoreBranch: Set[Id],
    // The session, and the sender.
    startSidethread: Set[(Id, Id)],
    // The sidethread, the item inside and the item outside.
    addLink: Set[(Id, Id, Id)],
  }

  // An operation with what it is given, or a look. The ids that an operation
  // gives to new things are not told: they are the next ones, in the order that
  // the machine says. New thread has the name of the sequence that it begins,
  // for the message when the Rust fails in it.
  type Action =
    | NewThread({ sequence: str })
    | BeginSession({ harness: Harness, key: str })
    | BeginTurn({ session: Id })
    | AddItem({ session: Id })
    | EndTurn({ session: Id })
    | StartBranch({ name: Name })
    | RenameBranch({ branch: Id, name: Name })
    | OpenSegment({ branch: Id, session: Id })
    | Sync({ segment: Id })
    | FoldBranch({ branch: Id })
    | LandBranch({ branch: Id })
    | DeleteBranch({ branch: Id })
    | RestoreBranch({ branch: Id })
    | StartSidethread({ session: Id, sender: Id })
    | AddLink({ sidethread: Id, inside: Id, outside: Id })
    // Free is the next id, which nothing has yet. The view of each branch and
    // deleted branch is told by the ids of its
    // segments. The addresses are those of the branches, deleted or not, of the
    // sidethreads, and of all their turns and items, each with the id of its
    // thing. What has landed has two.
    | Look({ sessions: Set[Session], thread: Thread, free: Id,
        views: Id -> List[Id], addresses: Set[(Id, Address)],
        possible: Possible })

  // Quint Connect reads each step from this variable.
  var lastAction: Action

  action operates(operation: Action): bool = all {
    match operation {
      | NewThread(_) => init
      | BeginSession(its) => beginSession(its.harness, its.key)
      | BeginTurn(its) => beginTurn(its.session)
      | AddItem(its) => addItem(its.session)
      | EndTurn(its) => endTurn(its.session)
      | StartBranch(its) => startBranch(its.name)
      | RenameBranch(its) => renameBranch(its.branch, its.name)
      | OpenSegment(its) => openSegment(its.branch, its.session)
      | Sync(its) => sync(its.segment)
      | FoldBranch(its) => foldBranch(its.branch)
      | LandBranch(its) => landBranch(its.branch)
      | DeleteBranch(its) => deleteBranch(its.branch)
      | RestoreBranch(its) => restoreBranch(its.branch)
      | StartSidethread(its) => startSidethread(its.session, its.sender)
      | AddLink(its) => addLink(its.sidethread, its.inside, its.outside)
      | Look(_) => all {
          sessions' = sessions,
          thread' = thread,
          nextId' = nextId,
        }
    },
    lastAction' = operation,
  }

  // The look.

  val ids: Set[Id] = 0.to(nextId)

  // The ids of the branches, deleted or not, of the sessions, of the
  // sidethreads and of the items. With each is the next id, which nothing has.
  val askedBranches: Set[Id] = branchIds.union(Set(nextId))
  val askedSessions: Set[Id] = idsOf(sessions).union(Set(nextId))
  val askedSidethreads: Set[Id] = idsOf(thread.sidethreads).union(Set(nextId))
  val askedItems: Set[Id] = saidIds.union(Set(nextId))

  val possible: Possible = {
    beginSession: tuples(HARNESSES, KEYS).filter(((harness, key)) =>
      harness_operations::canBeginSession(sessions, harness, key)),
    beginTurn: ids.filter(id => harness_operations::canBeginTurn(sessions, id)),
    addItem: ids.filter(id => harness_operations::canAddItem(sessions, id)),
    endTurn: ids.filter(id => harness_operations::canEndTurn(sessions, id)),
    renameBranch: ids.filter(id =>
      branch_operations::canRenameBranch(thread, id)),
    openSegment: tuples(askedBranches, askedSessions)
      .filter(((branchId, sessionId)) =>
        segment_operations::canOpenSegment(sessions, thread, branchId,
          sessionId)),
    sync: ids.filter(id => segment_operations::canSync(thread, id)),
    foldBranch: ids.filter(id =>
      branch_operations::canFoldBranch(sessions, thread, id)),
    landBranch: ids.filter(id =>
      branch_operations::canLandBranch(sessions, thread, id)),
    deleteBranch: ids.filter(id =>
      branch_operations::canDeleteBranch(sessions, thread, id)),
    restoreBranch: ids.filter(id =>
      branch_operations::canRestoreBranch(thread, id)),
    startSidethread: tuples(askedSessions, askedItems)
      .filter(((sessionId, senderId)) =>
        sidethread_operations::canStartSidethread(sessions, thread, sessionId,
          senderId)),
    addLink: tuples(askedSidethreads, askedItems, askedItems)
      .filter(((sidethreadId, insideId, outsideId)) =>
        sidethread_operations::canAddLink(thread, sidethreadId, insideId,
          outsideId)),
  }

  // The addresses of some turns and of their items, with the ids.
  pure def addressesOf(turns: List[Turn],
      addressOfTurn: Id => Address): Set[(Id, Address)] =
    asSet(turns).map(turn => {
      pure val address = addressOfTurn(turn.id)
      asSet(turn.items)
        .map(held => (held.id, addressOfItem(address, turn, held.id)))
        .union(Set((turn.id, address)))
    }).flatten()

  val addresses: Set[(Id, Address)] = Set(
    addressesOf(turnsOnTrunk(thread.trunk), id =>
      addressOnTrunk(thread.trunk, id)),
    branchesOf(thread).map(branch => (branch.id, addressOfBranch(branch))),
    branchesOf(thread).map(branch =>
      addressesOf(ownTurnsOf(thread.trunk, branch), id =>
        addressOnBranch(thread.trunk, branch, id))).flatten(),
    thread.sidethreads.map(sidethread =>
      (sidethread.id, addressOfSidethread(sidethread))),
    thread.sidethreads.map(sidethread =>
      addressesOf(sidethread.segment.turns, id =>
        addressInSidethread(sidethread, id))).flatten(),
  ).flatten()

  action looks: bool = operates(Look({
    sessions: sessions,
    thread: thread,
    free: nextId,
    views: branchesOf(thread).map(branch =>
      (branch.id, idsInOrder(view(thread.trunk, branch)))).setToMap(),
    addresses: addresses,
    possible: possible,
  }))

  // Known sequences: the ones that a random run seldom comes to, and operations
  // that change nothing. At each look every other operation is asked about too,
  // so a sequence stands for more than its name says. Most follow a path of the
  // test files, or several, one after the other.
  //
  // Ids are given in order, so each is known. The ones that an operation gives
  // are beside it.

  run begins(sequence: str): bool =
    operates(NewThread({ sequence: sequence })).then(looks)

  // An operation, and a look at what it did.
  run does(operation: Action): bool = operates(operation).then(looks)

  // Sessions one and two, and branches b0 and b1. The next id is 5.
  pure val one = 1
  pure val two = 2
  pure val b0 = 3
  pure val b1 = 4

  run twoOnTwoBranches(sequence: str): bool =
    begins(sequence)
      .then(does(BeginSession({ harness: "claude", key: "one" })))
      .then(does(BeginSession({ harness: "claude", key: "two" })))
      .then(does(StartBranch({ name: "first" })))
      .then(does(StartBranch({ name: "second" })))

  // Session one folds, and goes on twice. A session of another harness comes
  // next, folds and goes on. The branch lands, is deleted and restored, and
  // takes session two.
  run aSessionLandsInSeveralSegmentsTest =
    twoOnTwoBranches("aSessionLandsInSeveralSegmentsTest")
      .then(does(OpenSegment({ branch: b0, session: one }))) // 5
      .then(does(BeginTurn({ session: one }))) // 6, 7
      .then(does(Sync({ segment: 5 })))
      .then(does(EndTurn({ session: one })))
      .then(does(Sync({ segment: 5 })))
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(BeginTurn({ session: one }))) // 8, 9
      .then(does(EndTurn({ session: one })))
      .then(does(OpenSegment({ branch: b0, session: one }))) // 10
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(BeginTurn({ session: one }))) // 11, 12
      .then(does(EndTurn({ session: one })))
      .then(does(OpenSegment({ branch: b0, session: one }))) // 13
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(BeginSession({ harness: "codex", key: "one" }))) // 14
      .then(does(BeginTurn({ session: 14 }))) // 15, 16
      .then(does(EndTurn({ session: 14 })))
      .then(does(OpenSegment({ branch: b0, session: 14 }))) // 17
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(BeginTurn({ session: 14 }))) // 18, 19
      .then(does(EndTurn({ session: 14 })))
      .then(does(OpenSegment({ branch: b0, session: 14 }))) // 20
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(LandBranch({ branch: b0 })))
      .then(does(DeleteBranch({ branch: b0 })))
      .then(does(RestoreBranch({ branch: b0 })))
      .then(does(BeginTurn({ session: two }))) // 21, 22
      .then(does(OpenSegment({ branch: b0, session: two }))) // 23

  // Session one has said five turns, the last one open, when a branch takes it.
  // One operation copies them all.
  run aSessionOpensWithFiveTurnsTest =
    twoOnTwoBranches("aSessionOpensWithFiveTurnsTest")
      .then(does(BeginTurn({ session: one }))) // 5, 6
      .then(does(EndTurn({ session: one })))
      .then(does(BeginTurn({ session: one }))) // 7, 8
      .then(does(EndTurn({ session: one })))
      .then(does(BeginTurn({ session: one }))) // 9, 10
      .then(does(EndTurn({ session: one })))
      .then(does(BeginTurn({ session: one }))) // 11, 12
      .then(does(EndTurn({ session: one })))
      .then(does(BeginTurn({ session: one }))) // 13, 14
      .then(does(OpenSegment({ branch: b0, session: one }))) // 15

  // The older session says turn 9 while the newer one is silent. Turn 9 stays
  // in no segment, and the branch lands.
  run aNewerSessionTakesTheBranchTest =
    twoOnTwoBranches("aNewerSessionTakesTheBranchTest")
      .then(does(OpenSegment({ branch: b0, session: one }))) // 5
      .then(does(BeginTurn({ session: one }))) // 6, 7
      .then(does(EndTurn({ session: one })))
      .then(does(Sync({ segment: 5 })))
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(OpenSegment({ branch: b0, session: two }))) // 8
      .then(does(BeginTurn({ session: one }))) // 9, 10
      .then(does(EndTurn({ session: one })))
      .then(does(BeginTurn({ session: two }))) // 11, 12
      .then(does(EndTurn({ session: two })))
      .then(does(Sync({ segment: 8 })))
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(LandBranch({ branch: b0 })))

  // The newer session is folded away silent, and the older goes on. Then the
  // newer one speaks, and is a subagent's.
  run aSilentNewerSessionIsFoldedAwayTest =
    twoOnTwoBranches("aSilentNewerSessionIsFoldedAwayTest")
      .then(does(OpenSegment({ branch: b0, session: one }))) // 5
      .then(does(BeginTurn({ session: one }))) // 6, 7
      .then(does(EndTurn({ session: one })))
      .then(does(Sync({ segment: 5 })))
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(OpenSegment({ branch: b0, session: two }))) // 8
      .then(does(BeginTurn({ session: one }))) // 9, 10
      .then(does(EndTurn({ session: one })))
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(OpenSegment({ branch: b0, session: one }))) // 11
      .then(does(BeginTurn({ session: two }))) // 12, 13
      .then(does(StartSidethread({ session: two, sender: 10 }))) // 14, 15

  // The delete waits for the end of turn 6 and for a sync. Turns 9 and 11 are
  // said while the branch is deleted, and come in after the restore.
  run aBranchIsDeletedInTheMiddleOfATurnTest =
    twoOnTwoBranches("aBranchIsDeletedInTheMiddleOfATurnTest")
      .then(does(OpenSegment({ branch: b0, session: one }))) // 5
      .then(does(BeginTurn({ session: one }))) // 6, 7
      .then(does(Sync({ segment: 5 })))
      .then(does(AddItem({ session: one }))) // 8
      .then(does(EndTurn({ session: one })))
      .then(does(Sync({ segment: 5 })))
      .then(does(DeleteBranch({ branch: b0 })))
      .then(does(BeginTurn({ session: one }))) // 9, 10
      .then(does(EndTurn({ session: one })))
      .then(does(BeginTurn({ session: one }))) // 11, 12
      .then(does(RestoreBranch({ branch: b0 })))
      .then(does(OpenSegment({ branch: b0, session: one }))) // 13

  // A fold and a land of an empty stack, a sync with nothing to take in, a
  // rename to the same name, and folds with nothing open: one that takes away a
  // segment that stayed empty, and one with turn 9 outside.
  run anOperationMayChangeNothingTest =
    twoOnTwoBranches("anOperationMayChangeNothingTest")
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(LandBranch({ branch: b0 })))
      .then(does(OpenSegment({ branch: b0, session: one }))) // 5
      .then(does(Sync({ segment: 5 })))
      .then(does(BeginTurn({ session: one }))) // 6, 7
      .then(does(Sync({ segment: 5 })))
      .then(does(Sync({ segment: 5 })))
      .then(does(RenameBranch({ branch: b0, name: "first" })))
      .then(does(EndTurn({ session: one })))
      .then(does(Sync({ segment: 5 })))
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(OpenSegment({ branch: b0, session: one }))) // 8
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(BeginTurn({ session: one }))) // 9, 10
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(DeleteBranch({ branch: b0 })))
      .then(does(RestoreBranch({ branch: b0 })))
      .then(does(OpenSegment({ branch: b0, session: one }))) // 11

  // Branch b1 is behind the tip when it is renamed, and when one sync takes in
  // two turns, the second one open. It folds, and lands after branch b0. Both
  // land again. The turns keep their numbers, and get new ones on the trunk.
  // Branch b1 is deleted and restored behind the tip, and a third branch starts
  // from it.
  run twoBranchesLandInTurnTest =
    twoOnTwoBranches("twoBranchesLandInTurnTest")
      .then(does(BeginTurn({ session: one }))) // 5, 6
      .then(does(EndTurn({ session: one })))
      .then(does(BeginTurn({ session: two }))) // 7, 8
      .then(does(EndTurn({ session: two })))
      .then(does(OpenSegment({ branch: b1, session: one }))) // 9
      .then(does(OpenSegment({ branch: b0, session: two }))) // 10
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(LandBranch({ branch: b0 })))
      .then(does(RenameBranch({ branch: b1, name: "behind" })))
      .then(does(BeginTurn({ session: one }))) // 11, 12
      .then(does(AddItem({ session: one }))) // 13
      .then(does(EndTurn({ session: one })))
      .then(does(BeginTurn({ session: one }))) // 14, 15
      .then(does(AddItem({ session: one }))) // 16
      .then(does(Sync({ segment: 9 })))
      .then(does(EndTurn({ session: one })))
      .then(does(Sync({ segment: 9 })))
      .then(does(FoldBranch({ branch: b1 })))
      .then(does(LandBranch({ branch: b1 })))
      .then(does(BeginSession({ harness: "codex", key: "one" }))) // 17
      .then(does(BeginTurn({ session: 17 }))) // 18, 19
      .then(does(EndTurn({ session: 17 })))
      .then(does(OpenSegment({ branch: b1, session: 17 }))) // 20
      .then(does(FoldBranch({ branch: b1 })))
      .then(does(LandBranch({ branch: b1 })))
      .then(does(BeginSession({ harness: "codex", key: "two" }))) // 21
      .then(does(BeginTurn({ session: 21 }))) // 22, 23
      .then(does(EndTurn({ session: 21 })))
      .then(does(OpenSegment({ branch: b0, session: 21 }))) // 24
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(LandBranch({ branch: b0 })))
      .then(does(DeleteBranch({ branch: b1 })))
      .then(does(RestoreBranch({ branch: b1 })))
      .then(does(StartBranch({ name: "third" }))) // 25

  // Of three deleted branches the one in the middle is restored, beside one
  // that has its name. Then the first of three is restored. A new branch is
  // counted after all of them.
  run deletedBranchesKeepTheirOrderTest =
    begins("deletedBranchesKeepTheirOrderTest")
      .then(does(StartBranch({ name: "first" }))) // 1
      .then(does(StartBranch({ name: "second" }))) // 2
      .then(does(StartBranch({ name: "" }))) // 3
      .then(does(StartBranch({ name: "last" }))) // 4
      .then(does(DeleteBranch({ branch: 3 })))
      .then(does(DeleteBranch({ branch: 1 })))
      .then(does(DeleteBranch({ branch: 2 })))
      .then(does(RenameBranch({ branch: 4, name: "first" })))
      .then(does(RestoreBranch({ branch: 1 })))
      .then(does(RenameBranch({ branch: 1, name: "" })))
      .then(does(DeleteBranch({ branch: 4 })))
      .then(does(RestoreBranch({ branch: 3 })))
      .then(does(StartBranch({ name: "first" }))) // 5

  // Session two is a subagent's, sent by item 7. Its report, item 12, is linked
  // to item 14, which came after the fold. It sent a subagent of another
  // harness itself. Item 9 is linked to item 14 again when that is on the
  // trunk. Then session two says turn 21.
  run aSubagentWorksWhileItsSendersBranchFoldsTest =
    twoOnTwoBranches("aSubagentWorksWhileItsSendersBranchFoldsTest")
      .then(does(OpenSegment({ branch: b0, session: one }))) // 5
      .then(does(BeginTurn({ session: one }))) // 6, 7
      .then(does(BeginTurn({ session: two }))) // 8, 9
      .then(does(EndTurn({ session: one })))
      .then(does(Sync({ segment: 5 })))
      .then(does(StartSidethread({ session: two, sender: 7 }))) // 10, 11
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(AddItem({ session: two }))) // 12
      .then(does(EndTurn({ session: two })))
      .then(does(Sync({ segment: 11 })))
      .then(does(BeginTurn({ session: one }))) // 13, 14
      .then(does(OpenSegment({ branch: b0, session: one }))) // 15
      .then(does(AddLink({ sidethread: 10, inside: 12, outside: 14 })))
      .then(does(BeginSession({ harness: "codex", key: "one" }))) // 16
      .then(does(BeginTurn({ session: 16 }))) // 17, 18
      .then(does(StartSidethread({ session: 16, sender: 9 }))) // 19, 20
      .then(does(AddLink({ sidethread: 19, inside: 18, outside: 12 })))
      .then(does(EndTurn({ session: one })))
      .then(does(Sync({ segment: 15 })))
      .then(does(FoldBranch({ branch: b0 })))
      .then(does(LandBranch({ branch: b0 })))
      .then(does(AddLink({ sidethread: 10, inside: 9, outside: 14 })))
      .then(does(BeginTurn({ session: two }))) // 21, 22
      .then(does(Sync({ segment: 11 })))

  // The thread learns of the subagent when its sender's branch is deleted, and
  // items in that branch are linked.
  run aSidethreadStartsFromADeletedBranchTest =
    twoOnTwoBranches("aSidethreadStartsFromADeletedBranchTest")
      .then(does(OpenSegment({ branch: b0, session: one }))) // 5
      .then(does(BeginTurn({ session: one }))) // 6, 7
      .then(does(AddItem({ session: one }))) // 8
      .then(does(BeginTurn({ session: two }))) // 9, 10
      .then(does(AddItem({ session: two }))) // 11
      .then(does(EndTurn({ session: one })))
      .then(does(Sync({ segment: 5 })))
      .then(does(DeleteBranch({ branch: b0 })))
      .then(does(StartSidethread({ session: two, sender: 7 }))) // 12, 13
      .then(does(AddLink({ sidethread: 12, inside: 10, outside: 8 })))

  // Any sequence of the operations. A look is a step too, so 50 operations are
  // 100 steps.

  action anyRun: bool = operates(NewThread({ sequence: "a random sequence" }))

  action anyStep: bool = match lastAction {
    | Look(look) => anyOperation(look.possible)
    | _ => looks
  }

  // Any one operation that is possible. The operations are in the groups of the
  // machine's `step`, but the last two groups share one place, and a fold, a
  // land and a sync that would change nothing are passed over. So more of the
  // runs come to a land.
  action anyOperation(can: Possible): bool = any {
    harnessOperations(can),
    copyOperations(can),
    settleOperations(can),
    any { branchOperations(can), sidethreadOperations(can) },
  }

  action harnessOperations(can: Possible): bool = any {
    all {
      sessions.size() < 3,
      {
        nondet its = can.beginSession.oneOf()
        operates(BeginSession({ harness: its._1, key: its._2 }))
      },
    },
    { nondet id = can.beginTurn.oneOf() operates(BeginTurn({ session: id })) },
    { nondet id = can.addItem.oneOf() operates(AddItem({ session: id })) },
    { nondet id = can.endTurn.oneOf() operates(EndTurn({ session: id })) },
  }

  action copyOperations(can: Possible): bool = any {
    {
      nondet its = can.openSegment.oneOf()
      operates(OpenSegment({ branch: its._1, session: its._2 }))
    },
    {
      nondet id = can.sync
        .filter(id => segment_operations::sync(sessions, thread, id) != thread)
        .oneOf()
      operates(Sync({ segment: id }))
    },
  }

  action settleOperations(can: Possible): bool = any {
    {
      nondet id = can.foldBranch
        .filter(id => branch_operations::foldBranch(thread, id) != thread)
        .oneOf()
      operates(FoldBranch({ branch: id }))
    },
    {
      nondet id = can.landBranch
        .filter(id => branch_operations::landBranch(thread, id) != thread)
        .oneOf()
      operates(LandBranch({ branch: id }))
    },
  }

  action branchOperations(can: Possible): bool = any {
    all {
      branchesOf(thread).size() < 2,
      { nondet name = NAMES.oneOf() operates(StartBranch({ name: name })) },
    },
    {
      nondet id = can.renameBranch.oneOf()
      nondet name = NAMES.oneOf()
      operates(RenameBranch({ branch: id, name: name }))
    },
    {
      nondet id = can.deleteBranch.oneOf()
      operates(DeleteBranch({ branch: id }))
    },
    {
      nondet id = can.restoreBranch.oneOf()
      operates(RestoreBranch({ branch: id }))
    },
  }

  action sidethreadOperations(can: Possible): bool = any {
    {
      nondet its = can.startSidethread.oneOf()
      operates(StartSidethread({ session: its._1, sender: its._2 }))
    },
    {
      nondet its = can.addLink.oneOf()
      operates(AddLink({ sidethread: its._1, inside: its._2, outside: its._3 }))
    },
  }
}
