// The page's own script. The server decides what the page shows and Datastar puts it there; this
// sends what the reader does, and carries out what no HTML can: the address, and bringing a block
// into sight.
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
  document.getElementById(block)?.scrollIntoView({ block: 'nearest' })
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
    wake()
  }
})

// Without this goodbye the server would keep the tab for hours.
addEventListener('pagehide', () => {
  if (!tab.id) return
  const goodbye = new Blob([JSON.stringify({ tab: tab.id })], { type: 'application/json' })
  navigator.sendBeacon('/leave', goodbye)
})
