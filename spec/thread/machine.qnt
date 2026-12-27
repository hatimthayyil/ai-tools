// The machine: one thread and the sessions beside it, changed by one act at a
// time.
//
// It has every act: New thread, Start, Open a segment, Add a turn, Add an item,
// Fold, Land, Delete, Restore, Start a sidethread and Add a link.
module machine {
  import turn.Id from "./turn"
  import turn.Item from "./turn"
  import turn.Turn from "./turn"
  import session.Harness from "./session"
  import session.Session from "./session"
  import thread.Thread from "./thread"
  import sessions_and_thread.SessionsAndThread from "./sessions_and_thread"
  import list.asSet from "./list"
  import thread_segments.openSegmentsOf from "./thread_segments"
  import thread_segments.itemIdsOfThread from "./thread_segments"
  import thread_acts from "./thread_acts"
  import branch_acts from "./branch_acts"
  import segment_acts from "./segment_acts"
  import turn_acts from "./turn_acts"
  import sidethread_acts from "./sidethread_acts"

  // The names that `step` gives to branches. A test may give others.
  const BRANCH_NAMES: Set[str]

  // The harnesses, and the names that they give to sessions. Two harnesses may
  // give the same name.
  pure val HARNESSES: Set[Harness] = Set("claude", "codex")
  pure val SESSION_NAMES: List[str] =
    List("one", "two", "three", "four", "five", "six", "seven", "eight")

  var sessions: Set[Session]
  var thread: Thread
  // The id for the next thing that is made. Each id is given once.
  var nextId: Id

  // An item with this id. No act reads a content, so all have the same one.
  pure def newItem(id: Id): Item = { id: id, content: "said" }

  // A turn as it is made, with this id. Its one item has the id after it.
  pure def newTurn(id: Id): Turn = { id: id, items: List(newItem(id + 1)) }

  // This many turns, with the ids from this one on.
  pure def newTurns(firstId: Id, count: int): List[Turn] =
    range(0, count).foldl(List(), (turns, i) =>
      turns.append(newTurn(firstId + 2 * i)))

  // A session that the thread does not have yet, with this many turns. It has
  // the next id, and its turns have the ids after that.
  def newSession(harness: Harness, name: str, turnCount: int): Session = {
    id: nextId,
    harness: harness,
    name: name,
    turns: newTurns(nextId + 1, turnCount),
  }

  // A new session with no turns, and with the first name that no session has,
  // for the paths of the tests.
  val nextSession: Session = {
    val taken = sessions.map(session => session.name)
    newSession("claude",
      SESSION_NAMES.select(name => not(taken.contains(name))).head(), 0)
  }

  // This session with this many turns more, which wait in the harness.
  def withWaitingTurns(session: Session, turnCount: int): Session =
    { ...session, turns: session.turns.concat(newTurns(nextId, turnCount)) }

  // The first id that is free when this session comes in: after every id in the
  // thread, and after the session's own and those of its turns and their items.
  def firstIdAfter(session: Session): Id =
    Set(
      Set(session.id),
      asSet(session.turns).map(turn => turn.id),
      asSet(session.turns).map(turn => asSet(turn.items).map(held => held.id))
        .flatten(),
    ).flatten().fold(nextId, (free, id) => if (id >= free) id + 1 else free)

  // The two variables as one value, which the acts on both take.
  val sessionsAndThread: SessionsAndThread =
    { sessions: sessions, thread: thread }

  // Sets the two variables to what an act on both gives.
  action setSessionsAndThread(after: SessionsAndThread): bool = all {
    sessions' = after.sessions,
    thread' = after.thread,
  }

  // New thread, with no sessions yet.
  action init: bool = all {
    sessions' = Set(),
    thread' = thread_acts::newThread(0),
    nextId' = 1,
  }

  action startBranch(name: str): bool = all {
    branch_acts::canStartBranch(thread, name),
    sessions' = sessions,
    thread' = branch_acts::startBranch(thread, name, nextId),
    nextId' = nextId + 1,
  }

  // Open a segment with a new session.
  action openSegment(name: str): bool = openSegmentWith(name, nextSession)

  // Open a segment with this session, new or not.
  action openSegmentWith(name: str, session: Session): bool = {
    val free = firstIdAfter(session)
    all {
      segment_acts::canOpenSegment(sessionsAndThread, name, session),
      setSessionsAndThread(segment_acts::openSegment(sessionsAndThread, name,
        session, free, free + 1, newItem(free + 2))),
      nextId' = free + 3,
    }
  }

  action addTurn(segmentId: Id): bool = all {
    turn_acts::canAddTurn(thread, segmentId),
    setSessionsAndThread(turn_acts::addTurn(sessionsAndThread, segmentId,
      nextId, newItem(nextId + 1))),
    nextId' = nextId + 2,
  }

  action addItem(segmentId: Id): bool = all {
    turn_acts::canAddItem(thread, segmentId),
    setSessionsAndThread(turn_acts::addItem(sessionsAndThread, segmentId,
      newItem(nextId))),
    nextId' = nextId + 1,
  }

  action foldBranch(name: str): bool = all {
    branch_acts::canFoldBranch(thread, name),
    sessions' = sessions,
    thread' = branch_acts::foldBranch(thread, name),
    nextId' = nextId,
  }

  action landBranch(name: str): bool = all {
    branch_acts::canLandBranch(thread, name),
    sessions' = sessions,
    thread' = branch_acts::landBranch(thread, name),
    nextId' = nextId,
  }

  action deleteBranch(name: str): bool = all {
    branch_acts::canDeleteBranch(thread, name),
    sessions' = sessions,
    thread' = branch_acts::deleteBranch(thread, name),
    nextId' = nextId,
  }

  action restoreBranch(oldName: str, newName: str): bool = all {
    branch_acts::canRestoreBranch(thread, oldName, newName),
    sessions' = sessions,
    thread' = branch_acts::restoreBranch(thread, oldName, newName),
    nextId' = nextId,
  }

  // Start a sidethread with a new session.
  action startSidethread(senderId: Id): bool =
    startSidethreadWith(senderId, nextSession)

  // Start a sidethread with this session.
  action startSidethreadWith(senderId: Id, session: Session): bool = {
    val free = firstIdAfter(session)
    all {
      sidethread_acts::canStartSidethread(sessionsAndThread, senderId, session),
      setSessionsAndThread(sidethread_acts::startSidethread(sessionsAndThread,
        senderId, session, free, free + 1, free + 2, newItem(free + 3))),
      nextId' = free + 4,
    }
  }

  action addLink(sidethreadId: Id, insideId: Id, outsideId: Id): bool = all {
    sidethread_acts::canAddLink(thread, sidethreadId, insideId, outsideId),
    sessions' = sessions,
    thread' =
      sidethread_acts::addLink(thread, sidethreadId, insideId, outsideId),
    nextId' = nextId,
  }

  // Any one act but New thread, on anything in the thread and the sessions that
  // it may be about. The last two acts are tried with any item of the thread:
  // their conditions refuse those that do not fit.
  action step: bool = {
    nondet name = BRANCH_NAMES.oneOf()
    // How many turns a session has that are in no segment.
    nondet turnCount = Set(0, 2).oneOf()
    // A new session. Its harness and name may be taken. It is offered with an
    // id that is taken too.
    nondet harness = HARNESSES.oneOf()
    nondet sessionName = asSet(SESSION_NAMES).oneOf()
    val newOne = newSession(harness, sessionName, turnCount)
    any {
      startBranch(name),
      openSegmentWith(name, newOne),
      {
        nondet session = sessions.oneOf()
        openSegmentWith(name, session.withWaitingTurns(turnCount))
      },
      {
        nondet taken = sessions.oneOf()
        openSegmentWith(name, { ...newOne, id: taken.id })
      },
      { nondet open = openSegmentsOf(thread).oneOf() addTurn(open.id) },
      { nondet open = openSegmentsOf(thread).oneOf() addItem(open.id) },
      foldBranch(name),
      landBranch(name),
      deleteBranch(name),
      { nondet oldName = BRANCH_NAMES.oneOf() restoreBranch(oldName, name) },
      {
        nondet senderId = itemIdsOfThread(thread).oneOf()
        startSidethreadWith(senderId, newOne)
      },
      {
        nondet senderId = itemIdsOfThread(thread).oneOf()
        nondet taken = sessions.oneOf()
        startSidethreadWith(senderId, { ...newOne, id: taken.id })
      },
      {
        nondet sidethread = thread.sidethreads.oneOf()
        nondet insideId = itemIdsOfThread(thread).oneOf()
        nondet outsideId = itemIdsOfThread(thread).oneOf()
        addLink(sidethread.id, insideId, outsideId)
      },
    }
  }
}
