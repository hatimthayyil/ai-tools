// The page's own script. The server decides what the page shows and Datastar puts it there; this
// sends what the reader does, and carries out what no HTML can: the address, bringing a block into
// sight, and the message field.
//
// Datastar's attributes that hold code (`data-on:click` and the like) are not used: the page's policy
// forbids what Datastar would do to run them. So nothing in the page's HTML can run, whoever wrote it.
import { actions, effect, mergePatch, root } from '/datastar.js'

const THREADS = '/threads/'
const lost = document.getElementById('lost')

// The page's tab on the server: its id, how many of the page's events it has, and the number of the
// last request to bring a block into sight that the page carried out. The server gives the id, and a
// new one if it no longer has the tab; then everything counts from the beginning.
let tab = { id: '', taken: 0, shown: 0 }

const post = (path, body) => fetch(path, {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify(body),
}).then((answer) => answer.status, () => 0)

// The addresses the page has had that the server does not know of yet. They go one at a time, in order.
// One that was not taken is sent again, later each time: the connection may be lost, or the tab have
// ended and not be replaced yet (404).
let picked = []
let isSending = false
let wake = () => {}
const pick = (address) => {
  picked.push(address)
  wake()
  send()
}
const send = async () => {
  if (isSending) return
  isSending = true
  let pause = 250
  while (picked.length) {
    const to = tab
    const event = { tab: to.id, number: to.taken + 1, open: picked[0] }
    const status = to.id ? await post('/events', event) : 404
    if (to !== tab) continue
    if (status === 204) {
      to.taken++
      lost.hidden = true
    }
    if (status === 204 || status === 400) {
      picked.shift()
      pause = 250
      continue
    }
    if (status !== 404) lost.hidden = false
    await new Promise((resolve) => {
      wake = resolve
      setTimeout(resolve, pause)
    })
    pause = Math.min(2 * pause, 5000)
  }
  isSending = false
}

// The address is the reader's: it changes when he picks a thread, and not for what the server sends.
// The view follows it.
document.addEventListener('click', (event) => {
  if (event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
  const link = event.target.closest(`a[href^="${THREADS}"]`)
  if (!link) return
  event.preventDefault()
  // In a narrow window the list is a drawer.
  if (link.closest('#sidebar:popover-open')) document.getElementById('sidebar').hidePopover()
  const { pathname } = link
  if (location.pathname !== pathname) history.pushState(null, '', pathname)
  pick(pathname)
})
addEventListener('popstate', () => pick(location.pathname))

// The message field of the open thread. The server draws it and its buttons; what is typed stays in the
// page until it is sent. `drafts` has for each thread, by its address, the text and the harness as they are
// in its field, or were when another thread took its place, whether a message is on its way to `ai app`, the
// text of one whose answer was lost, and the last failure that gave its text back. Each start of `ai app`
// numbers its failures from 1, so a failure is known by its run too.
const byId = (id) => document.getElementById(id)
const drafts = new Map()
const draftOf = (thread) => {
  if (!drafts.has(thread)) drafts.set(thread, { text: '', harness: '', isAsking: false, kept: '', failure: { run: '', number: 0 } })
  return drafts.get(thread)
}
let field, text, feed, live
let isClosed = false
let least = 0 // the height that was set by dragging

const isOpen = () => text && !isClosed
const isTall = () => field.parentElement.classList.contains('writes')

// A reader at the end of the thread stays there when something is added, or when the field grows. A
// scroll in the same moment as such a change says nothing of the reader.
let isAtEnd = false
let size = ''
const sizeNow = () => `${feed.clientWidth} ${feed.clientHeight} ${feed.scrollHeight}`
const isScrolledToEnd = () => !!feed && feed.scrollHeight - feed.scrollTop - feed.clientHeight < 4
const toEnd = () => { feed.scrollTop = feed.scrollHeight }
const follower = new ResizeObserver(() => {
  if (!feed.isConnected || isTall()) return
  if (isAtEnd) toEnd()
  if (size !== sizeNow()) {
    size = sizeNow()
    // The field keeps to the edges of the messages, which a scrollbar moves.
    field.style.setProperty('--scrollbar', `${feed.offsetWidth - feed.clientWidth}px`)
  }
})

// As tall as its text, up to what the style sheet lets it be.
const fit = () => {
  if (isClosed || isTall()) return
  text.style.blockSize = 'auto'
  text.style.blockSize = `${text.scrollHeight}px`
}

const write = (value) => {
  text.value = value
  draftOf(field.dataset.thread).text = value
  fit()
}

// The tallest that the text can be while something of the messages still shows.
const room = () => {
  const { paddingBlockStart, paddingBlockEnd } = getComputedStyle(feed)
  return feed.clientHeight + text.offsetHeight - parseFloat(paddingBlockStart) - parseFloat(paddingBlockEnd)
}
const setHeight = (height) => {
  const most = room()
  least = Math.max(0, Math.min(height, most))
  field.style.setProperty('--least', `${least}px`)
  fit()
  byId('resize-handle').ariaValueMax = Math.round(most)
  byId('resize-handle').ariaValueNow = text.offsetHeight
}

const setTall = (tall) => {
  field.parentElement.classList.toggle('writes', tall)
  const button = byId('expand')
  button.ariaPressed = String(tall)
  button.title = button.ariaLabel = tall ? 'Restore' : 'Maximise'
  text.style.blockSize = ''
  fit()
}

// Closed, the field is a bar with the start of the text in it, or else what the empty field shows.
const close = () => {
  setTall(false)
  isClosed = true
  const start = text.value.trim().slice(0, 300)
  const bar = field.querySelector('.compose-bar')
  bar.firstElementChild.textContent = start || text.placeholder
  bar.classList.toggle('held', start !== '')
  field.classList.add('closed')
}
const open = () => {
  isClosed = false
  field.classList.remove('closed')
  fit()
}
const leave = () => {
  close()
  feed.focus({ preventScroll: true, focusVisible: false })
}

// Gives back to the field the text of what failed to be sent, before what is typed there. While a message is
// on its way, the field has its text still, so that waits for the answer.
const giveBack = () => {
  if (!text) return
  const draft = draftOf(field.dataset.thread)
  if (draft.isAsking) return
  const failures = [...byId('message-failures').children].map((p) => p.dataset)
  const last = draft.failure
  const back = failures.filter(({ run, number }) => run !== last.run || number > last.number)
  if (!back.length) return
  const { run, number } = back.at(-1)
  draft.failure = { run, number: Number(number) }
  const texts = back.map(({ unsent }) => unsent).filter((unsent) => unsent && unsent !== draft.kept)
  draft.kept = ''
  if (texts.length) {
    const before = texts.join('\n\n') + (text.value && '\n\n')
    const { selectionStart, selectionEnd } = text
    write(before + text.value)
    text.setSelectionRange(before.length + selectionStart, before.length + selectionEnd)
  }
  if (isClosed) open()
}

// Sets up a field that the server has just put on the page.
const settle = () => {
  const now = document.querySelector('#message-field textarea')
  if (now !== text) {
    follower.disconnect()
    text = now
    field = text?.closest('.compose')
    feed = text && document.querySelector('#thread > .feed')
    live = text && byId('live')
    if (!text) return
    const draft = draftOf(field.dataset.thread)
    write(draft.text)
    const choice = field.querySelector('select')
    if (draft.harness && choice) choice.value = draft.harness
    if (least) field.style.setProperty('--least', `${least}px`)
    if (isClosed) close()
    isAtEnd = isScrolledToEnd()
    size = ''
    feed.addEventListener('scroll', () => {
      if (sizeNow() === size) isAtEnd = isScrolledToEnd()
    }, { passive: true })
    follower.observe(feed)
    follower.observe(live)
  }
  giveBack()
}

// Asks `ai app` for something that it may refuse, and shows why by the field. Whether it was done, and
// whether that is known.
const ask = async (path, body) => {
  let isLost = false
  const why = await fetch(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  }).then(
    async (answer) => answer.ok ? '' : await answer.text() || `ai app answered ${answer.status}.`,
  ).catch(() => {
    isLost = true
    return 'ai app does not answer.'
  })
  if (text && field.dataset.thread === body.thread) {
    field.querySelector('.refused').textContent = why
    if (why && isClosed) open()
  }
  return { isDone: !why, isLost }
}

const submit = async () => {
  const { thread } = field.dataset
  const draft = draftOf(thread)
  const typed = text.value
  const message = typed.replace(/^\s*\n|\s+$/g, '')
  if (!message || draft.isAsking) return
  // The one that the page shows.
  const harness = field.querySelector('select')?.value ?? field.querySelector('.harness-name').dataset.harness
  draft.isAsking = true
  const { isDone, isLost } = await ask('/send', { thread, harness, text: message, failure: draft.failure })
  draft.isAsking = false
  // It stays in the field. It may have been taken all the same, and then fail.
  draft.kept = isLost ? message : ''
  const isShown = text && field.dataset.thread === thread
  if (isDone) {
    // What was typed meanwhile stays.
    const rest = draft.text.startsWith(typed) ? draft.text.slice(typed.length) : draft.text
    if (isShown) {
      write(rest)
      setTall(false)
      isAtEnd = true
      toEnd()
    } else draft.text = rest
  }
  if (isShown) giveBack()
}

document.addEventListener('input', ({ target }) => {
  if (target === text) {
    draftOf(field.dataset.thread).text = text.value
    const refused = field.querySelector('.refused')
    if (refused.firstChild) refused.textContent = ''
    fit()
  } else if (target.matches('.through select')) {
    draftOf(field.dataset.thread).harness = target.value
  }
})

// A click outside the open field closes it, unless it ends a selection of text or is on what acts by
// itself. A press that began in the field, such as a drag of its handle, is not outside.
let isPressedInside = false
document.addEventListener('pointerdown', ({ target }) => {
  isPressedInside = !!target.closest('.compose-box')
}, true)
document.addEventListener('click', (event) => {
  const { target } = event
  const isInside = isPressedInside || target.closest('.compose-box')
  isPressedInside = false
  if (isInside || !isOpen() || getSelection().toString()) return
  if (!target.closest('input, textarea, select, .feed a, .feed button, .feed summary')) close()
}, true)

document.addEventListener('click', (event) => {
  const button = event.target.closest('button')
  // The second click of a double one would stop what the first has sent.
  if (!button || !text || event.detail > 1) return
  const { thread } = field.dataset
  if (button.dataset.option) {
    const question = Number(button.closest('[data-question]').dataset.question)
    ask('/answer', { thread, question, option: button.dataset.option })
  } else if (button.id === 'send') {
    if (button.dataset.does === 'stop') ask('/stop', { thread })
    else submit()
    text.focus()
  } else if (button.id === 'expand') {
    setTall(!isTall())
    text.focus()
  } else if (button.id === 'close-field') leave()
  else if (button.matches('.compose-bar')) {
    open()
    text.focus()
  }
})

// Whether the key is the letter R. On a keyboard for letters of another script it goes by its place.
const isR = ({ key, code }) => /^[\x20-\x7e]$/.test(key) ? key === 'r' : code === 'KeyR'

document.addEventListener('keydown', (event) => {
  const { key, target } = event
  if (!text || event.isComposing || event.defaultPrevented) return
  if (event.ctrlKey || event.altKey || event.metaKey) return
  if (target === text && key === 'Enter' && !event.shiftKey) {
    event.preventDefault()
    submit()
    return
  }
  if (event.shiftKey) return
  if (target.id === 'resize-handle' && (key === 'ArrowUp' || key === 'ArrowDown')) {
    event.preventDefault()
    setHeight(text.offsetHeight + (key === 'ArrowUp' ? 24 : -24))
  } else if (key === 'Escape' && !isClosed) {
    // It closes the drawer first.
    if (document.querySelector('#sidebar:popover-open')) return
    event.preventDefault()
    leave()
  } else if (isClosed && (isR(event) || key === 'Enter')) {
    if (target.closest('input, textarea, select') || (key === 'Enter' && target.closest('a, button, summary'))) return
    event.preventDefault()
    open()
    text.focus()
  }
})

document.addEventListener('pointerdown', (event) => {
  if (event.target.id !== 'resize-handle' || event.button) return
  event.preventDefault()
  const handle = event.target
  if (isTall()) setTall(false)
  const start = text.offsetHeight + event.clientY
  const drag = (move) => setHeight(start - move.clientY)
  handle.setPointerCapture(event.pointerId)
  handle.addEventListener('pointermove', drag)
  handle.addEventListener('lostpointercapture', () => handle.removeEventListener('pointermove', drag), { once: true })
})

// The signals the server sets. An effect that is the first to name a signal does not see it change.
mergePatch({ tab: '', show: { number: 0, block: '' } })

// The address that the page named when it last asked for its stream.
let asked

// The server asks for a block once it is on the page. 'nearest' scrolls no further than it must, and
// shows the start of a block that is taller than the feed.
effect(() => {
  const { tab: id, show: { number, block } } = root
  if (id !== tab.id) {
    tab = { id, taken: 0, shown: 0 }
    // The new tab began at the address that the page had when it asked. What was picked since then may
    // have gone to the old tab alone, so the new one is told the present address if that is another.
    picked = []
    if (location.pathname !== asked) pick(location.pathname)
  }
  if (number <= tab.shown) return
  tab.shown = number
  // What was said from the page comes after the thread's last block.
  if (live?.firstElementChild) toEnd()
  else document.getElementById(block)?.scrollIntoView({ block: 'nearest' })
  isAtEnd = isScrolledToEnd()
})

// The stream of what the page shows. Datastar closes it when the tab is hidden, and asks for another
// when it is shown or the connection was lost. It reads the payload again each time.
const page = {
  get tab() { return tab.id },
  get address() { return asked = location.pathname },
  get shown() { return tab.shown },
}
const follow = () => actions.get(
  { el: document.body, cleanups: new Map(), error: (what, about) => Object.assign(new Error(what), about) },
  '/events',
  { payload: page, retry: 'always', retryMaxCount: Infinity, retryMaxWait: 5000 },
)

// Datastar looks at whether the tab is hidden only when that changes. A page that is opened in the
// background would hold one of the few connections that a browser has for the server, so it waits.
const begin = () => {
  if (document.hidden) return
  document.removeEventListener('visibilitychange', begin)
  follow()
}
document.addEventListener('visibilitychange', begin)
begin()

document.addEventListener('datastar-fetch', ({ detail: { type } }) => {
  if (type === 'retrying') lost.hidden = false
  if (type.startsWith('datastar-patch')) {
    lost.hidden = true
    settle()
    wake()
  }
})

// Without this goodbye the server would keep the tab for hours.
addEventListener('pagehide', () => {
  if (!tab.id) return
  const goodbye = new Blob([JSON.stringify({ tab: tab.id })], { type: 'application/json' })
  navigator.sendBeacon('/leave', goodbye)
})
