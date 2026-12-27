import type {
  CommandRunResult,
  EngineInterface,
  PromptFillResult,
  Register,
  SessionSendResult,
  TurnCompleteInput,
  TurnCompleteReason,
} from 'claude-code'
import type { AiPair, AiRecall } from '../types'

const NOT_ATTACHED = 3
const NO_PAIR = 4
const LONG_MS = 600_000
const FLUSH_MS = 1_100
/** How long `ai rule hook claude` may take: a Bash call that ends sooner waits for it. */
const RULES_MS = 5_000
const USAGE = 'Usage: /ai new <name> | /ai attach <name> | /ai detach'
/** What `/fold` sends the session as the user's words, before its direction, once the command has left the model the instructions for a handoff. */
const REQUEST = 'Fold this session.'
/** Why `/fold` asks for no handoff when ai's answer to its `Fold` holds no instructions for one. */
const NO_INSTRUCTIONS =
  'Not folded: ai gave no instructions for the handoff, as an ai older than this plugin does. Upgrade ai, then fold again.'
/** Why a handoff turn that ended for `reason` wrote no handoff. */
const UNWRITTEN: Record<TurnCompleteReason, string> = {
  answer: 'the handoff turn ended with no answer',
  aborted: 'the handoff was stopped',
  refusal: 'the model refused to write the handoff',
  error: 'the handoff turn failed',
}
const WITHHELD =
  'Not folded: this session is attached to no thread, so a fold compacts it, and the ai plugin never saw this session start, so it would not see the compaction either: Claude Code would write its own summary. Where an organization manages Claude Code, only plugins its managed settings install see these events.'
const STAYS_ON = 'Automatic compaction stays on'
const STAYS_OFF = 'Automatic compaction stays off'
/** What `/catch-me-up` sends the session as the user's words, before its direction, once the command has left the model the instructions for the brief. */
const CATCH_UP_REQUEST = 'Catch me up on what I missed.'
/**
 * Why a fold does not start the new session on a direction that begins with `/`, a command or not:
 * Claude Code takes no such text from a plugin as the user's words. Nor is it run as a command: one
 * the plugin runs skips the plugin's own hooks, so `/recall` and its others would go unanswered.
 */
const BEGINS_WITH_SLASH = 'it begins with /, and Claude Code takes no such text from a plugin'
const RECALL_USAGE = 'Usage: /recall <message>'
const RELAY =
  "/recall started a read-only fork on the user's message. When its brief arrives, show it to the user whole and wait for their review. Then write the whole brief again with their corrections, and note nothing from it they have not approved."
const REFUSED =
  'A recall only reads: Read, Grep, Glob, and one read-only ai, git or but command per Bash call, with no pipes, redirections or substitutions (quote patterns in single quotes).'

/** Why a `/pair` turn that ended for `reason` sent nothing. */
const UNSENT: Record<TurnCompleteReason, string> = {
  answer: 'the turn ended with no answer',
  aborted: 'the turn was stopped',
  refusal: 'the model refused to write it',
  error: 'the turn failed',
}

const transcript = { plugin: 'ai', key: 'transcript' } as const
const prepared = { plugin: 'ai', key: 'compaction' } as const
const recalls = { plugin: 'ai', key: 'recall' } as const
const pairing = { plugin: 'ai', key: 'pair' } as const

/** The tools a recall fork may call besides Bash. */
const READERS = new Set(['Read', 'Grep', 'Glob'])
/** The commands a recall fork may run in Bash, by their leading words. */
const READS = [
  ...['view', 'zoom', 'grep', 'show'].map(verb => ['ai', 'memory', verb]),
  ...['view', 'zoom', 'grep', 'list'].map(verb => ['ai', 'thread', verb]),
  ...['view', 'zoom', 'grep', 'show'].map(verb => ['ai', 'notes', verb]),
  ['ai', 'view'],
  ['ai', 'page'],
  ...['log', 'show', 'diff', 'status'].map(verb => ['git', verb]),
  ...['status', 'diff', 'show'].map(verb => ['but', verb]),
]
/** Characters that make a shell do more than split words: operators, redirections, expansions, globs, comments. */
const SPECIAL = /[\n\r;&|<>()$`\\*?[\]{}~#!]/

type Ran = { exitCode: number; stdout: string; stderr: string }

/** Runs `ai args`, `stdin` written to it when given, killed past `timeoutMs` (30 s when absent). */
async function ai($: EngineInterface, args: string[], timeoutMs?: number, stdin?: string): Promise<Ran> {
  try {
    return await $.process.run(['ai', ...args], { timeoutMs, stdin })
  } catch (err) {
    return { exitCode: -1, stdout: '', stderr: String(err) }
  }
}

/** Runs `ai thread args`, logging what a run that went through warned of. */
async function thread($: EngineInterface, args: string[], timeoutMs?: number): Promise<Ran> {
  const ran = await ai($, ['thread', ...args], timeoutMs)
  const said = ran.stderr.trim()
  if (ran.exitCode === 0 && said !== '') $.ui.log(said)
  return ran
}

/**
 * An event `ai thread hook claude` reads: one of Claude Code's hooks, as its handler got it, or
 * `Fold`, the plugin's own, which asks for the thread's view. `previous_session_id` names the
 * session a new one goes on from.
 */
type HookEvent = {
  hook_event_name: 'SessionStart' | 'Stop' | 'SessionEnd' | 'Fold'
  session_id: string
  transcript_path?: string
  source?: 'startup' | 'resume' | 'clear' | 'compact' | 'fork'
  previous_session_id?: string
}

/**
 * What `ai thread hook claude` answered: the thread the session is attached to after the event,
 * none for no thread; the thread's view; for `Fold`, the instructions for the handoff; what
 * failed, for the user, a line or more; and `told`, its warnings, which `heard` logs. A failure
 * beside a thread left the event done, as a commit of `~/ai` ai could not ask for does.
 */
type Answer = { thread?: string; view?: string; instructions?: string; failed?: string; told?: string[] }

const HOOK = ['thread', 'hook', 'claude']

/** What `ai thread hook claude` reads on its stdin for `event`. */
const input = (event: HookEvent) => `${JSON.stringify(event)}\n`

/**
 * Sends `event` to `ai thread hook claude` on its stdin and reads its answer, as `heard` does.
 * The run is killed past `timeoutMs`, 30 s when absent, and the answer then says so.
 */
async function hook($: EngineInterface, event: HookEvent, timeoutMs?: number): Promise<Answer> {
  return heard($, await ai($, HOOK, timeoutMs, input(event)))
}

/**
 * As `hook`, for an event answered with the thread's view, which ai builds first, writing the
 * lines it needs however long they take: spawned, so it runs with no time limit, and `cancelled`
 * ends it.
 */
async function viewHook($: EngineInterface, event: HookEvent, cancelled?: AbortSignal): Promise<Answer> {
  const out = { stdout: '', stderr: '' }
  const child = $.process.spawn({ argv: ['ai', ...HOOK], input: input(event) })
  const pieces: AsyncIterator<unknown> = child
  const stop = () => void pieces.return?.().catch(() => undefined)
  cancelled?.addEventListener('abort', stop, { once: true })
  let exitCode: number
  try {
    for await (const { stream, text } of child) out[stream] += text
    // A stream closed mid-read resolves `result` with undefined, not the rejection HookStream documents.
    if (cancelled?.aborted) return { failed: 'cancelled.' }
    exitCode = (await child.result).code ?? -1
  } catch (err) {
    exitCode = -1
    out.stderr = String(err)
  } finally {
    cancelled?.removeEventListener('abort', stop)
  }
  return heard($, { exitCode, ...out })
}

/**
 * What a run of `ai thread hook claude`, `ran`, answered: a JSON object, or nothing. A run that
 * failed, or answered what the plugin cannot read, answers why. What ai told beside the answer,
 * its `told` and anything it wrote on stderr, is logged as one entry (`tell`).
 */
function heard($: EngineInterface, ran: Ran): Answer {
  const said = ran.stderr.trim()
  if (ran.exitCode !== 0) return { failed: `ai thread hook failed: ${said || `ai exited with code ${ran.exitCode}.`}` }
  const answer = answered(ran.stdout)
  tell($, [...(answer.told ?? []), ...(said === '' ? [] : [said])])
  return answer
}

/** What ai told during the fold under way, each logged once (`tell`); emptied as a fold begins. */
const toldInFold = new Set<string>()

/**
 * Logs `lines`, what ai told beside an answer, as one entry; while a fold is under way, only
 * those not logged since it began, as its build, the old session's end and the new session's
 * attach can each tell the same warning.
 */
function tell($: EngineInterface, lines: string[]): void {
  const fresh = folding ? lines.filter(line => !toldInFold.has(line)) : lines
  if (folding) for (const line of fresh) toldInFold.add(line)
  if (fresh.length > 0) $.ui.log(fresh.join('\n'))
}

/** The answer `stdout` that `ai thread hook claude` printed, or the run of `ai` that `by` names. */
function answered(stdout: string, by = 'ai thread hook'): Answer {
  if (stdout.trim() === '') return {}
  const isObject = (v: unknown): v is Record<string, unknown> =>
    typeof v === 'object' && v !== null && !Array.isArray(v)
  const isText = (v: unknown): v is string | undefined => v === undefined || typeof v === 'string'
  const isLines = (v: unknown): v is string[] | undefined =>
    v === undefined || (Array.isArray(v) && v.every(line => typeof line === 'string'))
  try {
    const a: unknown = JSON.parse(stdout)
    const specific = isObject(a) ? (a.hookSpecificOutput ?? {}) : undefined
    if (isObject(a) && isObject(specific)) {
      const { systemMessage: failed } = a
      const { additionalContext: view, instructions, thread, told } = specific
      if (isText(failed) && isText(view) && isText(instructions) && isText(thread) && isLines(told)) {
        return { thread, view, instructions, failed, told }
      }
    }
  } catch {
    // Answered below.
  }
  return { failed: `${by} answered what the plugin cannot read: ${stdout.trim()}` }
}

/** The failures of `rulesOn` told so far: each is logged once while the plugin is loaded, not at each call. */
const toldOfRules = new Set<string>()

/**
 * The rules that the user's rule book has on what `command`, a Bash call's, does: the text for the
 * model, none or '' for no rule. A failure is logged and gives none.
 */
async function rulesOn($: EngineInterface, command: string): Promise<string | undefined> {
  const call = { hook_event_name: 'PreToolUse', tool_name: 'Bash', tool_input: { command } }
  const ran = await ai($, ['rule', 'hook', 'claude'], RULES_MS, `${JSON.stringify(call)}\n`)
  const { view, failed }: Answer =
    ran.exitCode === 0
      ? answered(ran.stdout, 'ai rule hook')
      : { failed: `ai rule hook failed: ${ran.stderr.trim() || `ai exited with code ${ran.exitCode}.`}` }
  if (failed !== undefined && !toldOfRules.has(failed)) {
    toldOfRules.add(failed)
    $.ui.log(failed)
  }
  return view
}

/** The event of session `id`, of transcript `path` when known, called `name`. */
function eventOf(name: HookEvent['hook_event_name'], id: string, path: string | undefined): HookEvent {
  return { hook_event_name: name, session_id: id, ...(path === undefined ? {} : { transcript_path: path }) }
}

function sessionArgs(id: string, path: string | undefined): string[] {
  return ['--harness', 'claude', '--session', id, ...(path === undefined ? [] : ['--transcript', path])]
}

/** The transcript of session `id`, known while `id` is the session whose start the plugin last saw. */
async function transcriptOf($: EngineInterface, id: string): Promise<string | undefined> {
  const seen = (await $.state.get(transcript)).value
  return seen?.session === id ? seen.path : undefined
}

async function session($: EngineInterface): Promise<string[]> {
  const id = await $.session.id()
  return sessionArgs(id, await transcriptOf($, id))
}

/**
 * Sends `event`, a resumed session's start, a turn's end or the session's, with the 30 s limit,
 * logging what failed. Automatic compaction follows the answer (`follow`), unless another
 * session has taken this one's place meanwhile.
 */
async function sync($: EngineInterface, event: HookEvent): Promise<void> {
  const answer = await hook($, event)
  if (answer.failed !== undefined) $.ui.log(answer.failed)
  if ((await $.session.id()) === event.session_id) await follow($, answer)
}

function outcome(ran: Ran): string {
  if (ran.exitCode === 0) return ran.stdout.trim()
  if (ran.exitCode === NOT_ATTACHED) return 'This session is not attached to a thread. Attach it with /ai attach <name>.'
  return ran.stderr.trim() || `ai exited with code ${ran.exitCode}.`
}

/** Runs `/rename args` once the calling command has returned, since a command run inside it would wait on it. */
function rename($: EngineInterface, args: string): void {
  $.clock.after(0, () =>
    $.command.run({ command: 'rename', args }).catch(err => $.ui.log(`ai: /rename ${args} failed: ${String(err)}`)),
  )
}

/**
 * Attaches the session to thread `name`, then names it as `ai thread session-name` spells the
 * thread's address. A keep of the session not yet run is dropped first (`keep`).
 */
async function attach($: EngineInterface, name: string): Promise<string> {
  unkept.delete(await $.session.id())
  const attached = await thread($, ['attach', name, ...(await session($))], LONG_MS)
  if (attached.exitCode !== 0) return outcome(attached)
  await follow($, { thread: name })
  const named = await thread($, ['session-name', name])
  if (named.exitCode !== 0) return `${outcome(attached)} Not renamed: ${outcome(named)}`
  const title = named.stdout.trim()
  rename($, title)
  return `${outcome(attached)} Renaming this session ${title}.`
}

/**
 * Detaches the session, then has Claude Code name it from its conversation, so the thread's
 * address leaves it. A keep of the session not yet run is dropped first (`keep`).
 */
async function detach($: EngineInterface): Promise<string> {
  unkept.delete(await $.session.id())
  const detached = await thread($, ['detach', ...(await session($))])
  if (detached.exitCode !== 0) return outcome(detached)
  await follow($, {})
  rename($, '')
  return `${outcome(detached)} Renaming this session from its conversation.`
}

async function isWithheld($: EngineInterface): Promise<boolean> {
  return (await $.state.get(transcript)).value === undefined
}

/**
 * Whether a fold is under way: from the end of its handoff's turn until the attach of the new
 * session has been answered, in a session attached to a thread; until the view is built, before
 * `/compact` runs, in one attached to none.
 */
let folding = false

/**
 * The sessions a fold's own `/clear` ended, until the start of the session that takes each
 * one's place has been read: that session is the fold's, carried on with the view by `carry`,
 * not kept (`keep`). Its start may come after `/clear` has returned, so a flag set only while
 * `/clear` runs would not tell it from the user's.
 */
const folded = new Set<string>()

/**
 * The session a `/clear` just ended, as its `session.end` names it, until the start of the
 * session that takes its place reads it.
 */
let cleared: string | undefined

/**
 * The end of the latest attach that carries a thread into the session a `/clear` started, a
 * keep's or a fold's: each waits for the one before (`inTurn`), so a session is attached before
 * ai is asked where it is by the start of the session that goes on from it.
 */
let carrying: Promise<unknown> = Promise.resolve()

/** Runs `step` once every carry before it has ended, however it ended. */
function inTurn<T>(step: () => Promise<T>): Promise<T> {
  const ran = carrying.then(step)
  carrying = ran.catch(() => undefined)
  return ran
}

/** The sessions whose keep has not run yet, one a `/clear` of the user's own started or a fork; `/ai` there drops it. */
const unkept = new Set<string>()

/**
 * The latest `/fold`'s request for a handoff: the message sent as the user's words, the
 * direction the new session starts on ('' for none), and the turn answering it once started.
 */
type Handoff = { request: string; direction: string; turnId?: string }
let handoff: Handoff | undefined

/**
 * What `/fold` adds to its instructions in a thread with a pair, or in a pair: where the exchange
 * with the other side stands, from `prompts/fold-thread.txt` or `fold-pair.txt`. Undefined with
 * no pair, and when the lookup or the read fails: a fold never stops on it.
 */
async function exchange($: EngineInterface): Promise<string | undefined> {
  try {
    const other = await otherSide($, false)
    if ('failed' in other) return undefined
    const side = isPair(other.thread) ? 'thread' : 'pair'
    return filledIn(await $.fs.read(`${$.plugin.root}/prompts/fold-${side}.txt`), other)
  } catch {
    return undefined
  }
}

/**
 * Asks the session for its handoff, aimed at `direction`: the command leaves the model
 * `instructions`, ai's answer to the build's `Fold`, with where the exchange with its pair stands
 * when the session is attached to a thread that has one or is one, then `REQUEST`, with `Next:`
 * and the direction after it, goes in as the user's words once the command has returned and the
 * session is idle. The fold follows when `turn.complete` hears that turn end. Returns what the
 * command answers; with no instructions, as from an `ai` older than the plugin, why it asks for
 * nothing.
 */
async function request(
  $: EngineInterface,
  direction: string,
  isAttached: boolean,
  instructions: string | undefined,
): Promise<CommandRunResult> {
  if (instructions === undefined || instructions === '') {
    return { text: await handBack($, NO_INSTRUCTIONS, direction) }
  }
  const section = isAttached ? await exchange($) : undefined
  const asked: Handoff = { request: direction === '' ? REQUEST : `${REQUEST} Next: ${direction}`, direction }
  handoff = asked
  $.clock.after(0, async () => {
    const refused = await send($, asked.request)
    if (refused === undefined) return
    if (handoff === asked) handoff = undefined
    const said = `Not folded: the request for a handoff was refused (${refused}), so this session is as it was.`
    $.ui.log(await handBack($, said, direction))
  })
  const context = section === undefined ? instructions : `${instructions}\n${section}`
  return { text: 'Writing a handoff. The fold follows it.', context: [context] }
}

/** Sends `text` to the session as the user's words, once it is idle. Returns why it was refused, else undefined. */
async function send($: EngineInterface, text: string): Promise<string | undefined> {
  try {
    return (await $.prompt.submit({ text, asUser: true })).drop
  } catch (err) {
    return String(err)
  }
}

/**
 * `said`, the reason a fold stops short of starting a session on `direction`, with the direction
 * handed back so none of it is lost: put in the prompt box, after a blank line when the box holds
 * what the user typed since, else, where no box takes it, written out whole. `said` alone for no
 * direction.
 */
async function handBack($: EngineInterface, said: string, direction: string): Promise<string> {
  if (direction === '') return said
  const filled = await $.prompt
    .read()
    .then(({ text }) =>
      $.prompt.fill(
        text.trim() === '' ? { text: direction, mode: 'replace' } : { text: `\n\n${direction}`, mode: 'append' },
      ),
    )
    .catch(() => ({ isFilled: false }))
  // `said` can end in a message of ai's own, with no full stop.
  const ended = /[.!?]$/.test(said) ? said : `${said}.`
  return filled.isFilled
    ? `${ended} Your direction is in the prompt box.`
    : `${ended} The prompt box would not take your direction, which was: ${direction}`
}

/** Starts the folded session on `direction`, or, when `unready` says why it should not, hands it back. */
async function begin($: EngineInterface, direction: string, unready?: string): Promise<void> {
  if (direction === '') return
  const why = unready ?? (direction.startsWith('/') ? BEGINS_WITH_SLASH : await send($, direction))
  if (why === undefined) return
  $.ui.log(await handBack($, `Not started on your direction: ${why}.`, direction))
}

/**
 * Sends ai the start of session `id`, of transcript `path` when known, which a `/clear` began in
 * place of `old`: ai attaches `id` where `old` is, killed past `LONG_MS`. Run in turn (`inTurn`),
 * once both transcripts are flushed.
 */
async function goOn($: EngineInterface, old: string, id: string, path: string | undefined): Promise<Answer> {
  const start: HookEvent = { ...eventOf('SessionStart', id, path), source: 'clear', previous_session_id: old }
  return hook($, start, LONG_MS)
}

/**
 * Sends ai the start of session `id`, of transcript `path`, a fork: ai attaches it where the
 * session that went on in it is, as one moved to the background does. A copy made beside its
 * original is on no thread, and nothing is said of it.
 */
async function fork($: EngineInterface, id: string, path: string | undefined): Promise<Answer> {
  const ran = await ai($, HOOK, LONG_MS, input({ ...eventOf('SessionStart', id, path), source: 'fork' }))
  const { thread, failed } = answered(ran.stdout)
  // Of a copy ai tells that it is on no thread, which the user who made it knows.
  return ran.exitCode === 0 && thread === undefined ? { failed } : heard($, ran)
}

/**
 * Carries the thread of session `old` into a new session: `/clear`, then `view` as the new
 * session's first row, before a notification that waited can start a turn there, then, once
 * both transcripts are flushed, the new session attached where `old` is (`goOn`), and started
 * on `direction`. `/clear` keeps the session's name. Logs what happened: what failed, and what
 * the session holds.
 */
async function carry($: EngineInterface, old: string, view: string, direction: string): Promise<void> {
  // The session the `/clear` ends: not always `old`, when a `/clear` of the user's came between.
  const ending = await $.session.id()
  folded.add(ending)
  try {
    await $.command.run({ command: 'clear' })
  } catch (err) {
    folded.delete(ending)
    $.ui.log(await handBack($, `Not folded: /clear failed, so this session is as it was. ${String(err)}`, direction))
    return
  }
  const id = await $.session.id()
  if (id === ending) folded.delete(ending)
  if (id === old) {
    $.ui.log(await handBack($, 'Not folded: /clear started no new session, so this session is as it was.', direction))
    return
  }
  // In turn from here, ahead of a /clear of the user's own in the new session.
  const flushed = $.clock.sleep(FLUSH_MS)
  const going = inTurn(async () => {
    await flushed
    return goOn($, old, id, await transcriptOf($, id))
  })
  let unseen: string | undefined
  try {
    const row = await $.session.append({ message: { type: 'user', content: [{ type: 'text', text: view }] } })
    unseen = row.deny
  } catch (err) {
    unseen = String(err)
  }
  const carried = await going
  const holds =
    unseen === undefined
      ? "It holds your memory's view and the thread's."
      : `It holds no view, which was refused (${unseen}): have Claude run ai view.`
  if (carried.thread !== undefined) {
    $.ui.log(`Folded into a new session. Attached to ${carried.thread}. ${holds}`)
    if (carried.failed !== undefined) $.ui.log(carried.failed)
  } else {
    const why = carried.failed ?? `Session ${old} is attached to none now.`
    $.ui.log(
      `Folded into a new session, which is attached to no thread: ${why} ${holds} Attach it with /ai attach <name>.`,
    )
  }
  const unready =
    unseen !== undefined ? 'the new session holds no view' : carried.thread === undefined ? 'it is attached to no thread' : undefined
  await begin($, direction, unready)
}

/**
 * Keeps session `id`, of transcript `path`, on the thread of the session it goes on from, as a
 * thread always remains a thread: `old`, which a `/clear` of the user's own ended, else the one
 * that went on in `id`, a fork, if one did (`fork`). `id` is attached where that one is
 * (`goOn`), once both transcripts are flushed and every keep or fold before it has ended
 * (`inTurn`), so `old` is attached by then when a `/clear` before it started `old`. After a
 * `/clear` it gets no view; a fork holds what the other did. While it is still this session a
 * line says how to leave the thread. Nothing is said when the other is attached to none.
 * `/ai new`, `attach` or `detach` in `id` before then drops the keep: the user has said where it
 * goes. Logs what failed.
 */
function keep($: EngineInterface, old: string | undefined, id: string, path: string | undefined): void {
  unkept.add(id)
  const flushed = $.clock.sleep(FLUSH_MS)
  void inTurn(async () => {
    await flushed
    if (!unkept.delete(id)) return
    const kept = await (old === undefined ? fork($, id, path) : goOn($, old, id, path))
    if (kept.thread !== undefined && (await $.session.id()) === id) {
      const stays = old === undefined ? `stays on ${kept.thread}` : `stays on ${kept.thread}, with no view of it`
      $.ui.log(`This new session ${stays}. To leave the thread: /ai detach.`)
      await follow($, kept)
    }
    if (kept.failed !== undefined) $.ui.log(kept.failed)
  }).catch((err: unknown) => $.ui.log(`ai: session ${id} was not kept on the thread: ${String(err)}`))
}

/** A session whose thread's view `ai thread hook claude` built for a fold: its id, its `ai` arguments, whether it is attached, and the instructions for its handoff ai answered with. */
type Built = { old: string; args: string[]; isAttached: boolean; instructions?: string }

/**
 * Builds the thread's view of the session once its transcript is flushed, writing the lines it
 * needs, however long they take. Returns the session as built, or why it folds nothing. What ai
 * says failed beside a thread, which left the view built, is logged.
 */
async function build($: EngineInterface, cancelled: AbortSignal): Promise<Built | { failed: string }> {
  await $.clock.sleep(FLUSH_MS)
  const old = await $.session.id()
  const path = await transcriptOf($, old)
  const ready = await viewHook($, eventOf('Fold', old, path), cancelled)
  if (cancelled.aborted) return { failed: 'Not folded: cancelled.' }
  const isAttached = ready.thread !== undefined
  if (ready.failed !== undefined && !isAttached) return { failed: `Not folded: ${ready.failed}` }
  if (ready.failed !== undefined) $.ui.log(ready.failed)
  if (isAttached && (ready.view ?? '') === '') return { failed: 'Not folded: the thread holds nothing yet.' }
  if (!isAttached && (await isWithheld($))) return { failed: WITHHELD }
  return { old, args: sessionArgs(old, path), isAttached, instructions: ready.instructions }
}

/**
 * Folds the session once it has written `written`, its handoff, while the turn that wrote it
 * ends: the thread's view is built again, its newest turn now the handoff and its lines mostly
 * there from the build `/fold` ran first. Attached to a thread, it prints `ai view` (the
 * memory's view, then the thread's) and hands it to `carry`, which goes on in a new session.
 * Attached to none, it prints `ai view` and runs `/compact`, which `session.compact` answers with
 * that text and the handoff after it. Either way the new session then starts on `direction`.
 * Returns why it folds nothing, else undefined.
 */
async function fold(
  $: EngineInterface,
  written: string,
  direction: string,
  cancelled: AbortSignal,
): Promise<string | undefined> {
  folding = true
  toldInFold.clear()
  let isCarried = false
  try {
    const built = await build($, cancelled)
    if ('failed' in built) return built.failed
    const shown = await ai($, ['view', '--whole', ...built.args])
    if (shown.exitCode !== 0) return `Not folded: ${outcome(shown)}`
    if (cancelled.aborted) return 'Not folded: cancelled.'
    if (built.isAttached) {
      isCarried = true
      $.clock.after(0, () => carry($, built.old, shown.stdout, direction).finally(() => (folding = false)))
    } else {
      await $.state.set(prepared, { view: shown.stdout, handoff: written })
      $.clock.after(0, () =>
        $.command.run({ command: 'compact' }).then(
          () => begin($, direction),
          async (err: unknown) => $.ui.log(await handBack($, `Not folded: /compact failed. ${String(err)}`, direction)),
        ),
      )
    }
    return undefined
  } finally {
    if (!isCarried) folding = false
  }
}

/**
 * What `/reply` says when the prompt box took no text, by the engine's refusal; a hook's refusal
 * carries none. `unanswered` leaves it unknown whether the box took it. Typed by the engine's
 * refusals, so one it adds fails the type check rather than reading "undefined".
 */
const UNFILLED: Record<NonNullable<PromptFillResult['refusal']>, string> = {
  dialog: 'Not quoted: a dialog holds the prompt box.',
  no_composer: 'Not quoted: this session has no prompt box.',
  unanswered: 'Maybe not quoted: no app answered the prompt box.',
}

/**
 * `text` with `> ` before each line, `>` alone on an empty one, without the empty lines it
 * starts or ends with, as `ai thread reply` quotes.
 */
function quoted(text: string): string {
  return text
    .trimEnd()
    .replace(/^[\r\n]+/, '')
    .split(/\r?\n/)
    .map(line => line.trimEnd())
    .map(line => (line === '' ? '>' : `> ${line}`))
    .join('\n')
}

/**
 * What `/reply` quotes: the replies `refs` picks, as typed, which `ai thread reply` splits and
 * quotes; with none, the text selected with the mouse, else the latest answer. Either the quote,
 * or why there is none. What `ai thread reply` warns of beside a quote is logged: it read the
 * transcript alone.
 */
async function quotation($: EngineInterface, refs: string): Promise<{ text: string } | { failed: string }> {
  if (refs === '') {
    const selected = (await $.ui.selection())?.text ?? ''
    if (selected.trim() !== '') return { text: quoted(selected) }
  }
  const ran = await thread($, ['reply', ...(await session($)), '--', ...(refs === '' ? [] : [refs])])
  if (ran.exitCode !== 0) return { failed: outcome(ran) }
  return { text: ran.stdout }
}

/**
 * Puts what `/reply` with `refs` quotes into the prompt box at the cursor, so a draft stays,
 * with an empty line after it to answer on. Returns why it put nothing, else undefined.
 */
async function quote($: EngineInterface, refs: string): Promise<string | undefined> {
  const q = await quotation($, refs)
  if ('failed' in q) return `Not quoted: ${q.failed}`
  const filled = await $.prompt.fill({ text: `${q.text.trimEnd()}\n\n`, mode: 'insert' })
  if (filled.isFilled) return undefined
  return filled.refusal === undefined ? 'Not quoted: the prompt box did not take it.' : UNFILLED[filled.refusal]
}

/**
 * `command`'s words when it is one simple command, quoted only in single quotes or in double
 * quotes that hold no expansion; undefined for anything else.
 */
function words(command: string): string[] | undefined {
  const out: string[] = []
  let word: string | undefined
  for (let i = 0; i < command.length; i++) {
    const c = command[i]!
    if (c === ' ' || c === '\t') {
      if (word !== undefined) out.push(word)
      word = undefined
    } else if (c === "'" || c === '"') {
      const end = command.indexOf(c, i + 1)
      if (end < 0) return undefined
      const quoted = command.slice(i + 1, end)
      if (c === '"' && /[$`\\!]/.test(quoted)) return undefined
      word = (word ?? '') + quoted
      i = end
    } else if (SPECIAL.test(c)) {
      return undefined
    } else {
      word = (word ?? '') + c
    }
  }
  if (word !== undefined) out.push(word)
  return out
}

/** Whether `command` is one of `READS`, with no `--output` that would write a file. */
function isRead(command: string): boolean {
  const said = words(command)
  if (said === undefined || said.some(word => word.startsWith('--output'))) return false
  return READS.some(read => read.every((word, i) => said[i] === word))
}

async function recalled($: EngineInterface): Promise<AiRecall> {
  return (await $.state.get(recalls)).value ?? { forks: [], prompts: [] }
}

/** `state` with `prompt` no longer pending, and `fork` added when given. */
function known(state: AiRecall, prompt: string, fork?: string): AiRecall {
  const at = state.prompts.indexOf(prompt)
  const prompts = at < 0 ? state.prompts : state.prompts.toSpliced(at, 1)
  const forks = fork === undefined || state.forks.includes(fork) ? state.forks : [...state.forks, fork]
  return { forks, prompts }
}

/**
 * Starts a read-only fork on `direction`. The guard learns the fork's id from whichever comes
 * first: its first turn's start, which carries the prompt, or the spawn's answer, which covers a
 * prompt another plugin rewrote.
 */
async function recall($: EngineInterface, direction: string): Promise<CommandRunResult> {
  let template: string
  try {
    template = await $.fs.read(`${$.plugin.root}/prompts/recall.txt`)
  } catch (err) {
    return { text: `Not recalling: ${String(err)}` }
  }
  const prompt = template.replace('{direction}', () => direction)
  const before = await recalled($)
  await $.state.set(recalls, { ...before, prompts: [...before.prompts, prompt] })
  const spawned = await $.agent.spawn({ subagentType: 'fork', description: 'Recall', prompt })
  if (spawned.deny !== undefined || spawned.agentId !== undefined) {
    await $.state.set(recalls, known(await recalled($), prompt, spawned.agentId))
  }
  if (spawned.deny !== undefined) return { text: `Not recalling: ${spawned.deny}` }
  return { text: 'Recalling. The brief follows when the fork ends.', context: [RELAY] }
}

/**
 * Asks the session to brief the user on what they missed, aimed at `direction`. The command
 * leaves the model the instructions, then `CATCH_UP_REQUEST`, with `Direction:` and the direction
 * after it, goes in as the user's words once the command has returned. The brief is the answer
 * to that turn, in the main conversation, so the user can answer its items there.
 */
async function catchMeUp($: EngineInterface, direction: string): Promise<CommandRunResult> {
  let instructions: string
  try {
    instructions = await $.fs.read(`${$.plugin.root}/prompts/catch-me-up.txt`)
  } catch (err) {
    return { text: `Not catching you up: ${String(err)}` }
  }
  $.clock.after(0, async () => {
    const refused = await send($, direction === '' ? CATCH_UP_REQUEST : `${CATCH_UP_REQUEST} Direction: ${direction}`)
    if (refused !== undefined) $.ui.log(`Not catching you up: the request for the brief was refused (${refused}).`)
  })
  return { text: 'Writing a brief of what you missed.', context: [instructions] }
}

/** The other side of this session's thread, as `ai thread pair-name --running` prints it. */
type Other = Side & { running: boolean }
/** The other side of this session's thread, as `ai thread pair-name` prints it: its thread, and its sessions' name. */
type Side = { thread: string; name: string }
type Failed = { failed: string }

/** Whether `thread` is a pair, `<thread>.pair`, so the side running `/pair` briefs it. */
const isPair = (thread: string) => thread.endsWith('.pair')

/** What the other side reads: a brief, sent to a pair, else a critique, sent to its thread. */
const message = (to: { thread: string }) => (isPair(to.thread) ? 'brief' : 'critique')

/**
 * The other side of this session's thread, or what `ai` said: no thread, no pair. With
 * `running` false, `ai` is not asked whether a session of it runs, which takes it a
 * `claude agents` run: its thread is read from its name, `<project>.<thread>`, the project's
 * folder name holding no dot.
 */
async function otherSide($: EngineInterface): Promise<Other | Failed>
async function otherSide($: EngineInterface, running: false): Promise<Side | Failed>
async function otherSide($: EngineInterface, running = true): Promise<Other | Side | Failed> {
  const ran = await thread($, ['pair-name', ...(running ? ['--running'] : []), ...(await session($))])
  if (ran.exitCode !== 0) return { failed: outcome(ran) }
  const unread = { failed: `ai thread pair-name printed what the plugin cannot read: ${ran.stdout.trim()}` }
  if (!running) {
    const name = ran.stdout.trim()
    const dot = name.indexOf('.')
    return dot > 0 && dot < name.length - 1 ? { thread: name.slice(dot + 1), name } : unread
  }
  try {
    const other: unknown = JSON.parse(ran.stdout)
    if (
      typeof other === 'object' &&
      other !== null &&
      'thread' in other &&
      typeof other.thread === 'string' &&
      'name' in other &&
      typeof other.name === 'string' &&
      'running' in other &&
      typeof other.running === 'boolean'
    ) {
      return { thread: other.thread, name: other.name, running: other.running }
    }
  } catch {
    // Answered below.
  }
  return unread
}

/** `template` with the other side's thread for its `{pair}` and `{thread}`. */
const filledIn = (template: string, other: { thread: string }) =>
  template.replaceAll('{pair}', () => other.thread).replaceAll('{thread}', () => other.thread)

/**
 * Asks the session for its message to the other side of its thread, aimed at `direction`: a
 * brief for its pair, or, in a pair, its critique for its thread. The command leaves the model
 * the instructions, then a request naming the other side, with `Direction:` and the direction
 * after it, goes in as the user's words once the command has returned. `turn.complete` sends
 * the answer to that turn. Nothing is asked when the session has no pair, or the other side no
 * session running.
 */
async function pair($: EngineInterface, direction: string): Promise<CommandRunResult> {
  const other = await otherSide($)
  if ('failed' in other) return { text: other.failed }
  if (!other.running) {
    return {
      text: `Not sent: thread ${other.thread} has no session running to send it to. Start one: ai thread resume ${other.thread}`,
    }
  }
  const kind = message(other)
  let template: string
  try {
    template = await $.fs.read(`${$.plugin.root}/prompts/pair-${kind}.txt`)
  } catch (err) {
    return { text: `Not sent: ${String(err)}` }
  }
  const instructions = filledIn(template, other)
  const asking = `Write your ${kind} for ${other.thread}.`
  const request = direction === '' ? asking : `${asking} Direction: ${direction}`
  await $.state.set(pairing, { request, to: other.name, thread: other.thread })
  $.clock.after(0, async () => {
    const refused = await send($, request)
    if (refused === undefined) return
    const asked = (await $.state.get(pairing)).value
    if (asked?.request === request && asked.turnId === undefined) await $.state.set(pairing, null)
    $.ui.log(`Not sent: the request for the ${kind} was refused (${refused}).`)
  })
  return {
    text: `Writing the ${kind} for ${other.thread}. It goes to ${other.name} when the turn ends.`,
    context: [instructions],
  }
}

/** Sends `text`, the answer to `asked`, to the other side's session; says where it went, or why not. */
async function deliver($: EngineInterface, asked: NonNullable<AiPair>, text: string): Promise<string> {
  const kind = message(asked)
  let sent: SessionSendResult
  try {
    sent = await $.session.send({ to: asked.to, text })
  } catch (err) {
    sent = { isDelivered: false, reason: String(err) }
  }
  if (sent.isDelivered) return `The ${kind} is queued at ${asked.to}, the session of thread ${asked.thread}.`
  return `Not sent to ${asked.to}: ${sent.reason}. The ${kind} stands in this thread's record; /pair can be run again.`
}

/** Sends the answer to the turn `/pair` asked for, once `e`, the main conversation's turn, is it. */
async function paired($: EngineInterface, e: TurnCompleteInput): Promise<void> {
  const asked = (await $.state.get(pairing)).value
  if (asked?.turnId === undefined || e.turnId !== asked.turnId) return
  await $.state.set(pairing, null)
  if (e.reason !== 'answer' || e.answer.trim() === '') {
    $.ui.log(`Not sent to ${asked.to}: ${UNSENT[e.reason]}.`)
    return
  }
  $.ui.log(await deliver($, asked, e.answer))
}

/** Why the model may not message `to`, the other side of its thread, itself. */
const viaPair = (to: string) =>
  `Messages to ${to}, the other side of this thread's pair, go through /pair, which the user runs: your answer in that turn is what is sent. Tell the user what you want to send instead.`

/**
 * Whether the session is on a thread, as ai last said (`follow`), and what
 * `DISABLE_AUTO_COMPACT` held before the plugin set it, undefined while it has not. Held here
 * and not in `$.state`, which a `/clear` empties while the variable stays set.
 */
let isOnThread = false
let replaced: { value: string | undefined } | undefined

/**
 * Turns Claude Code's automatic compaction off when the session comes to be on a thread, and
 * back when it comes to be on none, as ai's answer says. An answer that failed and names no
 * thread leaves it as it is. Claude Code goes by the variable as it stands, so either takes
 * effect in a session under way. A `/clear` leaves it as it is, since the new session stays on
 * the thread (`keep`); when it does not, the end of its first turn says so.
 */
async function follow($: EngineInterface, { thread, failed }: Answer): Promise<void> {
  const isNow = thread !== undefined
  if (isNow === isOnThread || (!isNow && failed !== undefined)) return
  isOnThread = isNow
  await (isNow ? noAutoCompact($) : autoCompact($))
}

/**
 * Turns Claude Code's automatic compaction off for this session, unless the settings hold
 * `autoCompactEnabled: true`; says why when the engine keeps it on.
 */
async function noAutoCompact($: EngineInterface): Promise<void> {
  try {
    if ((await $.settings.read({ key: 'autoCompactEnabled' })) === true) return
    const value = await $.env.get('DISABLE_AUTO_COMPACT')
    const { deny } = await $.env.set('DISABLE_AUTO_COMPACT', '1')
    if (deny === undefined) replaced = { value }
    else $.ui.log(`${STAYS_ON}: ${deny}`)
  } catch (err) {
    $.ui.log(`${STAYS_ON}: ${String(err)}`)
  }
}

/**
 * Leaves automatic compaction to the user's settings again: undoes `noAutoCompact`, if it
 * turned it off; says why when the engine keeps it off.
 */
async function autoCompact($: EngineInterface): Promise<void> {
  if (replaced === undefined) return
  const { value } = replaced
  replaced = undefined
  try {
    const { deny } = await $.env.set('DISABLE_AUTO_COMPACT', value)
    if (deny !== undefined) $.ui.log(`${STAYS_OFF}: ${deny}`)
  } catch (err) {
    $.ui.log(`${STAYS_OFF}: ${String(err)}`)
  }
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    await $.command.register({
      name: 'fold',
      description:
        "ai: have Claude write a handoff, aimed at your direction when you give one, then go on in a new session that starts from your memory's view and the thread's, the handoff its newest turn, and starts on your direction; in a session attached to no thread, compact it to your memory's view and the handoff",
      argumentHint: '[direction]',
    })
    await $.command.register({
      name: 'ai',
      description:
        'ai: new <name> creates a thread and attaches this session to it; attach <name> attaches it to an existing thread; both name the session <project>.<name>; detach detaches it and names it from its conversation',
      argumentHint: 'new <name> | attach <name> | detach',
    })
    await $.command.register({
      name: 'recall',
      description:
        'ai: a read-only fork briefs you on your message from your memory, the thread and the repository',
      argumentHint: '<message>',
    })
    await $.command.register({
      name: 'catch-me-up',
      description:
        'ai: have Claude catch you up on what happened since your last message, aimed at your direction when you give one: what the thread is working towards and where it stands, what happened, and numbered open items to answer, each with a recommendation',
      argumentHint: '[direction]',
    })
    await $.command.register({
      name: 'pair',
      description:
        "ai: have Claude write a brief for this thread's pair, or in a pair its critique for its thread, aimed at your direction when you give one, and send it to the other side's session when the turn ends",
      argumentHint: '[direction]',
    })
    await $.command.register({
      name: 'reply',
      description:
        'ai: quote the text you selected, else the latest answer, into the prompt box; -N an older answer, N the answer to your message at turn N, #k one reply in it',
      argumentHint: '[-N | N | #k | -N#k | N#k ...]',
      immediate: true,
    })
    return next(e)
  })

  on('classic.SessionStart', async ($, e, next) => {
    const ended = cleared
    cleared = undefined
    await $.state.set(transcript, { session: e.session_id, path: e.transcript_path })
    const started = await next(e)
    if (e.source === 'clear' && ended !== undefined && ended !== e.session_id) {
      // A fold's own /clear is carried on by `carry`, with the view, whenever its start comes.
      if (!folded.delete(ended)) keep($, ended, e.session_id, e.transcript_path)
    }
    if (e.source === 'fork') {
      // On no thread, unless ai answers `keep` that another session went on in it.
      await follow($, {})
      keep($, undefined, e.session_id, e.transcript_path)
    }
    const event = eventOf('SessionStart', e.session_id, e.transcript_path)
    if (e.source === 'resume') await sync($, { ...event, source: e.source })
    if (e.source !== 'startup') return started
    const answer = await viewHook($, { ...event, source: e.source })
    const { view, failed } = answer
    if (failed !== undefined) $.ui.log(failed)
    await follow($, answer)
    if (view === undefined || view === '') return started
    return { ...started, additionalContext: [...(started.additionalContext ?? []), view] }
  })

  on('session.compact', async ($, e, next) => {
    if (e.agentId !== undefined) return next(e)
    const ready = (await $.state.get(prepared)).value
    if (!ready?.view) return next(e)
    await $.state.set(prepared, { view: '', handoff: '' })
    return {
      messages: [
        { role: 'user', text: ready.view, toolUses: [] },
        { role: 'assistant', text: ready.handoff, toolUses: [] },
      ],
    }
  })

  on('classic.Stop', async ($, e, next) => {
    const event = eventOf('Stop', e.session_id, e.transcript_path)
    $.clock.after(FLUSH_MS, () => sync($, event))
    return next(e)
  })

  on('session.end', async ($, e, next) => {
    // The session a /clear ends, for the start of the one in its place (`keep`).
    if (e.reason === 'clear') cleared = e.sessionId
    const ended = await next(e)
    await sync($, eventOf('SessionEnd', e.sessionId, await transcriptOf($, e.sessionId)))
    return ended
  })

  on('command.run', { command: 'fold' }, async ($, e, next) => {
    const direction = e.args.trim()
    if (folding) return { text: await handBack($, 'Not folded: a fold is under way.', direction) }
    const built = await build($, next.signal)
    return 'failed' in built
      ? { text: await handBack($, built.failed, direction) }
      : request($, direction, built.isAttached, built.instructions)
  })

  on('turn.complete', async ($, e, next) => {
    const ended = await next(e)
    if (e.agentId === undefined) await paired($, e)
    const asked = handoff
    if (e.agentId !== undefined || asked?.turnId === undefined || e.turnId !== asked.turnId) return ended
    handoff = undefined
    if (e.reason !== 'answer' || e.answer.trim() === '') {
      $.ui.log(await handBack($, `Not folded: ${UNWRITTEN[e.reason]}, so this session is as it was.`, asked.direction))
      return ended
    }
    const failed = await fold($, e.answer, asked.direction, next.signal)
    $.ui.log(failed === undefined ? 'Folding.' : await handBack($, failed, asked.direction))
    return ended
  })

  on('command.run', { command: 'reply' }, async ($, e) => {
    const failed = await quote($, e.args.trim())
    return failed === undefined ? {} : { text: failed }
  })

  on('command.run', { command: 'ai' }, async ($, e) => {
    const [sub, ...rest] = e.args.trim().split(/\s+/)
    if (sub === 'new' && rest.length === 1) {
      const made = await thread($, ['new', rest[0]!])
      if (made.exitCode !== 0) return { text: outcome(made) }
      return { text: `Created thread ${rest[0]}. ${await attach($, rest[0]!)}` }
    }
    if (sub === 'attach' && rest.length === 1) return { text: await attach($, rest[0]!) }
    if (sub === 'detach' && rest.length === 0) return { text: await detach($) }
    return { text: USAGE }
  })

  on('command.run', { command: 'recall' }, async ($, e) => {
    const direction = e.args.trim()
    return direction === '' ? { text: RECALL_USAGE } : recall($, direction)
  })

  on('command.run', { command: 'catch-me-up' }, async ($, e) => catchMeUp($, e.args.trim()))

  on('command.run', { command: 'pair' }, async ($, e) => pair($, e.args.trim()))

  on('session.send', async ($, e, next) => {
    if (e.origin.kind !== 'model') return next(e)
    const named = await thread($, ['pair-name', ...(await session($))])
    if (named.exitCode === 0) {
      const other = named.stdout.trim()
      return e.to.trim() === other ? { isDelivered: false, reason: viaPair(other) } : next(e)
    }
    if (named.exitCode === NOT_ATTACHED || named.exitCode === NO_PAIR) return next(e)
    return {
      isDelivered: false,
      reason: `ai: the pair guard could not tell this thread's pair, so it refuses what the model sends. ${outcome(named)}`,
    }
  }).catch(($, e, next) =>
    next.called ? next(e) : { isDelivered: false, reason: 'ai: the pair guard failed, so it refuses.' },
  )

  on('turn.start', async ($, e, next) => {
    if (e.agentId === undefined) {
      if (handoff !== undefined && handoff.turnId === undefined && e.text === handoff.request) handoff.turnId = e.turnId
      const asked = (await $.state.get(pairing)).value
      if (asked && asked.turnId === undefined && e.text === asked.request) {
        await $.state.set(pairing, { ...asked, turnId: e.turnId })
      }
      return next(e)
    }
    const state = await recalled($)
    if (state.prompts.includes(e.text)) await $.state.set(recalls, known(state, e.text, e.agentId))
    return next(e)
  })

  // The recall guard's `.catch` answers for this handler too, and refuses a call that has not gone to
  // `next`. So nothing before `next` may fail: `rulesOn` is async, and a rejection of it gives no rules.
  // It is caught here, not where it is awaited, or it would be unhandled when `next` rejects first.
  on('tool.call', { tool: 'Bash' }, async ($, e, next) => {
    const asked = rulesOn($, e.command).catch(() => undefined)
    const ran = await next(e)
    const rules = await asked
    if (ran.deny !== undefined || rules === undefined || rules === '') return ran
    return { ...ran, context: [...(ran.context ?? []), rules] }
  })

  on('tool.call', async ($, e, next) => {
    if (e.agentId === undefined || !(await recalled($)).forks.includes(e.agentId)) return next(e)
    if (READERS.has(e.tool) || (e.tool === 'Bash' && isRead(e.command))) return next(e)
    return { deny: REFUSED }
  }).catch(($, e, next) => (next.called ? next(e) : { deny: 'ai: the recall guard failed, so it refuses.' }))
}
