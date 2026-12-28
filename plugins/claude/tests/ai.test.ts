import type {
  CommandSpec,
  On,
  PromptFillResult,
  PromptOrigin,
  SessionCompactInput,
  SessionMessage,
  SessionSendInput,
  SessionSendResult,
  TurnCompleteReason,
} from 'claude-code'
import { expect, mock, test } from 'claude-code/testing'
import type { Engine, Plugin } from 'claude-code/testing'

const SESSION = 's1'
const TRANSCRIPT = '/t/s1.jsonl'
const VIEW = '<view>KIWI-9</view>\n'
const WOKE = `# Memory\n\nYou are awake.\n\n${VIEW}`
const NATIVE: SessionMessage[] = [{ role: 'user', text: 'native summary', toolUses: [] }]
const PROJECT = 'a project hook context'
const SESSION_ARGS = ['--harness', 'claude', '--session', SESSION]
const ALL_ARGS = [...SESSION_ARGS, '--transcript', TRANSCRIPT]
const FLUSH_MS = 1_100
const NEXT = 's2'
const UNATTACHED = 3
const UNPAIRED = 4
const INSTRUCTIONS = 'Write the handoff.\n'
const REQUEST = 'Fold this session.'
const ASKING = 'Writing a handoff. The fold follows it.'
const HANDOFF = 'Where things stand: KIWI-9.'
const HANDOFF_TURN = 'h1'
const VARIABLE = 'DISABLE_AUTO_COMPACT'
const OWN: PromptOrigin = { kind: 'plugin', name: 'ai', asUser: true }
/** The instructions of `/catch-me-up` and `/pair`, by file, standing for the plugin's own. */
const PROMPTS: Record<string, string> = {
  'catch-me-up.txt': 'Brief the user.\n',
  'pair-brief.txt': 'Brief `{pair}`; `{pair}` checks.\n',
  'pair-critique.txt': 'Critique for `{thread}`; `{thread}` checks.\n',
  'fold-thread.txt': 'The exchange with `{pair}`; `{pair}` answers.\n',
  'fold-pair.txt': 'The exchange with `{thread}`; `{thread}` works.\n',
}
/** The session the engine says this is: `engine` starts at `SESSION`, and a `/clear` that `clearing` answers moves on. */
const current = { id: SESSION }

type Answer = [exitCode: number, stdout: string, stderr: string]
type World = ReturnType<typeof engine>
/** What `ai thread hook claude` was sent on its stdin: Claude Code's hook input, or the plugin's own `Fold`. */
type Sent = {
  hook_event_name: string
  session_id: string
  transcript_path?: string
  source?: string
  previous_session_id?: string
}
/** A run of `ai`: its arguments, then for `ai thread hook claude` the event it was sent. */
type Call = readonly (string | Sent)[]

const sub = (args: Call) => (args[0] === 'thread' ? args[1] : args[0])
/** The event a run of `ai thread hook claude` was sent; undefined for any other run. */
const sentOf = (args: Call) => args.find((a): a is Sent => typeof a !== 'string')
/** The run of `ai thread hook claude` that sent `event`. */
const hooked = (event: Sent): Call => ['ai', 'thread', 'hook', 'claude', event]
/** `/fold`'s event for session `SESSION`, of its transcript once the plugin saw it start. */
const FOLD: Sent = { hook_event_name: 'Fold', session_id: SESSION, transcript_path: TRANSCRIPT }
const FOLD_BY_ID: Sent = { hook_event_name: 'Fold', session_id: SESSION }
/** The start of a new session of a thread, as Claude Code tells it. */
const STARTUP: Sent = { hook_event_name: 'SessionStart', session_id: SESSION, transcript_path: TRANSCRIPT, source: 'startup' }
/** The start of `NEXT`, which a fold's `/clear` began, going on from `SESSION`; of transcript `path` when the plugin saw it. */
const goingOn = (path?: string): Sent => ({
  hook_event_name: 'SessionStart',
  session_id: NEXT,
  ...(path === undefined ? {} : { transcript_path: path }),
  source: 'clear',
  previous_session_id: SESSION,
})
/** What `ai thread hook claude` answers: `answer` as JSON on a line, nothing for none. */
const said = (answer?: object): Answer => [0, answer === undefined ? '' : `${JSON.stringify(answer)}\n`, '']
/** The instructions for the handoff ai answers a fold with, `instructions`, none for ''. */
const instructed = (event: Sent, instructions = INSTRUCTIONS) =>
  event.hook_event_name === 'Fold' && instructions !== '' ? { instructions } : {}
/**
 * What `ai thread hook claude` answers `event` of a session attached to thread dev: the thread,
 * with `view` for a fold or a new start, and for a fold the instructions for its handoff, `instructions`.
 */
function onDev(event: Sent, view = VIEW, instructions = INSTRUCTIONS): Answer {
  const viewed = (event.hook_event_name === 'Fold' || event.source === 'startup') && view !== ''
  const thread = { hookEventName: event.hook_event_name, thread: 'dev', ...instructed(event, instructions) }
  return said({ hookSpecificOutput: viewed ? { ...thread, additionalContext: view } : thread })
}
/** `onDev`'s answer to `event`, with `told`, ai's warnings, beside it. */
function toldOnDev(event: Sent, told: string[]): string {
  const { hookSpecificOutput } = JSON.parse(onDev(event)[1]) as { hookSpecificOutput: object }
  return `${JSON.stringify({ hookSpecificOutput: { ...hookSpecificOutput, told } })}\n`
}
/** What `ai thread pair-name` says of thread dev, which has no pair. */
const NO_PAIR: Answer = [UNPAIRED, '', 'Thread dev has no pair. Create it: ai thread new dev.pair\n']
/** `ai` answering as for a session attached to thread dev: its views, and the next session attached where it is. */
const views = (args: Call): Answer => {
  const event = sentOf(args)
  if (event !== undefined) return onDev(event)
  return sub(args) === 'pair-name' ? NO_PAIR : [0, sub(args) === 'view' ? WOKE : VIEW, '']
}
/** How `/fold` looks up the other side of the session `args` name: without `--running`. */
const lookup = (args: readonly string[]): Call => ['ai', 'thread', 'pair-name', ...args]

function run($: Engine, command: string, args: string) {
  return $.command.run({
    command,
    args,
    origin: { kind: 'composer' },
    presentation: { isFullscreen: false, columns: 80 },
  })
}

const ai = ($: Engine, args: string) => run($, 'ai', args)
const fold = ($: Engine, args = '') => run($, 'fold', args)
const reply = ($: Engine, args = '') => run($, 'reply', args)
const recall = ($: Engine, args: string) => run($, 'recall', args)
const catchMeUp = ($: Engine, args = '') => run($, 'catch-me-up', args)

/** The prompt box, holding `typed.text` as the draft, answering each `$.prompt.fill` with `answer`'s result. */
function box(on: On, answer: () => PromptFillResult = () => ({ isFilled: true }), typed = { text: '' }) {
  const fills: { text: string; mode: string }[] = []
  on('prompt.read', async () => ({ value: { text: typed.text, cursor: typed.text.length } }))
  on('prompt.fill', async (_$, e) => {
    fills.push({ text: e.text, mode: e.mode })
    return answer()
  })
  return fills
}

/** The mouse selection: each `$.ui.selection()` answers `text`, or nothing while it is undefined. */
function selecting(on: On) {
  const selection: { text?: string } = {}
  on('ui.selection', async () => ({ value: selection.text === undefined ? undefined : { text: selection.text } }))
  return selection
}

function engine(on: On, answer: (args: Call) => Answer) {
  const clock = mock.clock(on)
  const reads: string[] = []
  const submits: { text: string; context?: readonly string[]; origin: PromptOrigin }[] = []
  const submitting: { drop?: string } = {}
  const reading = { fails: false }
  on('fs.read', async (_$, e) => {
    reads.push(e.path)
    // The kit skips a hook that throws, so the read finds no implementation and rejects.
    if (reading.fails) throw new Error('unreadable')
    const prompt = e.path.split('/prompts/')[1]
    return { value: PROMPTS[prompt ?? ''] ?? RECALL }
  })
  on('prompt.submit', async (_$, e) => {
    submits.push({ text: e.text, context: e.context, origin: e.origin })
    return submitting.drop === undefined ? { text: e.text, context: e.context } : { drop: submitting.drop }
  })
  on('turn.start', async (_$, e) => ({ turnId: e.turnId }))
  on('turn.complete', async (_$, e) => ({ text: e.answer }))
  const calls: Call[] = []
  /** Each `$.process.run`'s `timeoutMs`, in the order of the runs. */
  const limits: (number | undefined)[] = []
  /** `fails`: each run rejects. `holds`: what each run, once recorded, waits for before it answers, by its arguments. */
  const running: { fails: boolean; holds?: (args: Call) => Promise<void> | undefined } = { fails: false }
  /** Each run that told ai of a resumed session's start, kept out of `calls`, and what it answers: on no thread. */
  const resumed: { asked: Call[]; answer: Answer } = { asked: [], answer: said() }
  /** Each run of `ai rule`, kept out of `calls`: what it was asked on its stdin, its limit, and what it answers: no rule. `fails`: each rejects. */
  const ruled: { asked: unknown[]; limits: (number | undefined)[]; fails: boolean; answer: Answer } = {
    asked: [],
    limits: [],
    fails: false,
    answer: said(),
  }
  const spawns: Call[] = []
  const killed: Call[] = []
  /** `hangs`: each spawn runs until it is stopped. `holds`: each, once recorded, waits for it before it answers. */
  const spawning: { hangs: boolean; holds?: Promise<void> } = { hangs: false }
  const compacts: string[] = []
  const logs: string[] = []
  current.id = SESSION
  on('session.id', async () => ({ value: current.id }))
  on('classic.SessionStart', async () => ({ additionalContext: [PROJECT] }))
  on('classic.Stop', async () => ({}))
  on('session.end', async (_$, e) => ({ sessionId: e.sessionId }))
  on('process.run', async (_$, e) => {
    if (e.argv[1] === 'rule') {
      ruled.asked.push(JSON.parse(e.init?.stdin ?? 'null'))
      ruled.limits.push(e.init?.timeoutMs)
      // The kit skips a hook that throws, so the run finds no implementation and rejects, as for no ai.
      if (ruled.fails) throw new Error('ai: not found')
      const [exitCode, stdout, stderr] = ruled.answer
      return { value: { exitCode, stdout, stderr, isStdoutTruncated: false, isStderrTruncated: false } }
    }
    const argv: Call = e.init?.stdin === undefined ? e.argv : [...e.argv, JSON.parse(e.init.stdin) as Sent]
    if (sentOf(argv)?.source === 'resume') {
      resumed.asked.push(argv)
      const [exitCode, stdout, stderr] = resumed.answer
      return { value: { exitCode, stdout, stderr, isStdoutTruncated: false, isStderrTruncated: false } }
    }
    calls.push(argv)
    limits.push(e.init?.timeoutMs)
    const held = running.holds?.(argv)
    if (held !== undefined) await held
    // The kit skips a hook that throws, so the run finds no implementation and rejects, as a run past its limit does.
    if (running.fails) throw new Error('timed out')
    const [exitCode, stdout, stderr] = answer(argv.slice(1))
    return { value: { exitCode, stdout, stderr, isStdoutTruncated: false, isStderrTruncated: false } }
  })
  on('process.spawn', async function* (_$, e, next) {
    const argv: Call = e.input === undefined ? e.argv : [...e.argv, JSON.parse(e.input) as Sent]
    calls.push(argv)
    spawns.push(argv)
    if (spawning.holds !== undefined) await spawning.holds
    if (spawning.hangs) {
      await new Promise<void>(stopped => next.signal.addEventListener('abort', stopped, { once: true }))
      killed.push(argv)
      // As in the engine, a stream closed mid-read ends without a result.
      return { value: undefined as never }
    }
    const [code, stdout, stderr] = answer(argv.slice(1))
    if (stdout !== '') yield { stream: 'stdout' as const, text: stdout }
    if (stderr !== '') yield { stream: 'stderr' as const, text: stderr }
    return { value: { code, signal: null } }
  })
  on('session.compact', async (_$, e) => {
    compacts.push(e.trigger)
    return { messages: NATIVE }
  })
  const compacting = { fails: false }
  on('command.run', { command: 'compact' }, async () => {
    // The kit skips a hook that throws, so the run finds no implementation and rejects.
    if (compacting.fails) throw new Error('refused')
    compacts.push('/compact')
    return {}
  })
  const renames: string[] = []
  const renaming = { fails: false }
  on('command.run', { command: 'rename' }, async (_$, e) => {
    // The kit skips a hook that throws, so the run finds no implementation and rejects.
    if (renaming.fails) throw new Error('refused')
    renames.push(e.args)
    return {}
  })
  on('ui.log', async (_$, e) => {
    logs.push(e.text)
    return { value: undefined }
  })
  /**
   * What automatic compaction goes by: `held`, the settings' `autoCompactEnabled`, none while
   * undefined, unreadable while `fails`; and `variable`, `DISABLE_AUTO_COMPACT`, which each
   * `$.env.set`, its value in `sets`, changes unless `answer` refuses it.
   */
  const auto: {
    held?: boolean
    fails: boolean
    variable?: string
    sets: (string | undefined)[]
    answer: () => { value: { deny?: string } } | { deny: string }
  } = { fails: false, sets: [], answer: () => ({ value: {} }) }
  on('settings.read', () => {
    // The kit skips a hook that throws, so the read finds no implementation and rejects.
    if (auto.fails) throw new Error('unreadable')
    return { value: auto.held === undefined ? {} : { autoCompactEnabled: auto.held } }
  })
  on('env.get', (_$, e) => ({ value: e.name === VARIABLE ? auto.variable : undefined }))
  on('env.set', (_$, e) => {
    if (e.name !== VARIABLE) throw new Error(`${e.name} set`)
    auto.sets.push(e.value)
    const answered = auto.answer()
    if ('value' in answered && answered.value.deny === undefined) auto.variable = e.value
    return answered
  })
  return {
    clock,
    calls,
    limits,
    auto,
    resumed,
    ruled,
    running,
    spawns,
    killed,
    spawning,
    compacts,
    compacting,
    renames,
    renaming,
    logs,
    reads,
    reading,
    submits,
    submitting,
  }
}

/** `ai thread attach`, `detach` and `session-name` answering as for thread dev of project repo. */
const attaching = (args: Call): Answer =>
  sub(args) === 'attach'
    ? [0, 'Attached to dev.\n', '']
    : sub(args) === 'detach'
      ? [0, 'Detached from dev.\n', '']
      : sub(args) === 'session-name'
        ? [0, 'repo.dev\n', '']
        : views(args)

function start($: Engine, source: 'startup' | 'resume' | 'clear' = 'startup') {
  return $.classic.SessionStart({ source, session_id: SESSION, transcript_path: TRANSCRIPT })
}

/** A typed `/fold` with `args`, run while it builds the view once the transcript is flushed. */
async function ask($: Engine, world: World, args = '') {
  const ran = fold($, args)
  await world.clock.advance(FLUSH_MS)
  return ran
}

type Ended = { reason: TurnCompleteReason; answer: string }
const WROTE: Ended = { reason: 'answer', answer: HANDOFF }

/** The end of the handoff's turn as `end` says, which a fold that follows holds until it returns. */
function complete($: Engine, end: Ended) {
  const { reason, answer } = end
  const ended = { turnId: HANDOFF_TURN, durationMs: 1, isAborted: reason === 'aborted', answer }
  return reason === 'refusal'
    ? $.turn.complete({ ...ended, reason, refusal: { category: null, explanation: null } })
    : $.turn.complete({ ...ended, reason })
}

/**
 * The request for a handoff, `request`, going in, its turn starting, then ending as `end` says,
 * the clock run on through the fold that follows while it builds the view once the transcript
 * is flushed.
 */
async function handOff($: Engine, world: World, end: Ended = WROTE, request = REQUEST) {
  await world.clock.advance(0)
  await $.turn.start({ text: request, turnId: HANDOFF_TURN })
  const ended = complete($, end)
  await world.clock.advance(FLUSH_MS)
  await ended
}

/**
 * A typed `/fold` with `direction` run through its handoff: the request, its turn ending as
 * `end` says, then the fold that follows. Returns what the typed run answered when it asked for
 * no handoff, else what the turn's end logged, taken out of the logs.
 */
async function folded($: Engine, world: World, end: Ended = WROTE, direction = '') {
  const { text } = await ask($, world, direction)
  if (text !== ASKING) return text
  const before = world.logs.length
  const next = direction.trim()
  await handOff($, world, end, next === '' ? REQUEST : `${REQUEST} Next: ${next}`)
  const logged = world.logs.splice(before, 1)[0]
  await world.clock.advance(0)
  return logged
}

/** `ai` answering as for a session attached to thread dev: its views, and the session a fold starts attached where it is. */
const carried = views

/** What `ai thread hook claude` answers `event` of a session attached to no thread: nothing, but for a fold the instructions for its handoff. */
function onNone(event: Sent): Answer {
  const given = instructed(event)
  return 'instructions' in given ? said({ hookSpecificOutput: { hookEventName: event.hook_event_name, ...given } }) : said()
}

/** `ai` answering as for a session attached to no thread: the memory's view alone. */
const unattached = (args: Call): Answer => {
  const event = sentOf(args)
  return sub(args) === 'view' ? [0, WOKE, ''] : event !== undefined ? onNone(event) : [UNATTACHED, '', '']
}

/**
 * Answers `/clear` by starting session `clear.starts`, unless `clear.fails`, held until
 * `clear.holds` settles when given, and a row the plugin appends by storing it, unless
 * `append.deny` refuses it. `order` has each clear and stored row with how many `ai` calls came
 * before it; `rows` has the stored rows' text.
 */
function clearing(on: On, world: World) {
  const clear: { fails: boolean; starts: string; holds?: Promise<void> } = { fails: false, starts: NEXT }
  const append: { deny?: string } = {}
  const order: [what: string, calls: number][] = []
  const rows: string[] = []
  on('command.run', { command: 'clear' }, async () => {
    // The kit skips a hook that throws, so the run finds no implementation and rejects.
    if (clear.fails) throw new Error('refused')
    order.push(['/clear', world.calls.length])
    current.id = clear.starts
    if (clear.holds !== undefined) await clear.holds
    return {}
  })
  on('session.append', { door: 'note' }, async (_$, e, next) => {
    if (append.deny !== undefined) return { deny: append.deny }
    order.push([`append ${e.message.type}`, world.calls.length])
    rows.push(e.message.content.map(block => (block.type === 'text' ? block.text : `[${block.type}]`)).join(''))
    return next(e)
  })
  return { clear, append, order, rows }
}

/** A `/fold` with `direction` run to its end: its answer, then the session it carries on in attached. */
async function carriedOn($: Engine, world: World, direction = '') {
  const text = await folded($, world, WROTE, direction)
  await world.clock.advance(FLUSH_MS)
  return text
}

function compact($: Engine, trigger: SessionCompactInput['trigger'] = 'manual') {
  return $.session.compact({ trigger, messages: [] }).then(r => r.messages)
}

function stop($: Engine) {
  return $.classic.Stop({ session_id: SESSION, transcript_path: TRANSCRIPT, stop_hook_active: false })
}

test('/fold builds the view once the transcript is flushed, leaves the model the instructions for a handoff, then asks for it in your words', async ($, on) => {
  const world = engine(on, carried)
  await start($, 'resume')
  const ran = fold($, '  ')
  await world.clock.advance(FLUSH_MS - 1)
  expect(world.calls).toEqual([])
  await world.clock.advance(1)
  const asked = await ran
  expect(asked.text).toBe(ASKING)
  expect(asked.context).toEqual([INSTRUCTIONS])
  expect(world.calls).toEqual([hooked(FOLD), lookup(ALL_ARGS)])
  expect(world.reads).toEqual([])
  expect(world.submits).toEqual([{ text: REQUEST, context: undefined, origin: OWN }])
  await $.turn.start({ text: REQUEST, turnId: HANDOFF_TURN })
  await world.clock.advance(FLUSH_MS)
  expect(world.calls).toHaveLength(2)
  expect(world.logs).toEqual([])
})

test('/fold, once the handoff is written, builds the view again once the transcript is flushed, then goes on in a new session', async ($, on) => {
  const world = engine(on, carried)
  const cleared = clearing(on, world)
  await start($, 'resume')
  expect((await ask($, world)).text).toBe(ASKING)
  await world.clock.advance(0)
  await $.turn.start({ text: REQUEST, turnId: HANDOFF_TURN })
  const ended = complete($, WROTE)
  await world.clock.advance(FLUSH_MS - 1)
  expect(world.calls).toHaveLength(2)
  await world.clock.advance(1)
  expect((await ended).text).toBe(HANDOFF)
  expect(world.logs).toEqual(['Folding.'])
  expect(world.spawns).toEqual([
    hooked(FOLD),
    hooked(FOLD),
  ])
  await world.clock.advance(0)
  expect(cleared.order).toEqual([
    ['/clear', 4],
    ['append user', 4],
  ])
  expect(cleared.rows).toEqual([WOKE])
  expect(world.calls).toHaveLength(4)
  expect((await fold($)).text).toBe('Not folded: a fold is under way.')
  await world.clock.advance(FLUSH_MS)
  expect(world.calls).toEqual([
    hooked(FOLD),
    lookup(ALL_ARGS),
    hooked(FOLD),
    ['ai', 'view', '--whole', ...ALL_ARGS],
    hooked(goingOn()),
  ])
  expect(world.logs).toEqual([
    'Folding.',
    "Folded into a new session. Attached to dev. It holds your memory's view and the thread's.",
  ])
  expect(world.submits).toHaveLength(1)
  expect(world.compacts).toEqual([])
  expect(await compact($)).toEqual(NATIVE)
})

test('/fold attaches the new session by its transcript once its start names it, and an ended session by its id alone', async ($, on) => {
  const world = engine(on, carried)
  clearing(on, world)
  await start($, 'resume')
  expect(await folded($, world)).toBe('Folding.')
  const next = { source: 'clear' as const, session_id: NEXT, transcript_path: '/t/s2.jsonl' }
  expect((await $.classic.SessionStart(next)).additionalContext).toEqual([PROJECT])
  await $.session.end({ reason: 'clear', sessionId: SESSION, resume: { id: SESSION } })
  await world.clock.advance(FLUSH_MS)
  expect(world.calls.slice(4)).toEqual([
    hooked({ hook_event_name: 'SessionEnd', session_id: SESSION }),
    hooked(goingOn('/t/s2.jsonl')),
  ])
})

test('/fold in an attached session needs no session start: ai finds the transcripts by their ids', async ($, on) => {
  const world = engine(on, carried)
  const cleared = clearing(on, world)
  expect(await carriedOn($, world)).toBe('Folding.')
  expect(world.calls).toEqual([
    hooked(FOLD_BY_ID),
    lookup(SESSION_ARGS),
    hooked(FOLD_BY_ID),
    ['ai', 'view', '--whole', ...SESSION_ARGS],
    hooked(goingOn()),
  ])
  expect(cleared.rows).toEqual([WOKE])
})

test('/fold says what failed, and what the session holds: the clear, the view or the attach', async ($, on) => {
  let attach = onDev(goingOn())
  const world = engine(on, args => (sentOf(args)?.previous_session_id !== undefined ? attach : views(args)))
  const cleared = clearing(on, world)
  await start($, 'resume')

  cleared.clear.fails = true
  expect(await carriedOn($, world)).toBe('Folding.')
  expect(world.logs.pop()).toMatch(/^Not folded: \/clear failed, so this session is as it was\. /)
  cleared.clear.fails = false
  cleared.clear.starts = SESSION
  expect(await carriedOn($, world)).toBe('Folding.')
  expect(world.logs.pop()).toBe('Not folded: /clear started no new session, so this session is as it was.')
  expect(cleared.rows).toEqual([])
  expect(world.calls.map(argv => sentOf(argv)?.hook_event_name ?? sub(argv.slice(1)))).toEqual([
    'Fold',
    'pair-name',
    'Fold',
    'view',
    'Fold',
    'pair-name',
    'Fold',
    'view',
  ])

  cleared.clear.starts = NEXT
  cleared.append.deny = 'no notes here'
  expect(await carriedOn($, world)).toBe('Folding.')
  expect(world.logs.pop()).toBe(
    'Folded into a new session. Attached to dev. It holds no view, which was refused (no notes here): have Claude run ai view.',
  )
  expect(cleared.rows).toEqual([])

  cleared.append.deny = undefined
  cleared.clear.starts = 's3'
  attach = said({ systemMessage: 'ai could not attach this session where session s1 is: Cannot lock the threads.' })
  expect(await carriedOn($, world)).toBe('Folding.')
  expect(world.logs.pop()).toBe(
    "Folded into a new session, which is attached to no thread: ai could not attach this session where session s1 is: Cannot lock the threads. It holds your memory's view and the thread's. Attach it with /ai attach <name>.",
  )
  cleared.clear.starts = 's4'
  attach = said()
  expect(await carriedOn($, world)).toBe('Folding.')
  expect(world.logs.pop()).toBe(
    "Folded into a new session, which is attached to no thread: Session s3 is attached to none now. It holds your memory's view and the thread's. Attach it with /ai attach <name>.",
  )
  expect(cleared.rows).toEqual([WOKE, WOKE])
  expect(world.logs).toEqual([])
  expect(world.compacts).toEqual([])
})

test('what ai says failed beside a thread, as a commit it could not ask for, is logged, and the start and the fold go on', async ($, on) => {
  const uncommitted =
    'ai could not ask for the commit of ~/ai, so what it wrote for this event waits for the next commit: Cannot start ai commit.'
  const world = engine(on, args => {
    const [code, stdout, stderr] = views(args)
    if (sentOf(args) === undefined) return [code, stdout, stderr]
    return said({ ...(JSON.parse(stdout) as object), systemMessage: uncommitted })
  })
  const cleared = clearing(on, world)
  expect((await start($)).additionalContext).toEqual([PROJECT, VIEW])
  expect((await ask($, world)).text).toBe(ASKING)
  await handOff($, world)
  await world.clock.advance(0)
  await world.clock.advance(FLUSH_MS)
  expect(cleared.rows).toEqual([WOKE])
  expect(world.logs).toEqual([
    uncommitted,
    uncommitted,
    uncommitted,
    'Folding.',
    "Folded into a new session. Attached to dev. It holds your memory's view and the thread's.",
    uncommitted,
  ])
})

/** A plugin above ai's that cancels a `/fold` 5 s in, as Esc does, and logs what ai's run beneath answered. */
const CANCELLING: Plugin = {
  name: 'cancel',
  tier: 'prepend',
  register(on) {
    on('command.run', { command: 'fold' }, async ($, e, next) => {
      void next(e).then(
        ({ text }) => $.ui.log(`beneath: ${text}`),
        (err: unknown) => $.ui.log(`beneath threw: ${String(err)}`),
      )
      await $.clock.sleep(5_000)
      return { text: 'Cancelled.' }
    })
  },
}

/** What a `/clear` of your own logs once the new session is attached where the old one is. */
const KEPT = 'This new session stays on dev, with no view of it. To leave the thread: /ai detach.'
/** The start of session `id`, which a `/clear` began in place of `from`, as the plugin sends it; of transcript `path` when known. */
const wentOn = (id: string, from: string, path?: string): Sent => ({
  hook_event_name: 'SessionStart',
  session_id: id,
  ...(path === undefined ? {} : { transcript_path: path }),
  source: 'clear',
  previous_session_id: from,
})
/** The runs of `ai thread hook claude` that sent the start of a session going on from another: each keep's, and a fold's. */
const goneOn = (world: World) => world.calls.filter(argv => sentOf(argv)?.previous_session_id !== undefined)

/**
 * A `/clear` of your own, from session `from` to `to`, as Claude Code tells it: the end of
 * `from` (`session.end`, reason `clear`), then the start of `to`, of transcript `/t/<to>.jsonl`.
 */
async function clearTo($: Engine, from: string, to: string) {
  await $.session.end({ reason: 'clear', sessionId: from, resume: { id: from } })
  current.id = to
  return $.classic.SessionStart({ source: 'clear', session_id: to, transcript_path: `/t/${to}.jsonl` })
}

/**
 * `ai` answering as for a session attached to thread dev, `SESSION`, keeping track as ai does of
 * the thread each session is on (`on`): a start that goes on from a session on a thread attaches
 * the new one there, and one from a session on none answers nothing.
 */
function tracking() {
  const threads = new Map([[SESSION, 'dev']])
  const answer = (args: Call): Answer => {
    const event = sentOf(args)
    if (event?.previous_session_id === undefined) return views(args)
    const thread = threads.get(event.previous_session_id)
    if (thread === undefined) return said()
    threads.set(event.session_id, thread)
    return onDev(event)
  }
  return { on: threads, answer }
}

test('a /clear of your own keeps the new session on the thread, with no view, once the transcripts are flushed', async ($, on) => {
  const world = engine(on, carried)
  const cleared = clearing(on, world)
  await start($, 'resume')
  expect((await clearTo($, SESSION, NEXT)).additionalContext).toEqual([PROJECT])
  expect(world.calls).toEqual([hooked({ hook_event_name: 'SessionEnd', session_id: SESSION, transcript_path: TRANSCRIPT })])
  await world.clock.advance(FLUSH_MS - 1)
  expect(world.calls).toHaveLength(1)
  await world.clock.advance(1)
  expect(world.calls.slice(1)).toEqual([hooked(goingOn('/t/s2.jsonl'))])
  expect(world.limits.slice(1)).toEqual([600_000])
  expect(cleared.rows).toEqual([])
  expect(world.submits).toEqual([])
  expect(world.logs).toEqual([KEPT])
})

test('a /clear of your own in a session on no thread attaches nothing and says nothing', async ($, on) => {
  const world = engine(on, unattached)
  await start($, 'resume')
  expect((await clearTo($, SESSION, NEXT)).additionalContext).toEqual([PROJECT])
  await world.clock.advance(FLUSH_MS)
  expect(goneOn(world)).toEqual([hooked(goingOn('/t/s2.jsonl'))])
  expect(world.logs).toEqual([])
})

test('a /clear of your own logs what failed beside the thread, and why it kept none', async ($, on) => {
  const late = 'ai could not ask for the commit of ~/ai, so what it wrote for this event waits for the next commit: Cannot lock.'
  const lost = 'ai could not attach this session where session s2 is: Cannot lock the threads.'
  let answer = said({ systemMessage: late, hookSpecificOutput: { thread: 'dev' } })
  const world = engine(on, args => (sentOf(args)?.previous_session_id === undefined ? said() : answer))
  await start($, 'resume')
  await clearTo($, SESSION, NEXT)
  await world.clock.advance(FLUSH_MS)
  expect(world.logs).toEqual([KEPT, late])
  answer = said({ systemMessage: lost })
  await clearTo($, NEXT, 's3')
  await world.clock.advance(FLUSH_MS)
  expect(world.logs).toEqual([KEPT, late, lost])
})

test('a /clear keeps a session whose start the plugin never saw, and a start after a /clear whose end it never saw keeps nothing', async ($, on) => {
  const world = engine(on, carried)
  await clearTo($, SESSION, NEXT)
  await world.clock.advance(FLUSH_MS)
  expect(goneOn(world)).toEqual([hooked(goingOn('/t/s2.jsonl'))])
  expect(world.logs).toEqual([KEPT])
  current.id = 's3'
  await $.classic.SessionStart({ source: 'clear', session_id: 's3', transcript_path: '/t/s3.jsonl' })
  await world.clock.advance(FLUSH_MS)
  expect(goneOn(world)).toHaveLength(1)
  expect(world.logs).toEqual([KEPT])
})

/** The start of session `id`, a fork, as the plugin sends it to ai. */
const forkOf = (id: string): Sent => ({
  hook_event_name: 'SessionStart',
  session_id: id,
  transcript_path: `/t/${id}.jsonl`,
  source: 'fork',
})

/** The start of session `id` as a fork: a `/branch` in the same process, or a new process's first session. */
function forkTo($: Engine, id: string) {
  current.id = id
  return $.classic.SessionStart({ source: 'fork', session_id: id, transcript_path: `/t/${id}.jsonl` })
}

test('a session moved to the background stays on the thread, and turns automatic compaction off, once ai answers with it', async ($, on) => {
  const world = engine(on, views)
  expect((await forkTo($, NEXT)).additionalContext).toEqual([PROJECT])
  await world.clock.advance(FLUSH_MS - 1)
  expect(world.calls).toEqual([])
  await world.clock.advance(1)
  expect(world.calls).toEqual([hooked(forkOf(NEXT))])
  expect(world.limits).toEqual([600_000])
  expect(world.logs).toEqual(['This new session stays on dev. To leave the thread: /ai detach.'])
  expect(world.auto.sets).toEqual(['1'])
})

test('a copy beside its session is on no thread, and nothing is said of it but what failed', async ($, on) => {
  let answer = said({ hookSpecificOutput: { told: ['This session is a fork, which ai attaches to no thread.'] } })
  const world = engine(on, () => answer)
  await forkTo($, NEXT)
  await world.clock.advance(FLUSH_MS)
  expect(world.calls).toEqual([hooked(forkOf(NEXT))])
  expect(world.logs).toEqual([])
  const lost = 'ai could not tell whether another session went on in this one: Cannot read the threads.'
  answer = said({ systemMessage: lost })
  await forkTo($, 's3')
  await world.clock.advance(FLUSH_MS)
  answer = [1, '', "'fork' is not a source of SessionStart ai knows.\n"]
  await forkTo($, 's4')
  await world.clock.advance(FLUSH_MS)
  expect(world.logs).toEqual([lost, "ai thread hook failed: 'fork' is not a source of SessionStart ai knows."])
  expect(world.auto.sets).toEqual([])
})

test('/ai in a session moved to the background, before ai is asked, says where it goes', async ($, on) => {
  const world = engine(on, attaching)
  await forkTo($, NEXT)
  await ai($, 'attach dev')
  await world.clock.advance(FLUSH_MS)
  expect(world.calls.filter(argv => sentOf(argv) !== undefined)).toEqual([])
})

test('two /clears in quick succession keep the newest session on the thread: each keep waits for the one before', async ($, on) => {
  const ai = tracking()
  const world = engine(on, ai.answer)
  await start($, 'resume')
  let release = () => {}
  const slow = new Promise<void>(go => (release = go))
  world.running.holds = args => (sentOf(args)?.session_id === NEXT && sentOf(args)?.source === 'clear' ? slow : undefined)
  await clearTo($, SESSION, NEXT)
  await world.clock.advance(500)
  await clearTo($, NEXT, 's3')
  // ai keeps s2 past the flush of s3's transcript; the keep of s3 waits for it, so s2 is on dev first.
  await world.clock.advance(FLUSH_MS)
  expect(goneOn(world)).toEqual([hooked(goingOn('/t/s2.jsonl'))])
  release()
  await world.clock.advance(0)
  expect(goneOn(world)).toEqual([hooked(goingOn('/t/s2.jsonl')), hooked(wentOn('s3', NEXT, '/t/s3.jsonl'))])
  expect(ai.on.get('s3')).toBe('dev')
  // Said once, of the session that is this one now.
  expect(world.logs).toEqual([KEPT])
})

test("a /clear of your own while a fold builds the view is kept, and the fold's own /clear is the fold's alone", async ($, on) => {
  const ai = tracking()
  const world = engine(on, ai.answer)
  const cleared = clearing(on, world)
  await start($, 'resume')
  expect((await ask($, world)).text).toBe(ASKING)
  await world.clock.advance(0)
  await $.turn.start({ text: REQUEST, turnId: HANDOFF_TURN })
  let built = () => {}
  world.spawning.holds = new Promise<void>(go => (built = go))
  const ended = complete($, WROTE)
  await world.clock.advance(FLUSH_MS)
  expect(world.spawns).toEqual([hooked(FOLD), hooked(FOLD)])
  // Yours, while ai builds the view.
  await clearTo($, SESSION, NEXT)
  world.spawning.holds = undefined
  // The fold's own, from s2 to s3, telling the end of s2 and the start of s3 while it runs.
  let done = () => {}
  cleared.clear.starts = 's3'
  cleared.clear.holds = new Promise<void>(go => (done = go))
  built()
  await ended
  await world.clock.advance(0)
  expect(cleared.order).toEqual([['/clear', world.calls.length]])
  await $.session.end({ reason: 'clear', sessionId: NEXT, resume: { id: NEXT } })
  await $.classic.SessionStart({ source: 'clear', session_id: 's3', transcript_path: '/t/s3.jsonl' })
  done()
  await world.clock.advance(0)
  await world.clock.advance(FLUSH_MS)
  // The keep of s2 first, then the fold's s3, which goes on from the session it built the view of.
  expect(goneOn(world)).toEqual([hooked(goingOn('/t/s2.jsonl')), hooked(wentOn('s3', SESSION, '/t/s3.jsonl'))])
  expect([ai.on.get(NEXT), ai.on.get('s3')]).toEqual(['dev', 'dev'])
  expect(world.logs).toEqual([
    'Folding.',
    "Folded into a new session. Attached to dev. It holds your memory's view and the thread's.",
  ])
})

test("a fold's own /clear whose start arrives after the /clear has returned is not kept, and a /clear of your own after it is", async ($, on) => {
  const ai = tracking()
  const world = engine(on, ai.answer)
  clearing(on, world)
  await start($, 'resume')
  expect(await carriedOn($, world)).toBe('Folding.')
  expect(world.logs).toEqual([
    "Folded into a new session. Attached to dev. It holds your memory's view and the thread's.",
  ])
  // The fold's own, told only now: the end of s1 and the start of s2, after `/clear` has returned.
  await clearTo($, SESSION, NEXT)
  await world.clock.advance(FLUSH_MS)
  expect(goneOn(world)).toHaveLength(1)
  expect(world.logs).toHaveLength(1)
  // Yours, from s2: kept, as the fold's was not.
  await clearTo($, NEXT, 's3')
  await world.clock.advance(FLUSH_MS)
  expect(goneOn(world)).toHaveLength(2)
  expect(ai.on.get('s3')).toBe('dev')
  expect(world.logs.slice(1)).toEqual([KEPT])
})

test('/ai attach, new or detach in the new session before its keep drops the keep: you said where it goes', async ($, on) => {
  const world = engine(on, args => (sub(args) === 'new' ? [0, '', ''] : attaching(args)))
  await start($, 'resume')
  for (const [from, to, command] of [
    [SESSION, NEXT, 'attach other'],
    [NEXT, 's3', 'new other'],
    ['s3', 's4', 'detach'],
  ] as const) {
    await clearTo($, from, to)
    await world.clock.advance(FLUSH_MS - 1)
    await ai($, command)
    await world.clock.advance(1)
    expect(goneOn(world)).toEqual([])
  }
  expect(world.logs).toEqual([])
  // A /clear with no /ai after it is kept as before.
  await clearTo($, 's4', 's5')
  await world.clock.advance(FLUSH_MS)
  expect(goneOn(world)).toEqual([hooked(wentOn('s5', 's4', '/t/s5.jsonl'))])
  expect(world.logs).toEqual([KEPT])
})

test(
  'cancelling /fold stops ai thread hook and asks for no handoff',
  { plugins: [CANCELLING] },
  async ($, on) => {
    const world = engine(on, views)
    world.spawning.hangs = true
    await start($, 'resume')
    const ran = fold($)
    await world.clock.advance(FLUSH_MS)
    expect(world.spawns).toEqual([hooked(FOLD)])
    expect(world.killed).toEqual([])
    await world.clock.advance(5_000)
    expect((await ran).text).toBe('Cancelled.')
    await world.clock.advance(0)
    expect(world.logs).toEqual(['beneath: Not folded: cancelled.'])
    expect(world.killed).toEqual([hooked(FOLD)])
    expect(world.calls).toEqual([hooked(FOLD)])
    expect(world.reads).toEqual([])
    expect(world.submits).toEqual([])
    expect(world.compacts).toEqual([])
    expect(await compact($)).toEqual(NATIVE)
  },
)

test('/compact and auto-compaction stay Claude Code’s, without ai thread', async ($, on) => {
  const world = engine(on, () => [0, VIEW, ''])
  await start($, 'resume')
  expect(await compact($, 'manual')).toEqual(NATIVE)
  expect(await compact($, 'auto')).toEqual(NATIVE)
  expect(world.compacts).toEqual(['manual', 'auto'])
  expect(world.calls).toEqual([])
})

test('/fold in an unattached session compacts it into the memory and the handoff, once', async ($, on) => {
  const MEMORY = '# Memory\n\nYou are awake.\n'
  const world = engine(on, args => {
    const event = sentOf(args)
    return sub(args) === 'view' ? [0, MEMORY, ''] : event !== undefined ? onNone(event) : said()
  })
  const cleared = clearing(on, world)
  await start($, 'resume')
  expect(await carriedOn($, world)).toBe('Folding.')
  expect(world.calls).toEqual([
    hooked(FOLD),
    hooked(FOLD),
    ['ai', 'view', '--whole', ...ALL_ARGS],
  ])
  expect(world.compacts).toEqual(['/compact'])
  expect(cleared.order).toEqual([])
  expect(await compact($)).toEqual([
    { role: 'user', text: MEMORY, toolUses: [] },
    { role: 'assistant', text: HANDOFF, toolUses: [] },
  ])
  expect(await compact($)).toEqual(NATIVE)
  expect(world.compacts).toEqual(['/compact', 'manual'])
  expect(world.logs).toEqual([])
})

test('/fold folds nothing and says why when ai fails or the thread is empty; a build that fails first asks for no handoff', async ($, on) => {
  let answer = said({ systemMessage: "ai could not build the thread's view: Failed 12: empty reply" })
  const world = engine(on, args => (sub(args) === 'view' ? [1, '', 'memory locked\n'] : answer))
  await start($, 'resume')
  expect(await folded($, world)).toBe("Not folded: ai could not build the thread's view: Failed 12: empty reply")
  answer = [2, '', "error: unrecognized subcommand 'hook'\n"]
  expect(await folded($, world)).toBe("Not folded: ai thread hook failed: error: unrecognized subcommand 'hook'")
  answer = [0, '{"hookSpecificOutput":', '']
  expect(await folded($, world)).toBe('Not folded: ai thread hook answered what the plugin cannot read: {"hookSpecificOutput":')
  expect(world.submits).toEqual([])
  answer = onNone(FOLD)
  expect(await folded($, world)).toBe('Not folded: memory locked')
  answer = onDev(FOLD, '')
  expect(await folded($, world)).toBe('Not folded: the thread holds nothing yet.')
  expect(world.submits).toHaveLength(1)
  answer = onDev(FOLD)
  expect(await folded($, world)).toBe('Not folded: memory locked')
  expect(world.compacts).toEqual([])
  expect(await compact($)).toEqual(NATIVE)
  expect(world.logs).toEqual([])
})

test('a new session of a thread starts with its view', async ($, on) => {
  const world = engine(on, views)
  const result = await start($)
  expect(result.additionalContext).toEqual([PROJECT, VIEW])
  expect(world.calls).toEqual([hooked(STARTUP)])
  expect(world.logs).toEqual([])
})

test('a resumed, cleared, unattached or empty session starts as it would', async ($, on) => {
  let answer = onDev(STARTUP)
  const world = engine(on, () => answer)
  expect((await start($, 'resume')).additionalContext).toEqual([PROJECT])
  expect((await start($, 'clear')).additionalContext).toEqual([PROJECT])
  expect(world.calls).toEqual([])
  answer = said()
  expect((await start($)).additionalContext).toEqual([PROJECT])
  answer = onDev(STARTUP, '')
  expect((await start($)).additionalContext).toEqual([PROJECT])
  expect(world.calls).toEqual([hooked(STARTUP), hooked(STARTUP)])
  expect(world.logs).toEqual([])
})

test('a failed seed starts without the view and says why', async ($, on) => {
  const failed = "ai could not build the thread's view, so this session starts without it: no claude on PATH"
  let answer = said({ systemMessage: failed })
  const world = engine(on, () => answer)
  expect((await start($)).additionalContext).toEqual([PROJECT])
  answer = [1, '', "Cannot read the hook's input.\n"]
  expect((await start($)).additionalContext).toEqual([PROJECT])
  expect(world.logs).toEqual([failed, "ai thread hook failed: Cannot read the hook's input."])
})

/** The turn's end of session `SESSION`, its sync run to its end. */
async function stopped($: Engine, world: World) {
  await stop($)
  await world.clock.advance(FLUSH_MS)
}

test('Claude Code coming up registers the commands and leaves automatic compaction as it is', async ($, on) => {
  const world = engine(on, views)
  const commands: string[] = []
  on('command.register', (_$, e) => {
    commands.push(e.name)
    return { value: { command: e.name } }
  })
  on('session.start', (_$, e) => ({ cwd: e.cwd }))
  expect(await $.session.start({ cwd: '/repo', surface: 'terminal', isInteractive: true })).toEqual({ cwd: '/repo' })
  expect(commands).toEqual(['fold', 'ai', 'recall', 'catch-me-up', 'pair', 'reply'])
  expect(world.auto.sets).toEqual([])
  expect(world.logs).toEqual([])
})

test('a new session of a thread starts with automatic compaction off, whether the settings are silent or turn it off', async ($, on) => {
  const world = engine(on, views)
  world.auto.held = false
  await start($)
  expect(world.auto.sets).toEqual(['1'])
  await ai($, 'detach')
  world.auto.held = undefined
  await start($)
  expect(world.auto.sets).toEqual(['1', undefined, '1'])
  expect(world.logs).toEqual([])
})

test('a resumed session asks ai whether it is on a thread, and has automatic compaction off when it is', async ($, on) => {
  const world = engine(on, views)
  await start($, 'resume')
  expect(world.resumed.asked).toEqual([hooked({ ...STARTUP, source: 'resume' })])
  expect(world.auto.sets).toEqual([])
  world.resumed.answer = onDev({ ...STARTUP, source: 'resume' })
  expect((await start($, 'resume')).additionalContext).toEqual([PROJECT])
  expect(world.auto.sets).toEqual(['1'])
  expect(world.logs).toEqual([])
})

test('a session on no thread leaves automatic compaction as it is, from its start to its end', async ($, on) => {
  const world = engine(on, unattached)
  await start($)
  await stopped($, world)
  await clearTo($, SESSION, NEXT)
  await world.clock.advance(FLUSH_MS)
  await $.session.end({ reason: 'other', sessionId: NEXT, resume: { id: NEXT } })
  expect(world.auto.sets).toEqual([])
  expect(world.logs).toEqual([])
})

test('a session of a thread whose settings turn automatic compaction on keeps it, and detaching it changes nothing', async ($, on) => {
  const world = engine(on, attaching)
  world.auto.held = true
  await start($)
  await ai($, 'detach')
  expect(world.auto.sets).toEqual([])
  expect(world.logs).toEqual([])
})

test('/ai attach and new turn automatic compaction off from then on, and /ai detach puts back what was there', async ($, on) => {
  const world = engine(on, args => (sentOf(args) === undefined ? attaching(args) : said()))
  await start($)
  await ai($, 'attach dev')
  expect(world.auto.variable).toBe('1')
  await ai($, 'attach other')
  expect(world.auto.sets).toEqual(['1'])
  await ai($, 'detach')
  expect(world.auto.sets).toEqual(['1', undefined])
  world.auto.variable = '0'
  await ai($, 'new dev')
  expect(world.auto.variable).toBe('1')
  await ai($, 'detach')
  expect(world.auto.variable).toBe('0')
  expect(world.logs).toEqual([])
})

test('an /ai attach or detach that fails leaves automatic compaction as it is', async ($, on) => {
  const world = engine(on, args => (sub(args) === 'attach' || sub(args) === 'detach' ? [1, '', 'locked\n'] : unattached(args)))
  await start($)
  await ai($, 'attach dev')
  expect(world.auto.sets).toEqual([])
  world.resumed.answer = onDev({ ...STARTUP, source: 'resume' })
  await start($, 'resume')
  await ai($, 'detach')
  expect(world.auto.sets).toEqual(['1'])
})

test('a turn’s end that finds the session attached or detached outside /ai turns automatic compaction off or back', async ($, on) => {
  let answer = said()
  const world = engine(on, () => answer)
  await start($)
  answer = onDev({ ...STARTUP, hook_event_name: 'Stop' })
  await stopped($, world)
  await stopped($, world)
  expect(world.auto.sets).toEqual(['1'])
  answer = said()
  await stopped($, world)
  expect(world.auto.sets).toEqual(['1', undefined])
  expect(world.logs).toEqual([])
})

test('a failure that names no thread leaves automatic compaction as it is, until a turn’s end names one', async ($, on) => {
  let answer = said({ systemMessage: 'no view' })
  const world = engine(on, () => answer)
  await start($)
  expect(world.auto.sets).toEqual([])
  answer = onDev({ ...STARTUP, hook_event_name: 'Stop' })
  await stopped($, world)
  answer = said({ systemMessage: 'store locked' })
  await stopped($, world)
  expect(world.auto.sets).toEqual(['1'])
  expect(world.logs).toEqual(['no view', 'store locked'])
})

test('a /clear leaves automatic compaction off, and a new session kept on no thread gets it back as its first turn ends', async ($, on) => {
  const { on: threads, answer } = tracking()
  const world = engine(on, args => {
    const event = sentOf(args)
    return event?.hook_event_name === 'Stop' && !threads.has(event.session_id) ? said() : answer(args)
  })
  await start($)
  await clearTo($, SESSION, NEXT)
  await world.clock.advance(FLUSH_MS)
  expect(world.auto.sets).toEqual(['1'])
  threads.delete(NEXT)
  await clearTo($, NEXT, 's3')
  await world.clock.advance(FLUSH_MS)
  expect(world.auto.sets).toEqual(['1'])
  await $.classic.Stop({ session_id: 's3', transcript_path: '/t/s3.jsonl', stop_hook_active: false })
  await world.clock.advance(FLUSH_MS)
  expect(world.auto.sets).toEqual(['1', undefined])
})

test('a fork, or a session on no thread resumed in place of one on a thread, gets automatic compaction back', async ($, on) => {
  const world = engine(on, views)
  await start($)
  current.id = 'f1'
  await $.classic.SessionStart({ source: 'fork', session_id: 'f1', transcript_path: '/t/f1.jsonl' })
  expect(world.auto.sets).toEqual(['1', undefined])
  expect(world.calls).toEqual([hooked(STARTUP)])
  current.id = SESSION
  world.resumed.answer = onDev({ ...STARTUP, source: 'resume' })
  await start($, 'resume')
  expect(world.auto.sets).toEqual(['1', undefined, '1'])
  current.id = NEXT
  world.resumed.answer = said()
  await $.classic.SessionStart({ source: 'resume', session_id: NEXT, transcript_path: '/t/s2.jsonl' })
  expect(world.auto.sets).toEqual(['1', undefined, '1', undefined])
})

test('a turn’s end told after another session took the place of its own changes nothing', async ($, on) => {
  const world = engine(on, views)
  await start($, 'resume')
  await stop($)
  current.id = NEXT
  await $.classic.SessionStart({ source: 'resume', session_id: NEXT, transcript_path: '/t/s2.jsonl' })
  await world.clock.advance(FLUSH_MS)
  expect(world.calls).toEqual([hooked({ hook_event_name: 'Stop', session_id: SESSION, transcript_path: TRANSCRIPT })])
  expect(world.auto.sets).toEqual([])
})

test('a session of a thread the engine keeps automatic compaction on in says why once, and starts as it would', async ($, on) => {
  const world = engine(on, attaching)
  world.auto.answer = () => ({ value: { deny: 'your organization manages this variable' } })
  expect((await start($)).additionalContext).toEqual([PROJECT, VIEW])
  await stopped($, world)
  expect(world.auto.sets).toEqual(['1'])
  await ai($, 'detach')
  expect(world.auto.sets).toEqual(['1'])
  expect(world.logs).toEqual(['Automatic compaction stays on: your organization manages this variable'])
})

test('a refused switch for automatic compaction says why, and the session starts as it would', async ($, on) => {
  const world = engine(on, views)
  world.auto.answer = () => ({ deny: 'not from a plugin' })
  expect((await start($)).additionalContext).toEqual([PROJECT, VIEW])
  expect(world.logs.length).toBe(1)
  expect(world.logs[0]).toMatch(/^Automatic compaction stays on: .*not from a plugin/)
})

test('a session whose settings cannot be read keeps automatic compaction on, says why, and starts as it would', async ($, on) => {
  const world = engine(on, views)
  world.auto.fails = true
  expect((await start($)).additionalContext).toEqual([PROJECT, VIEW])
  expect(world.auto.sets).toEqual([])
  expect(world.logs.length).toBe(1)
  expect(world.logs[0]).toMatch(/^Automatic compaction stays on: ./)
})

test('an /ai detach whose switch back is refused says that automatic compaction stays off, and why', async ($, on) => {
  const world = engine(on, attaching)
  await start($)
  world.auto.answer = () => ({ value: { deny: 'your organization manages this variable' } })
  await ai($, 'detach')
  expect(world.logs).toEqual(['Automatic compaction stays off: your organization manages this variable'])
})

test('a subagent compacts natively, leaving the view /fold built for the main conversation', async ($, on) => {
  const world = engine(on, unattached)
  await start($, 'resume')
  expect(await folded($, world)).toBe('Folding.')
  await $.session.compact({ trigger: 'auto', agentId: 'a1', messages: [] })
  expect(world.compacts).toEqual(['/compact', 'auto'])
  expect(await compact($)).toEqual([
    { role: 'user', text: WOKE, toolUses: [] },
    { role: 'assistant', text: HANDOFF, toolUses: [] },
  ])
})

test('a handoff turn that is stopped, refused, fails or writes nothing folds nothing and says why', async ($, on) => {
  const world = engine(on, carried)
  clearing(on, world)
  await start($, 'resume')
  const ends: Ended[] = [
    { reason: 'aborted', answer: '' },
    { reason: 'refusal', answer: '' },
    { reason: 'error', answer: '' },
    { reason: 'answer', answer: ' \n' },
  ]
  const said: (string | undefined)[] = []
  for (const end of ends) said.push(await folded($, world, end))
  expect(said).toEqual([
    'Not folded: the handoff was stopped, so this session is as it was.',
    'Not folded: the model refused to write the handoff, so this session is as it was.',
    'Not folded: the handoff turn failed, so this session is as it was.',
    'Not folded: the handoff turn ended with no answer, so this session is as it was.',
  ])
  expect(world.calls).toEqual(Array(4).fill([hooked(FOLD), lookup(ALL_ARGS)]).flat())
  expect(world.logs).toEqual([])
  expect(await carriedOn($, world)).toBe('Folding.')
})

test('a refused request for a handoff folds nothing and says why', async ($, on) => {
  const world = engine(on, carried)
  await start($, 'resume')
  world.submitting.drop = 'a Stop stands'
  expect((await ask($, world)).text).toBe(ASKING)
  await world.clock.advance(0)
  expect(world.logs).toEqual([
    'Not folded: the request for a handoff was refused (a Stop stands), so this session is as it was.',
  ])
  world.submitting.drop = undefined
  expect((await ask($, world)).text).toBe(ASKING)
})

test('/fold while a fold runs is under way; a request whose turn never came is asked again', async ($, on) => {
  const world = engine(on, carried)
  clearing(on, world)
  await start($, 'resume')
  expect((await ask($, world)).text).toBe(ASKING)
  await world.clock.advance(0)
  expect((await ask($, world)).text).toBe(ASKING)
  await world.clock.advance(0)
  expect(world.submits).toHaveLength(2)
  await $.turn.start({ text: REQUEST, turnId: HANDOFF_TURN })
  const ended = complete($, WROTE)
  await world.clock.advance(0)
  expect((await fold($)).text).toBe('Not folded: a fold is under way.')
  await world.clock.advance(FLUSH_MS)
  await ended
  expect(world.logs).toEqual(['Folding.'])
})

test('a turn other than the handoff’s folds nothing', async ($, on) => {
  const world = engine(on, carried)
  await start($, 'resume')
  expect((await ask($, world)).text).toBe(ASKING)
  await world.clock.advance(0)
  await $.turn.start({ text: 'Something else.', turnId: 't0' })
  await $.turn.complete({ turnId: 't0', durationMs: 1, isAborted: false, answer: 'Done.', reason: 'answer' })
  await $.turn.start({ text: REQUEST, turnId: 'a1', agentId: 'a1' })
  await $.turn.complete({ turnId: 'a1', agentId: 'a1', durationMs: 1, isAborted: false, answer: 'Done.', reason: 'answer' })
  await world.clock.advance(FLUSH_MS)
  expect(world.calls).toEqual([hooked(FOLD), lookup(ALL_ARGS)])
  expect(world.logs).toEqual([])
})

const DIRECTION = 'carry on with  the fix pass, $& and all'

test('/fold with a direction asks for a handoff aimed at it, then starts the new session on it as your words', async ($, on) => {
  const world = engine(on, carried)
  const cleared = clearing(on, world)
  await start($, 'resume')
  expect(await carriedOn($, world, ` ${DIRECTION} `)).toBe('Folding.')
  expect(world.submits).toEqual([
    { text: `${REQUEST} Next: ${DIRECTION}`, context: undefined, origin: OWN },
    { text: DIRECTION, context: undefined, origin: OWN },
  ])
  expect(cleared.rows).toEqual([WOKE])
  expect(world.logs).toEqual(["Folded into a new session. Attached to dev. It holds your memory's view and the thread's."])
})

test('a direction the new session cannot start on is left in the prompt box, and says why', async ($, on) => {
  let attach = onDev(goingOn())
  const world = engine(on, args => (sentOf(args)?.previous_session_id !== undefined ? attach : views(args)))
  const cleared = clearing(on, world)
  const fills = box(on)
  await start($, 'resume')

  cleared.append.deny = 'no notes here'
  expect(await carriedOn($, world, DIRECTION)).toBe('Folding.')
  expect(world.logs.splice(0)[1]).toBe('Not started on your direction: the new session holds no view. Your direction is in the prompt box.')

  cleared.append.deny = undefined
  cleared.clear.starts = 's3'
  attach = [1, '', 'Cannot lock the threads.\n']
  expect(await carriedOn($, world, DIRECTION)).toBe('Folding.')
  expect(world.logs.splice(0)[1]).toBe('Not started on your direction: it is attached to no thread. Your direction is in the prompt box.')

  cleared.clear.starts = 's4'
  attach = onDev(goingOn())
  expect(await folded($, world, WROTE, DIRECTION)).toBe('Folding.')
  world.submitting.drop = 'a Stop stands'
  await world.clock.advance(FLUSH_MS)
  expect(world.logs.splice(0)[1]).toBe('Not started on your direction: a Stop stands. Your direction is in the prompt box.')
  expect(fills).toEqual(Array(3).fill({ text: DIRECTION, mode: 'replace' }))
  expect(world.submits.map(s => s.text)).toEqual([
    `${REQUEST} Next: ${DIRECTION}`,
    `${REQUEST} Next: ${DIRECTION}`,
    `${REQUEST} Next: ${DIRECTION}`,
    DIRECTION,
  ])
})

test('a direction that begins with / is left in the prompt box for you to send, a command or not', async ($, on) => {
  const world = engine(on, carried)
  const cleared = clearing(on, world)
  const fills = box(on)
  await start($, 'resume')
  for (const [n, direction] of ['/recall the pi reader', '/etc/nixos no longer builds'].entries()) {
    cleared.clear.starts = `n${n}`
    expect(await carriedOn($, world, direction)).toBe('Folding.')
    expect(world.logs.splice(0)[1]).toBe(
      'Not started on your direction: it begins with /, and Claude Code takes no such text from a plugin. Your direction is in the prompt box.',
    )
    expect(fills.splice(0)).toEqual([{ text: direction, mode: 'replace' }])
    expect(world.submits.splice(0).map(s => s.text)).toEqual([`${REQUEST} Next: ${direction}`])
  }
})

test('a direction left where no prompt box takes it is named in the log', async ($, on) => {
  const world = engine(on, carried)
  const cleared = clearing(on, world)
  box(on, () => ({ isFilled: false, refusal: 'no_composer' }))
  await start($, 'resume')
  cleared.append.deny = 'no notes here'
  expect(await carriedOn($, world, DIRECTION)).toBe('Folding.')
  expect(world.logs.at(-1)).toBe(`Not started on your direction: the new session holds no view. The prompt box would not take your direction, which was: ${DIRECTION}`)
})

const BACK = 'Your direction is in the prompt box.'

test('a /fold whose first build fails hands its direction back; a bare one fills nothing', async ($, on) => {
  const why = "ai could not build the thread's view: Cannot commit ~/ai/projects/repo: index.lock exists"
  const world = engine(on, () => said({ systemMessage: why }))
  const fills = box(on)
  await start($, 'resume')
  expect((await ask($, world, ` ${DIRECTION} `)).text).toBe(`Not folded: ${why}. ${BACK}`)
  expect((await ask($, world)).text).toBe(`Not folded: ${why}`)
  expect(fills).toEqual([{ text: DIRECTION, mode: 'replace' }])
  expect(world.submits).toEqual([])
})

test('a direction handed back goes after what you typed since, and is written out whole where no box takes it', async ($, on) => {
  const world = engine(on, () => said({ systemMessage: 'Failed.' }))
  const filling = { takes: true }
  const fills = box(on, () => (filling.takes ? { isFilled: true } : { isFilled: false, refusal: 'dialog' }), {
    text: 'my own draft',
  })
  await start($, 'resume')
  expect((await ask($, world, DIRECTION)).text).toBe(`Not folded: Failed. ${BACK}`)
  expect(fills).toEqual([{ text: `\n\n${DIRECTION}`, mode: 'append' }])
  filling.takes = false
  expect((await ask($, world, DIRECTION)).text).toBe(
    `Not folded: Failed. The prompt box would not take your direction, which was: ${DIRECTION}`,
  )
})

test('cancelling /fold with a direction hands it back', { plugins: [CANCELLING] }, async ($, on) => {
  const world = engine(on, views)
  const fills = box(on)
  world.spawning.hangs = true
  await start($, 'resume')
  const ran = fold($, DIRECTION)
  await world.clock.advance(FLUSH_MS + 5_000)
  expect((await ran).text).toBe('Cancelled.')
  await world.clock.advance(0)
  expect(world.logs).toEqual([`beneath: Not folded: cancelled. ${BACK}`])
  expect(fills).toEqual([{ text: DIRECTION, mode: 'replace' }])
})

test('/fold with a direction while a fold runs, or when ai gives no instructions for the handoff, hands the direction back', async ($, on) => {
  const old = { ai: false }
  const world = engine(on, args => {
    const event = sentOf(args)
    return old.ai && event?.hook_event_name === 'Fold' ? onDev(event, VIEW, '') : carried(args)
  })
  clearing(on, world)
  const fills = box(on)
  await start($, 'resume')
  expect((await ask($, world)).text).toBe(ASKING)
  await world.clock.advance(0)
  await $.turn.start({ text: REQUEST, turnId: HANDOFF_TURN })
  const ended = complete($, WROTE)
  await world.clock.advance(0)
  expect((await fold($, DIRECTION)).text).toBe(`Not folded: a fold is under way. ${BACK}`)
  await world.clock.advance(FLUSH_MS)
  await ended
  await world.clock.advance(FLUSH_MS)
  expect(world.logs).toEqual([
    'Folding.',
    "Folded into a new session. Attached to dev. It holds your memory's view and the thread's.",
  ])

  old.ai = true
  expect((await ask($, world, DIRECTION)).text).toBe(
    `Not folded: ai gave no instructions for the handoff, as an ai older than this plugin does. Upgrade ai, then fold again. ${BACK}`,
  )
  expect(fills).toEqual(Array(2).fill({ text: DIRECTION, mode: 'replace' }))
  expect(world.submits.map(s => s.text)).toEqual([REQUEST])
})

test('a refused request for a handoff with a direction hands the direction back', async ($, on) => {
  const world = engine(on, carried)
  const fills = box(on)
  await start($, 'resume')
  world.submitting.drop = 'a Stop stands'
  expect((await ask($, world, DIRECTION)).text).toBe(ASKING)
  await world.clock.advance(0)
  expect(world.logs).toEqual([
    `Not folded: the request for a handoff was refused (a Stop stands), so this session is as it was. ${BACK}`,
  ])
  expect(fills).toEqual([{ text: DIRECTION, mode: 'replace' }])
})

test('a handoff turn with a direction that writes no handoff hands the direction back', async ($, on) => {
  const world = engine(on, carried)
  clearing(on, world)
  const fills = box(on)
  await start($, 'resume')
  const ends: Ended[] = [
    { reason: 'aborted', answer: '' },
    { reason: 'refusal', answer: '' },
    { reason: 'error', answer: '' },
    { reason: 'answer', answer: ' \n' },
  ]
  const said: (string | undefined)[] = []
  for (const end of ends) said.push(await folded($, world, end, DIRECTION))
  expect(said).toEqual([
    `Not folded: the handoff was stopped, so this session is as it was. ${BACK}`,
    `Not folded: the model refused to write the handoff, so this session is as it was. ${BACK}`,
    `Not folded: the handoff turn failed, so this session is as it was. ${BACK}`,
    `Not folded: the handoff turn ended with no answer, so this session is as it was. ${BACK}`,
  ])
  expect(fills).toEqual(Array(4).fill({ text: DIRECTION, mode: 'replace' }))
})

test('a fold with a direction that fails after its handoff hands the direction back: the view, the clear', async ($, on) => {
  let view: Answer = [1, '', 'memory locked\n']
  const world = engine(on, args => (sub(args) === 'view' ? view : carried(args)))
  const cleared = clearing(on, world)
  const fills = box(on)
  await start($, 'resume')
  expect(await folded($, world, WROTE, DIRECTION)).toBe(`Not folded: memory locked. ${BACK}`)

  view = [0, WOKE, '']
  cleared.clear.fails = true
  expect(await carriedOn($, world, DIRECTION)).toBe('Folding.')
  expect(world.logs.pop()).toMatch(/^Not folded: \/clear failed, so this session is as it was\. .+ Your direction is in the prompt box\.$/)
  cleared.clear.fails = false
  cleared.clear.starts = SESSION
  expect(await carriedOn($, world, DIRECTION)).toBe('Folding.')
  expect(world.logs.pop()).toBe(`Not folded: /clear started no new session, so this session is as it was. ${BACK}`)
  expect(fills).toEqual(Array(3).fill({ text: DIRECTION, mode: 'replace' }))
  expect(world.submits.map(s => s.text)).toEqual(Array(3).fill(`${REQUEST} Next: ${DIRECTION}`))
  expect(world.logs).toEqual([])
})

test('a /compact that fails in an unattached session hands the direction back', async ($, on) => {
  const world = engine(on, unattached)
  const fills = box(on)
  await start($, 'resume')
  world.compacting.fails = true
  expect(await folded($, world, WROTE, DIRECTION)).toBe('Folding.')
  await world.clock.advance(0)
  expect(world.logs).toHaveLength(1)
  expect(world.logs[0]).toMatch(/^Not folded: \/compact failed\. .+ Your direction is in the prompt box\.$/)
  expect(fills).toEqual([{ text: DIRECTION, mode: 'replace' }])
  expect(world.submits.map(s => s.text)).toEqual([`${REQUEST} Next: ${DIRECTION}`])
})

test('/fold with a direction in an unattached session compacts it, then starts on the direction', async ($, on) => {
  const world = engine(on, unattached)
  await start($, 'resume')
  expect(await folded($, world, WROTE, DIRECTION)).toBe('Folding.')
  expect(world.compacts).toEqual(['/compact'])
  expect(world.submits.map(s => s.text)).toEqual([`${REQUEST} Next: ${DIRECTION}`, DIRECTION])
})

test('/ai attach and detach run ai thread with the session and show its answer', async ($, on) => {
  const world = engine(on, args =>
    sub(args) === 'detach' ? [1, '', 'This session is not attached to a thread.\n'] : attaching(args),
  )
  await start($)
  expect((await ai($, 'attach dev')).text).toBe('Attached to dev. Renaming this session repo.dev.')
  expect((await ai($, ' detach ')).text).toBe('This session is not attached to a thread.')
  expect((await ai($, 'attach')).text).toMatch(/^Usage/)
  expect((await ai($, 'fold')).text).toMatch(/^Usage/)
  expect(world.calls).toEqual([
    hooked(STARTUP),
    ['ai', 'thread', 'attach', 'dev', ...ALL_ARGS],
    ['ai', 'thread', 'session-name', 'dev'],
    ['ai', 'thread', 'detach', ...ALL_ARGS],
  ])
  await world.clock.advance(0)
  expect(world.renames).toEqual(['repo.dev'])
})

test('/ai attach names the session by the thread’s address once its own run has returned', async ($, on) => {
  const world = engine(on, attaching)
  await start($)
  expect((await ai($, 'attach dev')).text).toBe('Attached to dev. Renaming this session repo.dev.')
  expect(world.renames).toEqual([])
  await world.clock.advance(0)
  expect(world.renames).toEqual(['repo.dev'])
  expect(world.logs).toEqual([])
})

test('/ai detach detaches, then has Claude Code name the session from its conversation', async ($, on) => {
  const world = engine(on, attaching)
  await start($)
  expect((await ai($, 'detach')).text).toBe('Detached from dev. Renaming this session from its conversation.')
  await world.clock.advance(0)
  expect(world.renames).toEqual([''])
})

test('/ai attach renames nothing when attaching or naming fails, and says why', async ($, on) => {
  const world = engine(on, args =>
    args[2] === 'taken'
      ? [1, '', 'No thread taken in this project. Create it: ai thread new taken\n']
      : sub(args) === 'session-name'
        ? [1, '', 'Claude Code cuts a session’s name at 200 characters, and repo.dev has 201.\n']
        : attaching(args),
  )
  await start($)
  expect((await ai($, 'attach taken')).text).toBe('No thread taken in this project. Create it: ai thread new taken')
  expect((await ai($, 'attach dev')).text).toBe(
    'Attached to dev. Not renamed: Claude Code cuts a session’s name at 200 characters, and repo.dev has 201.',
  )
  await world.clock.advance(0)
  expect(world.renames).toEqual([])
  expect(world.calls).toEqual([
    hooked(STARTUP),
    ['ai', 'thread', 'attach', 'taken', ...ALL_ARGS],
    ['ai', 'thread', 'attach', 'dev', ...ALL_ARGS],
    ['ai', 'thread', 'session-name', 'dev'],
  ])
})

test('a /rename that fails after /ai attach is logged', async ($, on) => {
  const world = engine(on, attaching)
  world.renaming.fails = true
  await start($)
  await ai($, 'attach dev')
  await world.clock.advance(0)
  expect(world.renames).toEqual([])
  expect(world.logs).toEqual([expect.stringMatching(/^ai: \/rename repo\.dev failed: /)])
})

test('/ai alone prints its usage and runs nothing', async ($, on) => {
  const world = engine(on, views)
  await start($, 'resume')
  expect((await ai($, '')).text).toBe('Usage: /ai new <name> | /ai attach <name> | /ai detach')
  expect((await ai($, '  ')).text).toMatch(/^Usage: \/ai new/)
  expect(world.calls).toEqual([])
})

test('/reply is a command that runs mid-turn', async ($, on) => {
  const specs: CommandSpec[] = []
  on('command.register', async (_$, e) => {
    specs.push(e)
    return { value: { command: e.name } }
  })
  on('session.start', async (_$, e) => ({ cwd: e.cwd }))
  await $.session.start({ cwd: '/repo', surface: 'terminal', isInteractive: true })
  const spec = specs.find(s => s.name === 'reply')
  expect(spec?.immediate).toBe(true)
})

test('/reply puts the answer ai thread reply quotes into the prompt box at the cursor, then a line to answer on', async ($, on) => {
  const QUOTED = '> The docs fork is done.\n>\n> It added a section.\n\n> The tests fork is done too.\n'
  const world = engine(on, () => [0, QUOTED, ''])
  const fills = box(on)
  selecting(on)
  await start($, 'resume')
  expect((await reply($)).text).toBeUndefined()
  expect((await reply($, ' -2#1 ')).text).toBeUndefined()
  expect((await reply($, '--help')).text).toBeUndefined()
  expect((await reply($, '595  -1\t597#2 ')).text).toBeUndefined()
  expect((await reply($, ' "595, -1" ')).text).toBeUndefined()
  // ai thread reply splits the references and drops their quotes, so the plugin passes them on as typed.
  expect(world.calls).toEqual([
    ['ai', 'thread', 'reply', ...ALL_ARGS, '--'],
    ['ai', 'thread', 'reply', ...ALL_ARGS, '--', '-2#1'],
    ['ai', 'thread', 'reply', ...ALL_ARGS, '--', '--help'],
    ['ai', 'thread', 'reply', ...ALL_ARGS, '--', '595  -1\t597#2'],
    ['ai', 'thread', 'reply', ...ALL_ARGS, '--', '"595, -1"'],
  ])
  expect(fills).toEqual(Array(5).fill({ text: `${QUOTED.trimEnd()}\n\n`, mode: 'insert' }))
})

test('/reply in a session whose start never reached the plugin finds the transcript by its id', async ($, on) => {
  const world = engine(on, () => [0, '> Done.\n', ''])
  box(on)
  selecting(on)
  expect((await reply($)).text).toBeUndefined()
  expect(world.calls).toEqual([['ai', 'thread', 'reply', ...SESSION_ARGS, '--']])
})

test('/reply with nothing after it quotes the text selected with the mouse, else the latest answer', async ($, on) => {
  const world = engine(on, () => [0, '> Latest.\n', ''])
  const fills = box(on)
  const selection = selecting(on)
  await start($, 'resume')
  selection.text = '\n\n  - Should I fix it?  \r\n\n  - And the docs?\n\n'
  expect((await reply($)).text).toBeUndefined()
  expect((await reply($, '   ')).text).toBeUndefined()
  selection.text = ' \n\t'
  expect((await reply($)).text).toBeUndefined()
  selection.text = undefined
  expect((await reply($)).text).toBeUndefined()
  expect(world.calls).toEqual([
    ['ai', 'thread', 'reply', ...ALL_ARGS, '--'],
    ['ai', 'thread', 'reply', ...ALL_ARGS, '--'],
  ])
  const selected = { text: '>   - Should I fix it?\n>\n>   - And the docs?\n\n', mode: 'insert' }
  const latest = { text: '> Latest.\n\n', mode: 'insert' }
  expect(fills).toEqual([selected, selected, latest, latest])
})

test('/reply with references quotes what they pick, whatever is selected', async ($, on) => {
  const world = engine(on, () => [0, '> Older.\n', ''])
  const fills = box(on)
  const selection = selecting(on)
  await start($, 'resume')
  selection.text = 'Selected.'
  expect((await reply($, '-2')).text).toBeUndefined()
  expect(world.calls).toEqual([['ai', 'thread', 'reply', ...ALL_ARGS, '--', '-2']])
  expect(fills).toEqual([{ text: '> Older.\n\n', mode: 'insert' }])
})

test('/reply says why it quotes nothing: ai thread reply fails, or the prompt box takes nothing', async ($, on) => {
  const PICKS_NONE = 'The latest answer has 2 replies, so #3 picks none. To quote part of an answer, select it and run /reply.'
  let answer: Answer = [1, '', `${PICKS_NONE}\n`]
  engine(on, () => answer)
  const fills = box(on, () => ({ isFilled: false }))
  selecting(on)
  await start($, 'resume')
  expect((await reply($, '#3')).text).toBe(`Not quoted: ${PICKS_NONE}`)
  expect(fills).toEqual([])
  answer = [0, '> Done.\n', '']
  // The kit strips the cause a hook gives, so the engine's own refusals (a dialog, no box) go untested.
  expect((await reply($)).text).toBe('Not quoted: the prompt box did not take it.')
  expect(fills).toEqual([{ text: '> Done.\n\n', mode: 'insert' }])
})

test('/reply quotes the answer and shows what ai thread reply warned of beside it', async ($, on) => {
  const ALONE =
    "ai thread reply read this session's transcript alone, as it cannot read this project's threads: This thread store is format 99; this ai reads up to 6. Upgrade ai."
  const world = engine(on, args => (sub(args) === 'reply' ? [0, '> Done.\n', `${ALONE}\n`] : [0, '', '']))
  const fills = box(on)
  selecting(on)
  await start($, 'resume')
  expect((await reply($)).text).toBeUndefined()
  expect(fills).toEqual([{ text: '> Done.\n\n', mode: 'insert' }])
  expect(world.logs).toEqual([ALONE])
})

test('/ai new creates the thread, then attaches the session to it; a failed new attaches nothing', async ($, on) => {
  const world = engine(on, args =>
    args[2] === 'taken'
      ? [1, '', 'Thread taken already exists in this project.\n']
      : sub(args) === 'new'
        ? [0, 'Created thread dev. Start it: ai thread resume dev\n', '']
        : attaching(args),
  )
  await start($)
  expect((await ai($, 'new dev')).text).toBe('Created thread dev. Attached to dev. Renaming this session repo.dev.')
  expect((await ai($, 'new taken')).text).toBe('Thread taken already exists in this project.')
  expect((await ai($, 'new')).text).toMatch(/^Usage/)
  expect(world.calls).toEqual([
    hooked(STARTUP),
    ['ai', 'thread', 'new', 'dev'],
    ['ai', 'thread', 'attach', 'dev', ...ALL_ARGS],
    ['ai', 'thread', 'session-name', 'dev'],
    ['ai', 'thread', 'new', 'taken'],
  ])
  await world.clock.advance(0)
  expect(world.renames).toEqual(['repo.dev'])
})

const RECALL = 'Recall.\n\n{direction}\n'
const FORK = 'r1'
const RECALLING = 'Recalling. The brief follows when the fork ends.'

type Spawn = (prompt: string) => Promise<{ model: string } | { deny: string }>

/**
 * Stubs the engine under a recall. `spawn` answers the fork's spawn. The kit's engine starts no
 * agent and keeps no id from a hook's answer, so here the guard learns the fork only from its
 * turn's start.
 */
function recalling(on: On, world: World, spawn: Spawn = async () => ({ model: 'm' })) {
  const prompts: { prompt: string }[] = []
  const passed: string[] = []
  on('agent.spawn', async (_$, e) => {
    prompts.push(e)
    return spawn(e.prompt)
  })
  on('tool.call', async (_$, e) => {
    passed.push(e.tool === 'Bash' ? e.command : e.tool)
    return { result: 'ok' }
  })
  return { reads: world.reads, prompts, passed }
}

function begin($: Engine, text: string, agentId: string) {
  return $.turn.start({ text, turnId: `t-${agentId}`, agentId })
}

function call($: Engine, tool: string, input: Record<string, string>, agentId = FORK) {
  return $.tool.call({ tool, ...input, agentId } as Parameters<typeof $.tool.call>[0])
}

test('/recall starts a fork on the message and tells the model how to relay its brief', async ($, on) => {
  const world = engine(on, views)
  const got = recalling(on, world)
  const message = 'I want to resume  work on ai task.\nPerhaps a compiler, $& and all.'
  const ran = await recall($, ` ${message} `)
  expect(ran.text).toBe(RECALLING)
  expect(ran.context).toHaveLength(1)
  expect(ran.context![0]).toMatch(/^\/recall started a read-only fork/)
  expect(ran.context![0]).not.toContain(message)
  expect(got.reads).toHaveLength(1)
  expect(got.reads[0]).toMatch(/\/prompts\/recall\.txt$/)
  // The kit's engine hands `agent.spawn` the Agent tool's input for it.
  expect(got.prompts).toEqual([
    {
      tool: 'Agent',
      prompt: `Recall.\n\n${message}\n`,
      description: 'Recall',
      run_in_background: true,
      subagent_type: 'fork',
    },
  ])
  expect(world.calls).toEqual([])
})

test('/recall with no message prints its usage and starts nothing', async ($, on) => {
  const got = recalling(on, engine(on, views))
  expect((await recall($, '')).text).toBe('Usage: /recall <message>')
  expect((await recall($, '   ')).text).toBe('Usage: /recall <message>')
  expect(got.prompts).toEqual([])
})

test('a recall the engine refuses says why, and leaves nothing to guard', async ($, on) => {
  const got = recalling(on, engine(on, views), async () => ({ deny: 'past a Stop' }))
  expect((await recall($, 'the compiler')).text).toBe('Not recalling: past a Stop')
  await begin($, got.prompts[0]!.prompt, FORK)
  expect((await call($, 'Bash', { command: 'ai memory note x' })).deny).toBeUndefined()
})

test('a recall fork reads, and every tool call that could write is refused', async ($, on) => {
  const got = recalling(on, engine(on, views))
  await recall($, 'the compiler')
  await begin($, got.prompts[0]!.prompt, FORK)
  await begin($, 'Another task.', 'other')
  const reads = [
    "ai memory grep 'TaskJuggler|compiler'",
    'ai memory zoom 256+8',
    'ai thread zoom 464 --tool-output',
    'ai page 1:2',
    'git log --oneline -5',
    'but status',
    'ai thread grep "task compiler"',
  ]
  for (const command of reads) expect([command, (await call($, 'Bash', { command })).deny]).toEqual([command, undefined])
  expect((await call($, 'Read', { file_path: '/r/ai/backlog.md' })).deny).toBeUndefined()
  const writes = [
    'ai memory note "a note"',
    'ai memory view; ai memory note x',
    'ai memory view && touch x',
    'ai thread zoom 3 > out',
    'ai memory grep "$(rm x)"',
    'ai memory grep `rm x`',
    "ai memory grep 'x",
    'git diff --output=x',
    'git branch x',
    'ai memory tree use 1',
    'echo x',
    'ai memory view\nai memory note x',
    'ai memory grep foo*',
    'ai memory grep \\x',
    'ai memory view # x',
  ]
  for (const command of writes) {
    expect(`${command} → ${(await call($, 'Bash', { command })).deny}`).toMatch(/ → A recall only reads/)
  }
  const edit = { file_path: '/r/x', old_string: 'a', new_string: 'b' }
  expect((await call($, 'Edit', edit)).deny).toMatch(/^A recall only reads/)
  expect((await call($, 'Write', { file_path: '/r/x', content: 'b' })).deny).toMatch(/^A recall only reads/)
  expect((await call($, 'Agent', { prompt: 'p', description: 'd' })).deny).toMatch(/^A recall only reads/)
  expect((await call($, 'mcp__github__create_issue', { title: 't' })).deny).toMatch(/^A recall only reads/)
  expect((await call($, 'Bash', { command: 'ai memory note x' }, 'other')).deny).toBeUndefined()
  expect((await $.tool.call({ tool: 'Bash', command: 'ai memory note y' })).deny).toBeUndefined()
  expect(got.passed).toEqual([...reads, 'Read', 'ai memory note x', 'ai memory note y'])
})

test('a recall fork whose start comes before the spawn answers is guarded', async ($, on) => {
  const got = recalling(on, engine(on, views), async prompt => {
    await begin($, prompt, FORK)
    return { model: 'm' }
  })
  expect((await recall($, 'the compiler')).text).toBe(RECALLING)
  expect((await call($, 'Bash', { command: 'ai memory note x' })).deny).toMatch(/^A recall only reads/)
  expect(got.passed).toEqual([])
})

test('/fold in an unattached session folds nothing and says why when the plugin never saw the session start', async ($, on) => {
  const world = engine(on, unattached)
  expect(await folded($, world)).toMatch(
    /^Not folded: this session is attached to no thread, so a fold compacts it, and the ai plugin never saw this session start/,
  )
  expect(world.calls).toEqual([hooked(FOLD_BY_ID)])
  expect(world.compacts).toEqual([])
  expect(await compact($)).toEqual(NATIVE)
})

test('turn end syncs once the transcript is flushed, and only a real failure is shown', async ($, on) => {
  const STOP: Sent = { hook_event_name: 'Stop', session_id: SESSION, transcript_path: TRANSCRIPT }
  const failed = "ai could not copy this session's new entries into its thread: store locked"
  let answer = said()
  const world = engine(on, () => answer)
  await stop($)
  await world.clock.advance(FLUSH_MS - 1)
  expect(world.calls).toEqual([])
  await world.clock.advance(1)
  for (const next of [onDev(STOP), said({ systemMessage: failed }), [2, '', "error: unrecognized subcommand 'hook'\n"] as Answer]) {
    answer = next
    await stop($)
    await world.clock.advance(FLUSH_MS)
  }
  expect(world.calls).toEqual(Array(4).fill(hooked(STOP)))
  expect(world.logs).toEqual([failed, "ai thread hook failed: error: unrecognized subcommand 'hook'"])
})

test('an ai thread command that goes through shows what it warned of', async ($, on) => {
  const gone = 'Thread dev: /t/s-1.jsonl is gone; this thread read 8B of it.'
  const world = engine(on, args => (sub(args) === 'session-name' ? [0, 'repo.dev\n', ''] : [0, '', `${gone}\n`]))
  await stop($)
  await world.clock.advance(FLUSH_MS)
  await $.session.end({ reason: 'other', sessionId: SESSION, resume: { id: SESSION } })
  expect(world.logs).toEqual([gone, gone])
  await ai($, 'attach dev')
  expect(world.logs).toEqual([gone, gone, gone])
})

test('what ai thread hook tells beside its answer is logged once for each event, as one entry with what it wrote on stderr', async ($, on) => {
  const failed = 'The last commit of ~/ai failed, so what ai wrote since waits uncommitted: locked.'
  const gone = 'Thread dev: /t/s-1.jsonl is gone; this thread read 8B of it.'
  let stderr = ''
  const world = engine(on, args => {
    const event = sentOf(args)
    return event === undefined ? views(args) : [0, toldOnDev(event, [failed, gone]), stderr]
  })
  expect((await start($)).additionalContext).toEqual([PROJECT, VIEW])
  expect(world.logs).toEqual([`${failed}\n${gone}`])
  stderr = 'an older warning\n'
  await stop($)
  await world.clock.advance(FLUSH_MS)
  await $.session.end({ reason: 'other', sessionId: SESSION, resume: { id: SESSION } })
  expect(world.logs).toEqual([
    `${failed}\n${gone}`,
    `${failed}\n${gone}\nan older warning`,
    `${failed}\n${gone}\nan older warning`,
  ])
})

test('a session syncs and commits as it ends, and only a real failure is shown', async ($, on) => {
  const END: Sent = { hook_event_name: 'SessionEnd', session_id: SESSION, transcript_path: TRANSCRIPT }
  const failed = "ai could not copy this session's last entries into its thread: Cannot lock the threads."
  let answer = onDev(END)
  const world = engine(on, () => answer)
  await start($, 'resume')
  await $.session.end({ reason: 'prompt_input_exit', sessionId: SESSION, resume: { id: SESSION } })
  answer = said()
  await $.session.end({ reason: 'clear', sessionId: SESSION, resume: { id: SESSION } })
  answer = said({ systemMessage: failed })
  await $.session.end({ reason: 'other', sessionId: SESSION, resume: { id: SESSION } })
  expect(world.calls).toEqual(Array(3).fill(hooked(END)))
  expect(world.logs).toEqual([failed])
})

test('what ai thread hook tells at a new start and in /fold is logged, once from the fold’s start until its end, and both go on', async ($, on) => {
  const gone = 'Thread dev: /t/s-1.jsonl is gone; this thread read 8B of it.'
  const world = engine(on, args => {
    const event = sentOf(args)
    return event === undefined ? views(args) : [0, toldOnDev(event, [gone]), '']
  })
  const cleared = clearing(on, world)
  expect((await start($)).additionalContext).toEqual([PROJECT, VIEW])
  expect(world.logs).toEqual([gone])
  expect((await ask($, world)).text).toBe(ASKING)
  await handOff($, world)
  await world.clock.advance(0)
  await world.clock.advance(FLUSH_MS)
  expect(cleared.rows).toEqual([WOKE])
  expect(world.calls.filter(call => sentOf(call) !== undefined)).toEqual([
    hooked(STARTUP),
    hooked(FOLD),
    hooked(FOLD),
    hooked(goingOn()),
  ])
  expect(world.logs).toEqual([
    gone,
    gone,
    gone,
    'Folding.',
    "Folded into a new session. Attached to dev. It holds your memory's view and the thread's.",
  ])
  await stop($)
  await world.clock.advance(FLUSH_MS)
  expect(world.logs.at(-1)).toBe(gone)
})

test('ai thread hook has 30 s at a turn end and the end, and ten minutes for a fold’s attach; only a view it builds has no limit', async ($, on) => {
  const world = engine(on, carried)
  clearing(on, world)
  await start($, 'resume')
  await stop($)
  await world.clock.advance(FLUSH_MS)
  expect(await carriedOn($, world)).toBe('Folding.')
  await $.session.end({ reason: 'other', sessionId: SESSION, resume: { id: SESSION } })
  const end: Sent = { hook_event_name: 'SessionEnd', session_id: SESSION, transcript_path: TRANSCRIPT }
  expect(world.calls).toEqual([
    hooked({ hook_event_name: 'Stop', session_id: SESSION, transcript_path: TRANSCRIPT }),
    hooked(FOLD),
    lookup(ALL_ARGS),
    hooked(FOLD),
    ['ai', 'view', '--whole', ...ALL_ARGS],
    hooked(goingOn()),
    hooked(end),
  ])
  expect(world.spawns).toEqual([hooked(FOLD), hooked(FOLD)])
  expect(world.limits).toEqual([undefined, undefined, undefined, 600_000, undefined])
})

test('a fold’s attach that ai does not finish in time is logged, and the next /fold goes on', async ($, on) => {
  const world = engine(on, carried)
  clearing(on, world)
  await start($, 'resume')
  expect(await folded($, world)).toBe('Folding.')
  world.running.fails = true
  await world.clock.advance(FLUSH_MS)
  expect(world.logs).toHaveLength(1)
  expect(world.logs.pop()).toMatch(
    /^Folded into a new session, which is attached to no thread: ai thread hook failed: .+ It holds your memory's view and the thread's\. Attach it with \/ai attach <name>\.$/s,
  )
  world.running.fails = false
  expect((await ask($, world)).text).toBe(ASKING)
})

test('/catch-me-up leaves the model the instructions for a brief, then asks for it in your words, in this session', async ($, on) => {
  const world = engine(on, unattached)
  const got = recalling(on, world)
  const sent = sending(on)
  const ran = await catchMeUp($)
  expect(ran.text).toBe('Writing a brief of what you missed.')
  expect(ran.context).toEqual(['Brief the user.\n'])
  expect(world.reads).toHaveLength(1)
  expect(world.reads[0]).toMatch(/\/prompts\/catch-me-up\.txt$/)
  // The request waits until the command has returned.
  expect(world.submits).toEqual([])
  await world.clock.advance(0)
  expect(world.submits).toEqual([{ text: 'Catch me up on what I missed.', context: undefined, origin: OWN }])
  // It asks ai for no thread or pair, starts no agent and sends nothing.
  expect(world.calls).toEqual([])
  expect(got.prompts).toEqual([])
  expect(sent).toEqual([])
  expect(world.logs).toEqual([])
})

test('/catch-me-up with a direction passes it on after the request', async ($, on) => {
  const world = engine(on, views)
  const ran = await catchMeUp($, ' since yesterday, $& and all ')
  expect(ran.context).toEqual(['Brief the user.\n'])
  await world.clock.advance(0)
  expect(world.submits.map(s => s.text)).toEqual(['Catch me up on what I missed. Direction: since yesterday, $& and all'])
})

test('/catch-me-up that cannot read its instructions says why and asks for nothing', async ($, on) => {
  const world = engine(on, views)
  world.reading.fails = true
  const ran = await catchMeUp($, 'since yesterday')
  expect(ran.text).toMatch(/^Not catching you up: ./)
  expect(ran.context).toBeUndefined()
  await world.clock.advance(0)
  expect(world.submits).toEqual([])
})

test('a refused request for a brief says why', async ($, on) => {
  const world = engine(on, views)
  world.submitting.drop = 'a Stop stands'
  await catchMeUp($)
  await world.clock.advance(0)
  expect(world.logs).toEqual(['Not catching you up: the request for the brief was refused (a Stop stands).'])
})

/** The other side of thread dev, its pair: what `ai thread pair-name` prints for it. */
const PAIR = { thread: 'dev.pair', name: 'repo.dev.pair' }
/** The other side of pair dev.pair, its thread. */
const PAIRED = { thread: 'dev', name: 'repo.dev' }
const PAIR_TURN = 'p1'
const MODEL: SessionSendInput['origin'] = { kind: 'model' }

/** `ai thread pair-name` answering with `other`, its session running unless `running` is false. */
const pairs =
  (other: { thread: string; name: string }, running = true) =>
  (args: Call): Answer =>
    sub(args) !== 'pair-name'
      ? views(args)
      : args.includes('--running')
        ? [0, `${JSON.stringify({ ...other, running })}\n`, '']
        : [0, `${other.name}\n`, '']

/** The sessions the plugin sends to, each send answered with `answer`. */
function sending(on: On, answer: { result: SessionSendResult } = { result: { isDelivered: true } }) {
  const sent: { to: string; text: string; origin: SessionSendInput['origin'] }[] = []
  on('session.send', async (_$, e) => {
    sent.push({ to: e.to, text: e.text, origin: e.origin })
    return answer.result
  })
  return sent
}

const pairCommand = ($: Engine, args = '') => run($, 'pair', args)

/** A typed `/pair` with `args`, its request going in, its turn starting, then ending as `end` says. */
async function paired($: Engine, world: World, request: string, end: Ended, args = '') {
  const ran = await pairCommand($, args)
  await world.clock.advance(0)
  await $.turn.start({ text: request, turnId: PAIR_TURN })
  const { reason, answer } = end
  const ended = { turnId: PAIR_TURN, durationMs: 1, isAborted: reason === 'aborted', answer }
  await (reason === 'refusal'
    ? $.turn.complete({ ...ended, reason, refusal: { category: null, explanation: null } })
    : $.turn.complete({ ...ended, reason }))
  return ran
}

const modelSends = ($: Engine, to: string) => $.session.send({ to, text: 'Look at this.', origin: MODEL })

test('/pair in a session with no thread, or a thread with no pair, shows what ai says and asks for nothing', async ($, on) => {
  let answer: Answer = [UNATTACHED, '', '']
  const world = engine(on, () => answer)
  const sent = sending(on)
  expect((await pairCommand($)).text).toBe('This session is not attached to a thread. Attach it with /ai attach <name>.')
  answer = NO_PAIR
  expect((await pairCommand($, 'the fix')).text).toBe('Thread dev has no pair. Create it: ai thread new dev.pair')
  answer = [1, '', 'Thread gone does not exist.\n']
  expect((await pairCommand($)).text).toBe('Thread gone does not exist.')
  await world.clock.advance(0)
  expect(world.calls).toEqual(Array(3).fill(['ai', 'thread', 'pair-name', '--running', ...SESSION_ARGS]))
  expect(world.reads).toEqual([])
  expect(world.submits).toEqual([])
  expect(sent).toEqual([])
})

test('/pair while the other side has no session running says so, names the command that starts one, and asks for nothing', async ($, on) => {
  const world = engine(on, pairs(PAIR, false))
  const sent = sending(on)
  await start($, 'resume')
  expect((await pairCommand($, 'the fix')).text).toBe(
    'Not sent: thread dev.pair has no session running to send it to. Start one: ai thread resume dev.pair',
  )
  await world.clock.advance(0)
  expect(world.calls).toEqual([['ai', 'thread', 'pair-name', '--running', ...ALL_ARGS]])
  expect(world.submits).toEqual([])
  expect(sent).toEqual([])
})

test('/pair in a thread leaves the model the instructions for a brief, asks for it in your words, and sends the answer to the pair as the turn ends', async ($, on) => {
  const world = engine(on, pairs(PAIR))
  const sent = sending(on)
  const request = 'Write your brief for dev.pair. Direction: the fix, $& and all'
  const ran = await paired($, world, request, { reason: 'answer', answer: 'What I did.' }, ' the fix, $& and all ')
  expect(ran.text).toBe('Writing the brief for dev.pair. It goes to repo.dev.pair when the turn ends.')
  expect(ran.context).toEqual(['Brief `dev.pair`; `dev.pair` checks.\n'])
  expect(world.reads).toHaveLength(1)
  expect(world.reads[0]).toMatch(/\/prompts\/pair-brief\.txt$/)
  expect(world.submits).toEqual([{ text: request, context: undefined, origin: OWN }])
  expect(sent).toEqual([{ to: 'repo.dev.pair', text: 'What I did.', origin: { kind: 'plugin', name: 'ai' } }])
  expect(world.logs).toEqual(['The brief is queued at repo.dev.pair, the session of thread dev.pair.'])
  // The guard asks ai nothing of the plugin's own send.
  expect(world.calls).toEqual([['ai', 'thread', 'pair-name', '--running', ...SESSION_ARGS]])
})

test('/pair in a pair asks for its critique, and sends the answer to its thread as the turn ends', async ($, on) => {
  const world = engine(on, pairs(PAIRED))
  const sent = sending(on)
  const ran = await paired($, world, 'Write your critique for dev.', { reason: 'answer', answer: 'What I found.' })
  expect(ran.text).toBe('Writing the critique for dev. It goes to repo.dev when the turn ends.')
  expect(ran.context).toEqual(['Critique for `dev`; `dev` checks.\n'])
  expect(world.reads[0]).toMatch(/\/prompts\/pair-critique\.txt$/)
  expect(world.submits).toEqual([{ text: 'Write your critique for dev.', context: undefined, origin: OWN }])
  expect(sent).toEqual([{ to: 'repo.dev', text: 'What I found.', origin: { kind: 'plugin', name: 'ai' } }])
  expect(world.logs).toEqual(['The critique is queued at repo.dev, the session of thread dev.'])
})

test('a /pair send that is refused says why, and that the brief stands and /pair can be run again', async ($, on) => {
  const world = engine(on, pairs(PAIR))
  const answer = { result: { isDelivered: false, reason: 'the recipient is gone' } as SessionSendResult }
  const sent = sending(on, answer)
  await paired($, world, 'Write your brief for dev.pair.', { reason: 'answer', answer: 'What I did.' })
  expect(sent).toHaveLength(1)
  expect(world.logs).toEqual([
    "Not sent to repo.dev.pair: the recipient is gone. The brief stands in this thread's record; /pair can be run again.",
  ])
})

test('a /pair turn that is stopped, refused, fails or writes nothing sends nothing and says why; other turns send nothing', async ($, on) => {
  const world = engine(on, pairs(PAIR))
  const sent = sending(on)
  const request = 'Write your brief for dev.pair.'
  const ends: Ended[] = [
    { reason: 'aborted', answer: '' },
    { reason: 'refusal', answer: '' },
    { reason: 'error', answer: '' },
    { reason: 'answer', answer: ' \n' },
  ]
  for (const end of ends) await paired($, world, request, end)
  expect(world.logs).toEqual([
    'Not sent to repo.dev.pair: the turn was stopped.',
    'Not sent to repo.dev.pair: the model refused to write it.',
    'Not sent to repo.dev.pair: the turn failed.',
    'Not sent to repo.dev.pair: the turn ended with no answer.',
  ])
  await pairCommand($)
  await world.clock.advance(0)
  await $.turn.start({ text: 'Something else.', turnId: 't0' })
  await $.turn.complete({ turnId: 't0', durationMs: 1, isAborted: false, answer: 'Done.', reason: 'answer' })
  await $.turn.start({ text: request, turnId: 'a1', agentId: 'a1' })
  await $.turn.complete({ turnId: 'a1', agentId: 'a1', durationMs: 1, isAborted: false, answer: 'Done.', reason: 'answer' })
  expect(sent).toEqual([])
  expect(world.logs).toHaveLength(4)
})

test('a refused request for a /pair message says why, and its turn sends nothing', async ($, on) => {
  const world = engine(on, pairs(PAIR))
  const sent = sending(on)
  world.submitting.drop = 'a Stop stands'
  await paired($, world, 'Write your brief for dev.pair.', { reason: 'answer', answer: 'What I did.' })
  expect(world.logs).toEqual(['Not sent: the request for the brief was refused (a Stop stands).'])
  expect(sent).toEqual([])
})

test('/pair that cannot read its instructions says why and asks for nothing', async ($, on) => {
  const world = engine(on, pairs(PAIR))
  world.reading.fails = true
  expect((await pairCommand($)).text).toMatch(/^Not sent: /)
  await world.clock.advance(0)
  expect(world.submits).toEqual([])
})

test('the model may not message the other side of its pair itself; anyone else, and the plugin, may', async ($, on) => {
  const world = engine(on, pairs(PAIR))
  const sent = sending(on)
  const refused = await modelSends($, 'repo.dev.pair')
  expect(refused.isDelivered).toBe(false)
  expect(refused.reason).toBe(
    "Messages to repo.dev.pair, the other side of this thread's pair, go through /pair, which the user runs: your answer in that turn is what is sent. Tell the user what you want to send instead.",
  )
  expect((await $.session.send({ to: 'repo.dev.pair', text: 'x', origin: MODEL, agentId: 'a1' })).isDelivered).toBe(false)
  expect((await modelSends($, 'repo.other')).isDelivered).toBe(true)
  expect((await $.session.send({ to: 'repo.dev.pair', text: 'x', origin: { kind: 'plugin', name: 'ai' } })).isDelivered).toBe(
    true,
  )
  expect(sent.map(s => [s.to, s.origin.kind])).toEqual([
    ['repo.other', 'model'],
    ['repo.dev.pair', 'plugin'],
  ])
  expect(world.calls).toEqual(Array(3).fill(['ai', 'thread', 'pair-name', ...SESSION_ARGS]))
})

test('the pair guard lets the model send where there is no pair, and refuses when it cannot tell', async ($, on) => {
  let answer: Answer = [UNATTACHED, '', '']
  engine(on, () => answer)
  const sent = sending(on)
  expect((await modelSends($, 'repo.dev.pair')).isDelivered).toBe(true)
  answer = NO_PAIR
  expect((await modelSends($, 'repo.dev.pair')).isDelivered).toBe(true)
  answer = [1, '', 'Cannot open the store: locked\n']
  const locked = await modelSends($, 'repo.other')
  expect(locked).toEqual({
    isDelivered: false,
    reason: "ai: the pair guard could not tell this thread's pair, so it refuses what the model sends. Cannot open the store: locked",
  })
  expect(sent).toHaveLength(2)
})

test('the pair guard tells that there is no pair by the exit code, whatever ai says', async ($, on) => {
  let answer: Answer = [UNPAIRED, '', 'Reworded.\n']
  engine(on, () => answer)
  const sent = sending(on)
  expect((await modelSends($, 'repo.other')).isDelivered).toBe(true)
  answer = [1, '', NO_PAIR[2]]
  expect((await modelSends($, 'repo.other')).isDelivered).toBe(false)
  expect(sent).toHaveLength(1)
})

test('/fold in a thread with a pair asks where the exchange with the pair stands, without asking whether the pair runs', async ($, on) => {
  const world = engine(on, pairs(PAIR, false))
  await start($, 'resume')
  const asked = await ask($, world)
  expect(asked.text).toBe(ASKING)
  expect(asked.context).toEqual([`${INSTRUCTIONS}\nThe exchange with \`dev.pair\`; \`dev.pair\` answers.\n`])
  expect(world.reads).toHaveLength(1)
  expect(world.reads[0]).toMatch(/\/prompts\/fold-thread\.txt$/)
  expect(world.calls).toEqual([hooked(FOLD), lookup(ALL_ARGS)])
  await world.clock.advance(0)
  expect(world.submits).toEqual([{ text: REQUEST, context: undefined, origin: OWN }])
  expect(world.logs).toEqual([])
})

test('/fold in a thread with a pair asks where the exchange stands even when ai cannot tell whether the pair runs', async ($, on) => {
  const world = engine(on, args =>
    args.includes('--running')
      ? [1, '', "Cannot tell whether thread dev.pair's sessions are running: claude agents failed.\n"]
      : pairs(PAIR)(args),
  )
  await start($, 'resume')
  const asked = await ask($, world)
  expect(asked.context).toEqual([`${INSTRUCTIONS}\nThe exchange with \`dev.pair\`; \`dev.pair\` answers.\n`])
  expect(world.calls.filter(argv => argv.includes('--running'))).toEqual([])
  expect(world.logs).toEqual([])
})

test('/fold in a pair asks where the exchange with its thread stands', async ($, on) => {
  const world = engine(on, pairs(PAIRED))
  await start($, 'resume')
  const asked = await ask($, world)
  expect(asked.text).toBe(ASKING)
  expect(asked.context).toEqual([`${INSTRUCTIONS}\nThe exchange with \`dev\`; \`dev\` works.\n`])
  expect(world.reads).toHaveLength(1)
  expect(world.reads[0]).toMatch(/\/prompts\/fold-pair\.txt$/)
  expect(world.logs).toEqual([])
})

test('/fold in a thread with no pair, or in a session with no thread, leaves the instructions as they were', async ($, on) => {
  let attached = true
  const world = engine(on, args => (attached ? views(args) : unattached(args)))
  await start($, 'resume')
  const asked = await ask($, world)
  expect(asked.context).toEqual([INSTRUCTIONS])
  expect(world.calls).toEqual([hooked(FOLD), lookup(ALL_ARGS)])
  attached = false
  const alone = await ask($, world)
  expect(alone.text).toBe(ASKING)
  expect(alone.context).toEqual([INSTRUCTIONS])
  // ai says there is no thread, so there is no pair to look up.
  expect(world.calls.slice(2)).toEqual([hooked(FOLD)])
  expect(world.reads).toEqual([])
  expect(world.logs).toEqual([])
})

test('/fold whose pair lookup fails leaves the instructions as they were, says nothing of it, and folds', async ($, on) => {
  const failures: (() => Answer)[] = [
    () => [1, '', 'Cannot open the store: locked\n'],
    () => [0, 'nodot\n', ''],
    () => {
      // The kit skips a hook that throws, so the run finds no implementation and rejects, as for no ai.
      throw new Error('ai: not found')
    },
  ]
  let failing = failures[0]!
  const world = engine(on, args => (sub(args) === 'pair-name' ? failing() : carried(args)))
  const cleared = clearing(on, world)
  await start($, 'resume')
  for (const [i, fails] of failures.entries()) {
    failing = fails
    cleared.clear.starts = `n${i}`
    const asked = await ask($, world)
    expect(asked.text).toBe(ASKING)
    expect(asked.context).toEqual([INSTRUCTIONS])
    await handOff($, world)
    await world.clock.advance(0)
    await world.clock.advance(FLUSH_MS)
  }
  expect(world.calls.filter(argv => argv[2] === 'pair-name')).toHaveLength(3)
  const carriedOn = "Folded into a new session. Attached to dev. It holds your memory's view and the thread's."
  expect(world.logs).toEqual(Array(3).fill(['Folding.', carriedOn]).flat())
})

test('a pair guard that fails refuses', async ($, on) => {
  engine(on, pairs(PAIR))
  const sent = sending(on)
  // With no session id to give, the engine's answer fails, and the guard with it.
  const id = Object.getOwnPropertyDescriptor(current, 'id')!
  Object.defineProperty(current, 'id', { get: () => { throw new Error('no session') }, configurable: true })
  const failed = await modelSends($, 'repo.other').finally(() => Object.defineProperty(current, 'id', id))
  expect(failed).toEqual({ isDelivered: false, reason: 'ai: the pair guard failed, so it refuses.' })
  expect(sent).toEqual([])
})

const RULES = "The user's rule book (ai rule) has rules on what this call does: commit."
/** What `ai rule hook claude` answers with `RULES` for the model. */
const ruling = () => said({ hookSpecificOutput: { hookEventName: 'PreToolUse', additionalContext: RULES } })

/** The tool calls that go through, each answered with `answer`'s result. */
function beneath(on: On, answer: () => { result: string } | { deny: string } = () => ({ result: 'ok' })) {
  const passed: string[] = []
  on('tool.call', async (_$, e) => {
    passed.push(e.tool === 'Bash' ? e.command : e.tool)
    return answer()
  })
  return passed
}

test('a Bash call is given the rules on it beside its result', async ($, on) => {
  const world = engine(on, views)
  const passed = beneath(on)
  world.ruled.answer = ruling()
  const ran = await $.tool.call({ tool: 'Bash', command: 'but commit' })
  expect(ran.result).toBe('ok')
  expect(ran.deny).toBeUndefined()
  expect(ran.context).toEqual([RULES])
  expect(world.ruled.asked).toEqual([
    { hook_event_name: 'PreToolUse', tool_name: 'Bash', tool_input: { command: 'but commit' } },
  ])
  expect(world.ruled.limits).toEqual([5_000])
  expect(passed).toEqual(['but commit'])
  expect(world.logs).toEqual([])
})

test('a call with no rules, a refused call and another tool are left as they are', async ($, on) => {
  const world = engine(on, views)
  let answer: { result: string } | { deny: string } = { result: 'ok' }
  beneath(on, () => answer)
  const ran = await $.tool.call({ tool: 'Bash', command: 'ls' })
  expect(ran.result).toBe('ok')
  expect(ran.context).toBeUndefined()
  world.ruled.answer = ruling()
  answer = { deny: 'no' }
  expect(await $.tool.call({ tool: 'Bash', command: 'but commit' })).toEqual({ deny: 'no' })
  expect(world.ruled.asked).toHaveLength(2)
  answer = { result: 'ok' }
  expect((await $.tool.call({ tool: 'Read', file_path: '/r/x' })).context).toBeUndefined()
  expect(world.ruled.asked).toHaveLength(2)
})

test('a rule hook that fails is told once and stops nothing', async ($, on) => {
  const world = engine(on, views)
  beneath(on)
  const twice = async () => {
    for (const command of ['but commit', 'ls']) {
      const ran = await $.tool.call({ tool: 'Bash', command })
      expect(ran.result).toBe('ok')
      expect(ran.context).toBeUndefined()
    }
  }
  world.ruled.answer = [2, '', 'error: unrecognized subcommand']
  await twice()
  const older = 'ai rule hook failed: error: unrecognized subcommand'
  expect(world.logs).toEqual([older])
  const systemMessage = 'ai cannot show the rules on this call: ~/ai/rule/book.toml:3: A mistake.'
  world.ruled.answer = said({ systemMessage })
  await twice()
  expect(world.logs).toEqual([older, systemMessage])
  world.ruled.fails = true
  await twice()
  expect(world.logs).toHaveLength(3)
  expect(world.logs[2]).toMatch(/^ai rule hook failed: .+/)
})
