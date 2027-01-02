// The page's own script. The server decides what the page shows and Datastar puts it there; this
// sends what the reader does, and carries out what no HTML can: the address, the reader's place in the
// thread, and the message field.
//
// Datastar's attributes that hold code (`data-on:click` and the like) are not used: the page's policy
// forbids what Datastar would do to run them. So nothing in the page's HTML can run, whoever wrote it.
import { actions, effect, mergePatch, root } from '/datastar.js'

const THREADS = '/threads/'
const byId = (id) => document.getElementById(id)
const lost = byId('lost')

// The page's tab on the server: its id, how many of the page's events it has, and the number of the
// last request to bring a block into sight that the page carried out. The server gives the id, and a
// new one if it no longer has the tab; then everything counts from the beginning.
let tab = { id: '', taken: 0, shown: 0 }

const post = (path, body) => fetch(path, {
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify(body),
}).then((answer) => answer.status, () => 0)

// What the reader did that the server does not know of yet: the addresses the page has had, and where he
// went in the thread. They go one at a time, in order. One that was not taken is sent again, later each
// time: the connection may be lost, or the tab have ended and not be replaced yet (404).
let done = []
let isSending = false
let wake = () => {}
const tell = (what) => {
  done.push(what)
  wake()
  send()
}
const pick = (address) => tell({ open: address })
const send = async () => {
  if (isSending) return
  isSending = true
  let pause = 250
  while (done.length) {
    const to = tab
    const event = { tab: to.id, number: to.taken + 1, ...done[0] }
    const status = to.id ? await post('/events', event) : 404
    if (to !== tab) continue
    if (status === 204) {
      to.taken++
      lost.hidden = true
    }
    if (status === 204 || status === 400) {
      done.shift()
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
  const { pathname, search } = link
  if (location.pathname !== pathname) history.pushState(null, '', pathname)
  // A branch that the address named is not the one any more.
  else if (search && location.search) history.replaceState(null, '', pathname)
  pick(pathname + search)
})
const here = () => location.pathname + location.search
addEventListener('popstate', () => pick(here()))

// The button that brings the sidebar back goes as it does. A reader with a keyboard goes on from the one
// that hides it again.
let isByKey = false
byId('show-sidebar').addEventListener('click', (event) => { isByKey = event.detail === 0 })
byId('show-sidebar').addEventListener('toggle', ({ newState }) => {
  if (newState === 'closed' && isByKey) document.querySelector('.sidebar-head button').focus()
  isByKey = false
})

// The message field of the open thread. The server draws it and its buttons; what is typed stays in the
// page until it is sent. `drafts` has for each thread, by its address, the text and the harness as they are
// in its field, or were when another thread took its place, whether a message is on its way to `ai app`, the
// text of one whose answer was lost, and the last failure that gave its text back. Each start of `ai app`
// numbers its failures from 1, so a failure is known by its run too.
const drafts = new Map()
const draftOf = (thread) => {
  if (!drafts.has(thread)) drafts.set(thread, { text: '', harness: '', isAsking: false, kept: '', failure: { run: '', number: 0 } })
  return drafts.get(thread)
}
let field, text, feed, live
let isClosed = false
let least = 0 // the height that was set by dragging

const isOpen = () => text && !isClosed
const isTall = () => byId('thread').classList.contains('writes')

// A reader at the end of the thread stays there when something is added, or when the field grows. A
// scroll in the same moment as such a change says nothing of the reader. The page holds a part of the
// thread, whose end is the thread's while nothing stands below it.
let isAtEnd = false
// Whether he is on his way to an end that the page does not have yet: to what he has just written there. It
// ends with the first thing that he does in the thread himself.
let isToEnd = false
let size = ''
const sizeNow = () => `${feed.clientWidth} ${feed.clientHeight} ${feed.scrollHeight}`
const isScrolledToEnd = () =>
  !!feed && byId('later').hidden && feed.scrollHeight - feed.scrollTop - feed.clientHeight < 4
const toEnd = () => { feed.scrollTop = feed.scrollHeight }
const measure = () => {
  size = sizeNow()
  // The field keeps to the edges of the messages, which a scrollbar moves.
  field?.style.setProperty('--scrollbar', `${feed.offsetWidth - feed.clientWidth}px`)
}
const follower = new ResizeObserver(() => {
  if (!feed.isConnected || isTall()) return
  if (isAtEnd) toEnd()
  if (size !== sizeNow()) {
    measure()
    reach()
  }
})
const goToEnd = () => {
  isAtEnd = true
  toEnd()
  isToEnd = !byId('later').hidden
  if (!isToEnd) return
  reached = ''
  tell({ end: null })
}

// The server is asked for more of the thread while the reader is still this many pixels from its edge on
// the page. It has the block that stands there, so that one asked for twice moves the page once. `reached`
// is what was asked for last, for as long as that block stands there.
const NEAR = 2500
let reached = ''
const reach = () => {
  if (!feed?.isConnected || isTall() || isToEnd) return
  const first = feed.querySelector(':scope > .block')
  if (!first) return
  let last = byId('later')
  while (!last.matches('.block')) last = last.previousElementSibling
  if (reached !== `earlier ${first.id}` && reached !== `later ${last.id}`) reached = ''
  const ask = (way, block) => {
    const at = `${way} ${block.id}`
    if (byId(way).hidden || at === reached) return
    reached = at
    tell({ [way]: block.id })
  }
  const { scrollTop, scrollHeight, clientHeight } = feed
  if (scrollTop < NEAR) ask('earlier', first)
  else if (scrollHeight - scrollTop - clientHeight < NEAR) ask('later', last)
}

// Whatever the server adds or takes away above what the reader sees, that stays where it is. `held` is a
// block in sight, and where it was before the first of the changes that the next picture shows.
let held
const hold = () => {
  if (held || !feed?.isConnected) return
  const top = feed.getBoundingClientRect().top
  let inSight
  if (!isAtEnd) {
    for (const block of feed.querySelectorAll('.block')) {
      const { bottom, top: start } = block.getBoundingClientRect()
      if (bottom <= top) continue
      // One that stands at the edge of what was read can become part of a longer one.
      inSight = [...(inSight ?? []), { block, start }]
      if (inSight.length === 3) break
    }
  }
  held = { of: feed, inSight }
  requestAnimationFrame(release)
}
const release = () => {
  const { of, inSight } = held ?? {}
  held = undefined
  if (!of || of !== feed || !feed.isConnected) return
  if (isToEnd && byId('later').hidden) isToEnd = false
  const still = inSight?.find(({ block }) => block.isConnected)
  // The maximised field has the place of the thread, which is brought to its end when it comes back.
  if (isAtEnd) isTall() || toEnd()
  else if (still) feed.scrollTop += still.block.getBoundingClientRect().top - still.start
  if (isTall()) return
  measure()
  reach()
}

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
  // It went to a branch that was made for the message, and is not there any more.
  const way = back.find(({ to }) => to === here())
  if (way) {
    history.replaceState(null, '', way.from)
    pick(way.from)
  }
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

// Sets up a thread that the server has just put on the page, and its field.
const settle = () => {
  const shown = document.querySelector('#thread > .feed')
  if (shown !== feed) {
    follower.disconnect()
    feed = shown
    live = feed && byId('live')
    reached = size = ''
    isToEnd = false
    isAtEnd = isScrolledToEnd()
    feed?.addEventListener('scroll', () => {
      if (!isToEnd && !isTall() && sizeNow() === size) isAtEnd = isScrolledToEnd()
      reach()
    }, { passive: true })
    for (const does of ['wheel', 'pointerdown', 'keydown', 'touchstart']) {
      feed?.addEventListener(does, () => { isToEnd = false }, { passive: true })
    }
    if (feed) for (const part of [feed, live]) follower.observe(part)
    requestAnimationFrame(reach)
  }
  const now = document.querySelector('#message-field textarea')
  if (now !== text) {
    text = now
    field = text?.closest('.compose')
    if (!text) return
    const draft = draftOf(field.dataset.thread)
    write(draft.text)
    if (least) field.style.setProperty('--least', `${least}px`)
    size = ''
    if (isClosed) close()
  }
  // No merge changes the menu, and while the page was away a whole turn can have gone to the other harness.
  const choice = field?.querySelector('select')
  if (choice) choice.value = draftOf(field.dataset.thread).harness || field.querySelector('.through').dataset.harness
  // The thread may have another name by now.
  const name = document.querySelector('#title-bar .of')?.textContent
  const to = `Message to ${name}`
  if (text && name && text.placeholder !== to) text.placeholder = text.ariaLabel = to
  giveBack()
}

// Asks `ai app` for something that it may refuse, and shows why by the field. Whether it was done, and
// whether that is known, and what it answered, if that is more.
const ask = async (path, body) => {
  let isLost = false
  let said
  const why = await fetch(path, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  }).then(
    async (answer) => {
      if (!answer.ok) return await answer.text() || `ai app answered ${answer.status}.`
      if (answer.status !== 204) said = await answer.json()
      return ''
    },
  ).catch(() => {
    isLost = true
    return 'ai app does not answer.'
  })
  if (text && field.dataset.thread === body.thread) {
    field.querySelector('.refused').textContent = why
    if (why && isClosed) open()
  }
  return { isDone: !why, isLost, said }
}

// A message landed on another branch of the open thread than the page shows: it goes there. The way back
// leads to what it showed.
const goTo = ({ show, shown }) => {
  history.replaceState(null, '', shown)
  history.pushState(null, '', show)
  pick(show)
}

const submit = async () => {
  const { thread } = field.dataset
  const draft = draftOf(thread)
  const typed = text.value
  const message = typed.replace(/^\s*\n|\s+$/g, '')
  if (!message || draft.isAsking) return
  // The one that the page shows.
  const harness = field.querySelector('select')?.value ?? field.querySelector('.through').dataset.harness
  draft.isAsking = true
  const { isDone, isLost, said } = await ask('/send', { tab: tab.id, thread, harness, text: message, failure: draft.failure })
  draft.isAsking = false
  // It stays in the field. It may have been taken all the same, and then fail.
  draft.kept = isLost ? message : ''
  const isShown = text && field.dataset.thread === thread
  if (said && location.pathname === thread) goTo(said)
  if (isDone) {
    // What was typed meanwhile stays.
    const rest = draft.text.startsWith(typed) ? draft.text.slice(typed.length) : draft.text
    if (isShown) {
      write(rest)
      setTall(false)
      goToEnd()
    } else draft.text = rest
    // The conversation has it now, and another page may choose another.
    if (draft.harness === harness) draft.harness = ''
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
    // The new tab began at the address that the page had when it asked. What was told since then may
    // have gone to the old tab alone, so the new one is told the present address if that is another.
    done = []
    reached = ''
    if (isToEnd) isToEnd = isAtEnd = false
    requestAnimationFrame(reach)
    if (here() !== asked) pick(here())
  }
  if (number <= tab.shown) return
  tab.shown = number
  // What was said from the page comes after the thread's last block.
  if (live?.firstElementChild) toEnd()
  else document.getElementById(block)?.scrollIntoView({ block: 'nearest' })
  // Less than a line is left below it.
  if (feed && byId('later').hidden && feed.scrollHeight - feed.scrollTop - feed.clientHeight < 32) toEnd()
  isAtEnd = isScrolledToEnd()
})

// The stream of what the page shows. Datastar closes it when the tab is hidden, and asks for another
// when it is shown or the connection was lost. It reads the payload again each time.
const page = {
  get tab() { return tab.id },
  get address() { return asked = here() },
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

// Before Datastar makes the change.
document.addEventListener('datastar-fetch', ({ detail: { type } }) => {
  if (type === 'datastar-patch-elements') hold()
}, true)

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
