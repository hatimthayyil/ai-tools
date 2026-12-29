// The machine: one thread and the sessions beside it, changed by one operation
// at a time.
//
// It has every operation, in any order. The harness's: Begin a session, Begin a
// turn, Add an item and End the turn. The thread's: New thread, Start, Rename,
// Open a segment, Sync, Fold, Land, Delete, Restore, Start a sidethread and Add
// a link.
module machine {
  import turn.Id from "./turn"
  import turn.Item from "./turn"
  import turn.State from "./turn"
  import turn.Turn from "./turn"
  import session.Harness from "./session"
  import session.Session from "./session"
  import branch.Name from "./branch"
  import branch.branchById from "./branch"
  import thread.Thread from "./thread"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import list.asSet from "./list"
  import list.lastOf from "./list"
  import thread_segments.branchesOf from "./thread_segments"
  import thread_segments.segmentsOf from "./thread_segments"
  import harness_operations from "./harness_operations"
  import thread_operations from "./thread_operations"
  import branch_operations from "./branch_operations"
  import segment_operations from "./segment_operations"
  import sidethread_operations from "./sidethread_operations"
  import rule_helpers.idsOf from "./rule_helpers"
  import rule_helpers.itemsOf from "./rule_helpers"
  import rule_helpers.turnsOfSessions from "./rule_helpers"

  // How many branches, and how many sessions, `step` makes at most. The
  // operations have no such limit, and a test may make more.
  const MOST_BRANCHES: int
  const MOST_SESSIONS: int

  // The harnesses, and the keys that they give to sessions. Two harnesses may
  // give the same key.
  pure val HARNESSES: Set[Harness] = Set("claude", "codex")
  pure val KEYS: Set[str] = Set("one", "two", "three")

  // The names that `step` gives to branches. One of them is empty.
  pure val NAMES: Set[Name] = Set("", "numbering")

  var sessions: Set[Session]
  var thread: Thread
  // The id for the next thing that is made. Each id is given once.
  var nextId: Id

  // The two variables that are the model, as one value.
  val sessionsAndThread: SessionsAndThread =
    { sessions: sessions, thread: thread }

  // An item with this id. No operation reads a content, so all have the same
  // one.
  pure def newItem(id: Id): Item = { id: id, content: "said" }

  // A turn in this state, with this id and this many items. As `beginTurn` and
  // `addItem` give the ids, when nothing else is made in between, those of the
  // items come right after the turn's.
  pure def turnOf(state: State, id: Id, itemCount: int): Turn =
    { id: id, state: state, items: range(0, itemCount).foldl(List(),
      (items, i) => items.append(newItem(id + 1 + i))) }

  // New thread, with no sessions yet.
  action init: bool = all {
    sessions' = Set(),
    thread' = thread_operations::newThread(0),
    nextId' = 1,
  }

  // The harness's operations. The thread stays as it is.

  // The session has the next id.
  action beginSession(harness: Harness, key: str): bool = all {
    harness_operations::canBeginSession(sessions, harness, key),
    sessions' =
      harness_operations::beginSession(sessions, nextId, harness, key),
    thread' = thread,
    nextId' = nextId + 1,
  }

  // The turn has the next id, and its item the one after it.
  action beginTurn(sessionId: Id): bool = all {
    harness_operations::canBeginTurn(sessions, sessionId),
    sessions' = harness_operations::beginTurn(sessions, sessionId, nextId,
      newItem(nextId + 1)),
    thread' = thread,
    nextId' = nextId + 2,
  }

  // The item has the next id.
  action addItem(sessionId: Id): bool = all {
    harness_operations::canAddItem(sessions, sessionId),
    sessions' =
      harness_operations::addItem(sessions, sessionId, newItem(nextId)),
    thread' = thread,
    nextId' = nextId + 1,
  }

  action endTurn(sessionId: Id): bool = all {
    harness_operations::canEndTurn(sessions, sessionId),
    sessions' = harness_operations::endTurn(sessions, sessionId),
    thread' = thread,
    nextId' = nextId,
  }

  // The thread's operations. The sessions stay as they are.

  // The branch has the next id.
  action startBranch(name: Name): bool = all {
    sessions' = sessions,
    thread' = branch_operations::startBranch(thread, nextId, name),
    nextId' = nextId + 1,
  }

  action renameBranch(branchId: Id, name: Name): bool = all {
    branch_operations::canRenameBranch(thread, branchId),
    sessions' = sessions,
    thread' = branch_operations::renameBranch(thread, branchId, name),
    nextId' = nextId,
  }

  // The segment has the next id.
  action openSegment(branchId: Id, sessionId: Id): bool = all {
    segment_operations::canOpenSegment(sessions, thread, branchId, sessionId),
    sessions' = sessions,
    thread' = segment_operations::openSegment(sessions, thread, branchId,
      sessionId, nextId),
    nextId' = nextId + 1,
  }

  action sync(segmentId: Id): bool = all {
    segment_operations::canSync(thread, segmentId),
    sessions' = sessions,
    thread' = segment_operations::sync(sessions, thread, segmentId),
    nextId' = nextId,
  }

  // Sync on the last segment of a branch's stack, for the paths of the tests.
  action syncBranch(branchId: Id): bool =
    sync(lastOf(branchById(thread.branches, branchId).stack).id)

  action foldBranch(branchId: Id): bool = all {
    branch_operations::canFoldBranch(sessions, thread, branchId),
    sessions' = sessions,
    thread' = branch_operations::foldBranch(thread, branchId),
    nextId' = nextId,
  }

  action landBranch(branchId: Id): bool = all {
    branch_operations::canLandBranch(sessions, thread, branchId),
    sessions' = sessions,
    thread' = branch_operations::landBranch(thread, branchId),
    nextId' = nextId,
  }

  action deleteBranch(branchId: Id): bool = all {
    branch_operations::canDeleteBranch(sessions, thread, branchId),
    sessions' = sessions,
    thread' = branch_operations::deleteBranch(thread, branchId),
    nextId' = nextId,
  }

  action restoreBranch(branchId: Id): bool = all {
    branch_operations::canRestoreBranch(thread, branchId),
    sessions' = sessions,
    thread' = branch_operations::restoreBranch(thread, branchId),
    nextId' = nextId,
  }

  // The sidethread has the next id, and its segment the one after it.
  action startSidethread(sessionId: Id, senderId: Id): bool = all {
    sidethread_operations::canStartSidethread(sessions, thread, sessionId,
      senderId),
    sessions' = sessions,
    thread' = sidethread_operations::startSidethread(sessions, thread,
      sessionId, senderId, nextId, nextId + 1),
    nextId' = nextId + 2,
  }

  action addLink(sidethreadId: Id, insideId: Id, outsideId: Id): bool = all {
    sidethread_operations::canAddLink(thread, sidethreadId, insideId,
      outsideId),
    sessions' = sessions,
    thread' =
      sidethread_operations::addLink(thread, sidethreadId, insideId, outsideId),
    nextId' = nextId,
  }

  // Any one operation but New thread. The operations are in five groups, and
  // each group is as likely as another. So the harness may write at any time,
  // and the thread may copy at any time.
  //
  // An operation on a branch is tried with deleted ones too, and Restore with
  // ones that are not deleted. An operation on a segment is tried with any of
  // the thread's, and one on an item with any that was said, in the thread or
  // not. The conditions refuse what does not fit.
  action step: bool = any {
    harnessStep,
    copyStep,
    settleStep,
    branchStep,
    sidethreadStep,
  }

  // The branches and deleted branches, by their ids.
  val branchIds: Set[Id] = idsOf(branchesOf(thread))

  // Any operation of the harness, on any session. A key may be taken.
  action harnessStep: bool = any {
    all {
      sessions.size() < MOST_SESSIONS,
      {
        nondet harness = HARNESSES.oneOf()
        nondet key = KEYS.oneOf()
        beginSession(harness, key)
      },
    },
    { nondet session = sessions.oneOf() beginTurn(session.id) },
    { nondet session = sessions.oneOf() addItem(session.id) },
    { nondet session = sessions.oneOf() endTurn(session.id) },
  }

  // Open a segment or Sync.
  action copyStep: bool = any {
    {
      nondet branchId = branchIds.oneOf()
      nondet session = sessions.oneOf()
      openSegment(branchId, session.id)
    },
    { nondet segment = asSet(segmentsOf(thread)).oneOf() sync(segment.id) },
  }

  // Fold or Land.
  action settleStep: bool = any {
    { nondet branchId = branchIds.oneOf() foldBranch(branchId) },
    { nondet branchId = branchIds.oneOf() landBranch(branchId) },
  }

  // Start, Rename, Delete or Restore.
  action branchStep: bool = any {
    all {
      branchIds.size() < MOST_BRANCHES,
      { nondet name = NAMES.oneOf() startBranch(name) },
    },
    {
      nondet branchId = branchIds.oneOf()
      nondet name = NAMES.oneOf()
      renameBranch(branchId, name)
    },
    { nondet branchId = branchIds.oneOf() deleteBranch(branchId) },
    { nondet branchId = branchIds.oneOf() restoreBranch(branchId) },
  }

  // The items of all sessions, by their ids.
  val saidIds: Set[Id] = idsOf(asSet(itemsOf(turnsOfSessions(sessions))))

  // Start a sidethread or Add a link.
  action sidethreadStep: bool = any {
    {
      nondet session = sessions.oneOf()
      nondet senderId = saidIds.oneOf()
      startSidethread(session.id, senderId)
    },
    {
      nondet sidethread = thread.sidethreads.oneOf()
      nondet insideId = saidIds.oneOf()
      nondet outsideId = saidIds.oneOf()
      addLink(sidethread.id, insideId, outsideId)
    },
  }
}
