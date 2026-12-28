// The script of the pages of a thread's shape. The server draws each page whole. This moves the selection by the
// keys, opens the tool calls, goes back from a sidethread to where the reader came from, and keeps the reader's
// place while the page follows its thread.
//
// What is selected is in the address of the page, so that the page opens there again. Datastar puts what a call
// says on the page, and what is new in the thread. As in page.js, none of its attributes that hold code is used.
import { actions } from '/datastar.js'

const feed = document.querySelector('.feed')
const errorOf = (what, why) => Object.assign(new Error(what), why)

// ----- The selection -----

// What can be selected: every item, those of a run of tool calls each by itself. `starts` are those under a bar.
let units
let starts
const UNIT = '.block:not(.tools), .use'
const list = () => {
  units = [...feed.querySelectorAll(UNIT)]
  starts = new Set(units.filter((unit) => {
    const above = unit.matches('.use:first-child') ? unit.parentElement : unit
    return above.previousElementSibling?.matches('.turn')
  }))
}
list()

let selected
const spanOf = (element) => {
  const { top, bottom } = element.getBoundingClientRect()
  return [top, bottom]
}
// The feed's box, less the bar that stays at its top.
const screen = () => {
  const [top, bottom] = spanOf(feed)
  return [top + (feed.querySelector('.turn')?.offsetHeight ?? 0), bottom]
}
const isInSight = (unit) => {
  const [[top, bottom], [start, end]] = [spanOf(unit), screen()]
  return bottom > start + 1 && top < end - 1
}
// Scrolls no further than it must. What is longer than the screen is shown from its start.
const show = (unit) => {
  const [[top, bottom], [start, end]] = [spanOf(unit), screen()]
  if (top < start || bottom - top > end - start) feed.scrollTop += top - start
  else if (bottom > end) feed.scrollTop += bottom - end
}
// The browser takes only so many changes of the address in a while, so a key that is held down makes one.
let keeping
const keepAddress = () => {
  clearTimeout(keeping)
  const id = selected?.id
  if (id && location.hash !== `#${id}`) history.replaceState(null, '', `#${id}`)
}
const mark = () => {
  selected?.classList.add('selected')
  selected?.setAttribute('aria-current', 'true')
}
const select = (unit) => {
  selected?.classList.remove('selected')
  selected?.removeAttribute('aria-current')
  selected = unit
  mark()
  clearTimeout(keeping)
  keeping = setTimeout(keepAddress, 300)
}

// ----- Other pages -----

// By which item the reader went into each sidethread, for as long as the browser's tab is open.
const BACK = /^\/shape\/[^/]+\/[^/]+\/sidethread\/[^/]+/
const back = ({ pathname }) => `back ${pathname.match(BACK)?.[0]}`
const leave = (link) => {
  keepAddress()
  if (!link.matches('.in')) return
  try {
    sessionStorage.setItem(back(link), location.pathname + location.hash)
  } catch {}
}
const follow = (link) => {
  leave(link)
  location.assign(link.href)
}
const goUp = () => {
  let to = null
  try {
    if (BACK.test(location.pathname)) to = sessionStorage.getItem(back(location))
  } catch {}
  to ??= document.querySelector('a.up')?.href
  if (!to) return
  keepAddress()
  location.assign(to)
}
// `end` is the place to arrive at: the page has no element of that name but for `end`.
const turnPage = (rel, end) => {
  const link = feed.querySelector(`a[rel="${rel}"]`)
  if (!link) return
  keepAddress()
  const to = new URL(link.href)
  to.hash = end
  location.assign(to)
}

// ----- The reader's place -----

// It is taken before Datastar changes the page, and put back after: the units in sight, and where each was.
let place
// Whether the stream has changed the page since its last drawing was whole.
let isChanged = false
const isAtEnd = () => feed.scrollHeight - feed.clientHeight - feed.scrollTop < 40
const takePlace = () => {
  place ??= {
    isAtEnd: isAtEnd(),
    units: units.filter(isInSight).map((unit) => ({ unit, top: spanOf(unit)[0] })),
  }
}
// A reader who was at the end is there again if the page `goesOn`: if what changed it is the thread.
const putBack = (goesOn) => {
  const kept = place?.units.find(({ unit }) => unit.isConnected)
  if (goesOn && place?.isAtEnd) feed.scrollTop = feed.scrollHeight
  else if (kept) feed.scrollTop += spanOf(kept.unit)[0] - kept.top
  place = null
}
// Datastar listens on the document, so the window hears of a change before Datastar makes it.
addEventListener('datastar-fetch', ({ detail: { type, el } }) => {
  if (type !== 'datastar-patch-elements') return
  takePlace()
  isChanged ||= el === document.body
}, true)

// ----- Tool calls -----

const NO_ANSWER = 'No answer from the server. If ai app was started anew, open the address it printed.'

// What each item asked for last. An earlier question is broken off, and its end says nothing.
const asked = new WeakMap()
const ask = async (unit, url, goesOn = false) => {
  const question = {}
  asked.set(unit, question)
  const inside = unit.querySelector('.inside')
  inside.ariaBusy = 'true'
  const about = {
    el: unit,
    cleanups: new Map(),
    error: errorOf,
  }
  const before = inside.innerHTML
  // An answer that Datastar does not take comes as no error, so what counts is whether the page changed.
  await actions.get(about, url, { payload: {}, openWhenHidden: true, retry: 'never' }).catch(() => {})
  if (asked.get(unit) !== question) return
  const now = unit.querySelector('.inside')
  now.removeAttribute('aria-busy')
  // When the line is drawn again, this stays.
  now.setAttribute('data-ignore-morph', '')
  // It can have been closed while it waited.
  now.hidden = lineOf(unit).ariaExpanded !== 'true'
  putBack(goesOn)
  if (now.innerHTML !== before) {
    // The output can have come since the page was made.
    if (!now.querySelector(WAITS + ', :scope > .error')) unit.querySelector('.places .waits')?.remove()
    return
  }
  const error = document.createElement('p')
  error.className = 'error'
  error.role = 'alert'
  error.textContent = NO_ANSWER
  now.prepend(error)
}
const WAITS = ':scope > .waits'
const lineOf = (unit) => unit.querySelector('.ask')
const setOpen = (unit, isOpen) => {
  const line = lineOf(unit)
  const inside = unit.querySelector('.inside')
  line.ariaExpanded = String(isOpen)
  inside.hidden = !isOpen
  // One that failed is asked for again.
  if (isOpen && (!inside.childElementCount || inside.querySelector(':scope > .error'))) {
    inside.replaceChildren()
    ask(unit, line.href)
  }
}
// Opens what is folded in an item, or closes it. The line of a call that was read to its end is above by then.
const flip = (unit) => {
  if (lineOf(unit)) setOpen(unit, lineOf(unit).ariaExpanded !== 'true')
  const notice = unit.querySelector('details')
  if (notice) notice.open = !notice.open
  show(unit)
}
const showRest = (unit) => {
  const rest = unit.querySelector('.rest')
  if (rest) ask(unit, rest.href)
}
// Makes a button of each line that was drawn, and lets an open call have the output that has come.
const dress = () => {
  for (const line of feed.querySelectorAll('.ask:not([role])')) {
    const unit = line.closest('.use')
    const inside = unit.querySelector('.inside')
    line.role = 'button'
    line.ariaExpanded = String(!inside.hidden && (inside.childElementCount > 0 || inside.ariaBusy === 'true'))
    if (!inside.querySelector(WAITS) || unit.querySelector('.places .waits')) continue
    if (inside.hidden) inside.replaceChildren()
    else ask(unit, line.href, true)
  }
}
dress()

// ----- Following the thread -----

const lost = document.getElementById('lost')
const below = document.getElementById('below')
// How many have come since the reader was at the end.
let unseen = 0
const nextPart = () => feed.querySelector('a[rel="next"]')?.href
let next = nextPart()

// A drawing is some changes to the page and then a signal, which ends it.
const drawn = () => {
  lost.hidden = true
  if (!isChanged) return
  isChanged = false
  // The answer of a call can have used up the place in the meantime.
  takePlace()
  const [before, wasAtEnd, hadNext] = [new Set(units), place.isAtEnd, next]
  next = nextPart()
  list()
  dress()
  if (selected && !selected.isConnected) {
    const again = document.getElementById(selected.id)
    selected = again?.matches(UNIT) ? again : null
  }
  mark()
  putBack(true)
  if (wasAtEnd) return
  unseen += units.filter((unit) => !before.has(unit)).length
  below.textContent = unseen ? `${unseen} new below` : 'More below'
  if (unseen || next !== hadNext) below.hidden = isAtEnd()
}
feed.addEventListener('scroll', () => {
  if (!isAtEnd()) return
  unseen = 0
  below.hidden = true
}, { passive: true })
below.addEventListener('click', () => {
  goTo(units.at(-1))
  feed.scrollTop = feed.scrollHeight
})
document.addEventListener('datastar-fetch', ({ detail: { type, el } }) => {
  if (el !== document.body) return
  if (type === 'retrying') lost.hidden = false
  if (type === 'datastar-patch-signals') drawn()
})

// The page says what it has each time it asks: Datastar closes the stream while the page is hidden, and asks
// for another when it is shown or the connection was lost.
const marks = () => [...document.querySelectorAll('[data-mark]')].map(({ dataset }) => dataset.mark).join(' ')
const goOn = () => {
  if (document.hidden) return
  document.removeEventListener('visibilitychange', goOn)
  actions.get({ el: document.body, cleanups: new Map(), error: errorOf }, location.pathname, {
    payload: { toJSON: () => ({ marks: marks() }) },
    retry: 'always',
    retryMaxCount: Infinity,
    retryMaxWait: 5000,
  })
}
// One that is opened in the background waits until it is shown. The page of a call has no marks, and is not
// followed.
if (marks()) {
  document.addEventListener('visibilitychange', goOn)
  goOn()
}

// ----- What the reader does -----

const step = (by) => {
  if (!selected || !isInSight(selected)) {
    const next = units.find(isInSight)
    if (!next) return
    select(next)
    return show(next)
  }
  // Down and up in a long one first.
  const [[top, bottom], [start, end]] = [spanOf(selected), screen()]
  const left = by > 0 ? bottom - end : start - top
  if (left > 1) return void (feed.scrollTop += by * Math.min(left, 0.85 * (end - start)))
  const next = units[units.indexOf(selected) + by]
  if (!next) return turnPage(by > 0 ? 'next' : 'prev', by > 0 ? 'start' : 'end')
  select(next)
  show(next)
}
const goTo = (unit) => {
  if (!unit) return
  select(unit)
  // Above the first are the ways to the other parts.
  if (unit === units[0]) return void (feed.scrollTop = 0)
  const [[top], [start]] = [spanOf(unit), screen()]
  feed.scrollTop += top - start
}
const turn = (by) => {
  const from = selected && isInSight(selected) ? selected : units.find(isInSight)
  const at = units.indexOf(from)
  const next = by > 0
    ? units.slice(at + 1).find((unit) => starts.has(unit))
    : units.slice(0, Math.max(at, 0)).findLast((unit) => starts.has(unit))
  if (next) return goTo(next)
  turnPage(by > 0 ? 'next' : 'prev', by > 0 ? 'start' : 'last-turn')
}
const enter = () => {
  const link = selected?.querySelector('a.enter')
  if (link) follow(link)
  else if (selected) flip(selected)
}

const KEYS = {
  j: () => step(1), ArrowDown: () => step(1), k: () => step(-1), ArrowUp: () => step(-1),
  n: () => turn(1), p: () => turn(-1),
  Home: () => goTo(units[0]), End: () => goTo(units.at(-1)), G: () => goTo(units.at(-1)),
}
// Those that one press of does once, however long it is held.
const ONCE = {
  N: () => turnPage('next', 'start'), P: () => turnPage('prev', 'start'),
  Enter: enter, '-': () => selected && flip(selected),
  '+': () => selected && showRest(selected), '=': () => selected && showRest(selected),
  Escape: goUp,
  '?': () => document.getElementById('keys').togglePopover(),
}
document.addEventListener('keydown', (event) => {
  const { key, target } = event
  if (event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return
  // What is typed is the field's, and with Shift these keys extend the marked text.
  if (target.isContentEditable || target.closest('input, textarea, select')) return
  if (event.shiftKey && /^(Arrow|Home|End)/.test(key)) return
  const pressed = target.closest('a, button, summary')
  if (key === ' ' && pressed?.matches('.ask')) {
    event.preventDefault()
    return pressed.click()
  }
  if ((key === 'Enter' || key === ' ') && pressed) return
  // The browser closes the list of keys itself.
  if (key === 'Escape' && document.querySelector(':popover-open')) return
  const does = KEYS[key] ?? (event.repeat ? null : ONCE[key])
  if (!does) return
  event.preventDefault()
  // A link that was pressed keeps the focus, and with it `Enter`, though the reader goes on to something else.
  feed.focus({ preventScroll: true })
  does()
})

document.addEventListener('click', (event) => {
  const { target } = event
  const unit = target.closest(UNIT)
  const link = target.closest('a')
  // To mark text selects nothing.
  if (unit && units.includes(unit) && (link || getSelection().isCollapsed)) select(unit)
  if (!link || event.button || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) return
  if (link.matches('.ask, .rest')) {
    event.preventDefault()
    if (link.matches('.ask')) flip(unit)
    else ask(unit, link.href)
  } else if (link.origin === location.origin) leave(link)
  // With the mouse the press is over, and the keys are the feed's again. By the keyboard the count is 0.
  if (event.detail) feed.focus({ preventScroll: true })
})

// Selects what the address names. The script itself names the first item, and the last turn's first.
const arrive = () => {
  const name = location.hash.slice(1)
  if (name === 'start') return goTo(units[0])
  if (name === 'end') return goTo(units.at(-1))
  if (name === 'last-turn') return goTo(units.findLast((unit) => starts.has(unit)))
  const named = name && document.getElementById(name)
  if (!named) return
  const unit = named.closest(UNIT) ?? named.querySelector(UNIT)
  if (!unit) return
  goTo(unit)
  // The output of a call is not in sight before the call is open.
  if (named !== unit && named.matches('.use .place')) setOpen(unit, true)
}
addEventListener('hashchange', arrive)
document.body.classList.add('by-keys')
feed.focus({ preventScroll: true })
arrive()
