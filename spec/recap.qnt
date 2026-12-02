// The specification of `ai thread recap`: a sequence of recaps per thread, each written by one
// detached recap job with one call to a model and appended as one line of `recaps.jsonl`.
//
// Check a property from a folder outside the repository, since TLC writes its files into the
// current folder:
//   quint verify <repo>/spec/recap.qnt --main recap --invariant <property> --backend tlc
module recap {

  // ===== Properties =====

  // Recaps never go backwards: each covers at least as much of the thread as the one before.
  val recapsNeverGoBack =
    recaps(file).indices().forall(i => i == 0 or recaps(file)[i - 1] <= recaps(file)[i])

  // Once the turns stop, the latest recap comes to cover the last turn, provided the last recap
  // job finishes.
  val lastTurnCoveredOnceLastJobFinishes =
    (turnsStopped and lastJobFinished) implies latest(file) == items

  // If it does not, `ai thread recap` says the recap is behind. It says so exactly when the last
  // recap appended whole covers fewer items than the thread has.
  val readerSaysWhenBehind = (turnsStopped and not(lastJobFinished))
    implies readerSays(file, items).behind == (lastWholeCovers < items)

  // The next turn's job covers what was missed. Once a job started by a later turn than a job
  // that died or failed finishes, the latest recap covers the thread up to that later turn.
  val laterJobCoversWhatWasMissed = jobs.indices().forall(j => jobs.indices().forall(k =>
    (lost(jobs[j]) and jobs[k].upTo > jobs[j].upTo and jobs[k].phase == "done")
      implies latest(file) >= jobs[k].upTo))

  // A recap job that dies never blocks later ones: no dead job holds the recap lock.
  val deadJobNeverHoldsLock = phaseOf(lock) != "dead"

  // A recap job that dies never leaves a half-written line that is read as a recap: every line
  // that jsonl::read returns is whole.
  val noTornLineReadAsRecap = complete(file).indices().forall(i => complete(file)[i].whole)

  // No two recaps are paid for with the same last item, unless a job died after paying and
  // before appending.
  val noRecapPaidTwice = diedAfterPaying or jobs.indices().forall(j => jobs.indices().forall(k =>
    (j < k and jobs[j].paid and jobs[k].paid) implies jobs[j].covers != jobs[k].covers))

  // This property is false. It says no run ends with every job stopped and every turn recapped
  // after a job died or failed, a turn ended after that, and a job started by a later turn
  // finished. Its counterexample is such a run.
  val neverAllRecappedAfterRecovery =
    not(quiet and latest(file) == TURNS and turnEndedAfterLoss and recovered)

  // ===== How the existing code behaves =====
  // file::lock waits for the lock, and a Lock releases it when dropped (src/file.rs:56-63, 88-93).
  // std's File::lock is flock(LOCK_EX) on Linux (rust-src 1.99.1, library/std/src/sys/fs/unix.rs:1321-1338).
  // log::spawn starts a process detached, in its own process group (src/log.rs:48-61).
  // The Stop hook runs sync-session 1.1 s after each turn (plugins/claude/hooks/register.ts:6, 517-520).
  // sync-session ingests, then starts background work (src/thread/cli.rs:1305-1318).
  // Syncs of a session serialise on its lock, and ingests on the writer lock (src/thread/sync.rs:141, 185-186).
  // Items are numbered in order and appended to items.jsonl (src/thread/store.rs:1413-1427, 1476-1477).
  // carry-session ingests the old session and leaves it attached (src/thread/sync.rs:315-353).
  // jsonl::append cuts an incomplete last line, then does one write_all (src/jsonl.rs:73-104).
  // jsonl::read leaves out an incomplete last line (src/jsonl.rs:12-27).

  // ===== What is assumed of the operating system and the harness =====
  // The kernel releases a dead process's flock when it closes its descriptors (flock(2)).
  // A process that dies inside write_all can leave the first part of what it was writing.
  // A detached job outlives the sync-session that started it, or counts as a job that dies.
  // carry-session and the old session's last sync-session run in either order.
  // The old session takes no turn after the fold, and attaching the new one adds no item.

  // ===== What the recap code must do for this specification to describe it =====
  // Its lock is a file of its own that no other program takes.
  // It appends to recaps.jsonl with jsonl::append under that lock, and reads it with jsonl::read.
  // No child process keeps the lock.
  // A model call returns or fails within a time limit.

  // ===== The model =====

  // Bounds. Each turn schedules one sync-session, which starts at most one job, so at most
  // TURNS jobs start.
  pure val TURNS = 3
  pure val MAX_DEATHS = 1
  pure val MAX_FAILS = 1
  pure val SESSIONS = Set("S1", "S2")
  pure val NOBODY = -1

  // A line of recaps.jsonl: a recap of the thread's first `covers` items, whole, or the first
  // part of one that a dying job left.
  type Line = { whole: bool, covers: int }
  // A recap job. `upTo` is the thread's item count when it started; `covers` the count it read
  // under the lock. Phases: "waiting", "locked", "covered", "calling", "paid", "appended",
  // "done", "failed" and "dead".
  type Job = { phase: str, upTo: int, covers: int, paid: bool }
  type Shown = { covers: int, behind: bool }

  var turnsLeft: int
  var pending: str -> int          // items in a session's transcript, not yet in the thread
  var syncs: str -> int            // sync-session runs scheduled for a session
  var folded: bool                 // S1 has been folded into S2 by carry-session
  var items: int                   // the thread's items
  var jobs: List[Job]              // in the order they started
  var lock: int                    // the job holding the recap lock, or NOBODY
  var file: List[Line]             // recaps.jsonl
  var deaths: int
  var fails: int
  var lastWholeCovers: int         // `covers` of the last line appended whole
  var diedAfterPaying: bool        // a job died after its model call returned, before appending
  var shown: Shown                 // what `ai thread recap` last printed
  var turnEndedAfterLoss: bool     // a turn ended after a job died or failed

  // The complete lines, as jsonl::read returns them.
  pure def complete(f: List[Line]): List[Line] =
    if (f.length() == 0) f else if (f[f.length() - 1].whole) f else f.slice(0, f.length() - 1)
  pure def recaps(f: List[Line]): List[int] = complete(f).foldl([], (acc, l) => acc.append(l.covers))
  // The latest recap's item count; 0 with none.
  pure def latest(f: List[Line]): int = if (recaps(f).length() == 0) 0 else recaps(f)[recaps(f).length() - 1]
  pure def readerSays(f: List[Line], n: int): Shown = { covers: latest(f), behind: latest(f) < n }

  pure def live(phase: str): bool = Set("waiting", "locked", "covered", "calling", "paid", "appended").contains(phase)
  pure def lost(j: Job): bool = j.phase == "dead" or j.phase == "failed"
  def phaseOf(j: int): str = if (0 <= j and j < jobs.length()) jobs[j].phase else "none"
  val turnsStopped = turnsLeft == 0 and SESSIONS.forall(s => syncs.get(s) == 0)
  val lastJobFinished = jobs.length() == 0 or jobs[jobs.length() - 1].phase == "done"
  val quiet = turnsStopped and jobs.indices().forall(j => not(live(jobs[j].phase)))
  val recovered = jobs.indices().exists(j => jobs.indices().exists(k =>
    lost(jobs[j]) and jobs[k].upTo > jobs[j].upTo and jobs[k].phase == "done"))

  action setPhase(j: int, p: str): bool = jobs' = jobs.replaceAt(j, { ...jobs[j], phase: p })
  action keepThread = all {
    turnsLeft' = turnsLeft, pending' = pending, syncs' = syncs, folded' = folded, items' = items,
    turnEndedAfterLoss' = turnEndedAfterLoss,
  }
  action keepRest = all {
    deaths' = deaths, fails' = fails, lastWholeCovers' = lastWholeCovers,
    diedAfterPaying' = diedAfterPaying, shown' = shown,
  }

  action init = all {
    turnsLeft' = TURNS, pending' = SESSIONS.mapBy(s => 0), syncs' = SESSIONS.mapBy(s => 0),
    folded' = false, items' = 0, jobs' = [], lock' = NOBODY, file' = [], deaths' = 0, fails' = 0,
    lastWholeCovers' = 0, diedAfterPaying' = false, shown' = { covers: 0, behind: false },
    turnEndedAfterLoss' = false,
  }

  // A turn ends in session s: it adds one item to the transcript, and the Stop hook schedules
  // sync-session.
  action turnEnds(s: str): bool = all {
    turnsLeft > 0, not(s == "S1" and folded),
    turnsLeft' = turnsLeft - 1,
    pending' = pending.setBy(s, n => n + 1),
    syncs' = syncs.setBy(s, n => n + 1),
    turnEndedAfterLoss' = (turnEndedAfterLoss or deaths + fails > 0),
    folded' = folded, items' = items, jobs' = jobs, lock' = lock, file' = file, keepRest,
  }

  // sync-session ingests the session's new items, then starts a recap job if the latest recap
  // is behind the thread's last item.
  action syncSession(s: str): bool = {
    val now = items + pending.get(s)
    all {
      syncs.get(s) > 0,
      syncs' = syncs.setBy(s, n => n - 1),
      pending' = pending.set(s, 0),
      items' = now,
      jobs' = if (latest(file) < now) jobs.append({ phase: "waiting", upTo: now, covers: 0, paid: false })
              else jobs,
      turnsLeft' = turnsLeft, folded' = folded, turnEndedAfterLoss' = turnEndedAfterLoss,
      lock' = lock, file' = file, keepRest,
    }
  }

  // A fold: carry-session ingests the old session S1's new items and attaches S2. It starts no
  // recap job.
  action carrySession: bool = all {
    not(folded), folded' = true,
    items' = items + pending.get("S1"),
    pending' = pending.set("S1", 0),
    turnsLeft' = turnsLeft, syncs' = syncs, turnEndedAfterLoss' = turnEndedAfterLoss,
    jobs' = jobs, lock' = lock, file' = file, keepRest,
  }

  // The job takes the recap lock; while another job holds it, the job waits.
  action jobTakesLock(j: int): bool = all {
    phaseOf(j) == "waiting", lock == NOBODY,
    lock' = j, setPhase(j, "locked"), keepThread, file' = file, keepRest,
  }

  // Holding the lock, the job reads the latest recap and the thread's item count.
  action jobReadsCoverage(j: int): bool = all {
    phaseOf(j) == "locked",
    jobs' = jobs.replaceAt(j,
      if (latest(file) >= items) { ...jobs[j], phase: "covered" }
      else { ...jobs[j], phase: "calling", covers: items }),
    lock' = lock, keepThread, file' = file, keepRest,
  }

  // The model call returns a recap of the thread's first `covers` items: it is paid for.
  action jobCallsModel(j: int): bool = all {
    phaseOf(j) == "calling",
    jobs' = jobs.replaceAt(j, { ...jobs[j], phase: "paid", paid: true }),
    lock' = lock, keepThread, file' = file, keepRest,
  }

  // The model call fails. The job appends nothing and exits, which releases the lock.
  action callFails(j: int): bool = all {
    phaseOf(j) == "calling", fails < MAX_FAILS,
    fails' = fails + 1, setPhase(j, "failed"), lock' = NOBODY, keepThread, file' = file,
    deaths' = deaths, lastWholeCovers' = lastWholeCovers, diedAfterPaying' = diedAfterPaying,
    shown' = shown,
  }

  // jsonl::append cuts an incomplete last line, then writes the whole line.
  action jobAppends(j: int): bool = all {
    phaseOf(j) == "paid",
    file' = complete(file).append({ whole: true, covers: jobs[j].covers }),
    lastWholeCovers' = jobs[j].covers,
    setPhase(j, "appended"),
    lock' = lock, keepThread,
    deaths' = deaths, fails' = fails, diedAfterPaying' = diedAfterPaying, shown' = shown,
  }

  // The job releases the lock and exits.
  action jobReleases(j: int): bool = all {
    phaseOf(j) == "covered" or phaseOf(j) == "appended",
    lock' = NOBODY, setPhase(j, "done"), keepThread, file' = file, keepRest,
  }

  // The job dies at whatever step it is at, and the kernel releases its flock. A death inside
  // the append (`torn`) leaves the first part of its line.
  action jobDies(j: int, torn: bool): bool = all {
    live(phaseOf(j)), deaths < MAX_DEATHS, not(torn) or jobs[j].phase == "paid",
    deaths' = deaths + 1,
    diedAfterPaying' = (diedAfterPaying or jobs[j].phase == "paid"),
    file' = if (torn) complete(file).append({ whole: false, covers: jobs[j].covers }) else file,
    lock' = if (lock == j) NOBODY else lock,
    setPhase(j, "dead"),
    keepThread, fails' = fails, lastWholeCovers' = lastWholeCovers, shown' = shown,
  }

  // `ai thread recap` prints the latest recap and says whether it is behind the thread's last
  // item.
  action readerReads: bool = all {
    shown' = readerSays(file, items),
    keepThread, jobs' = jobs, lock' = lock, file' = file,
    deaths' = deaths, fails' = fails, lastWholeCovers' = lastWholeCovers,
    diedAfterPaying' = diedAfterPaying,
  }

  action step = {
    nondet session = oneOf(SESSIONS)
    nondet job = oneOf(0.to(TURNS - 1))
    nondet torn = oneOf(Set(false, true))
    any {
      turnEnds(session), syncSession(session), carrySession,
      jobTakesLock(job), jobReadsCoverage(job), jobCallsModel(job), callFails(job),
      jobAppends(job), jobReleases(job), jobDies(job, torn),
      readerReads,
    }
  }
}
