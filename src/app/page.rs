//! What a page shows, as HTML: the parts of the core's view, each in the element that has its id.
//! maud escapes every value put into it, in text and in attributes.

use app_core::{BlockId, Load, Project, Thread, ThreadId, Turn, View, WindowView};
use jiff::Timestamp;
use maud::{DOCTYPE, Html, html};

use super::{address, blocks::Text, markdown};
use crate::{text::plural, thread::render::marker};

/// The page at the address of `thread`, before its stream has said anything. It has the thread's name in
/// its title, since one that is opened in the background has no stream until it is shown.
pub fn whole(thread: Option<&ThreadId>) -> Html {
    let view = &View::default();
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width";
                (title(thread))
                link rel="stylesheet" href="/style.css";
                script type="module" src="/page.js" {}
            }
            body.app {
                (sidebar(view, None))
                (main(view, |_| None))
                p #lost role="status" hidden {
                    "No answer from the server; trying again. If ai app was started anew, open the \
                     address it printed."
                }
            }
        }
    }
}

pub fn title(thread: Option<&ThreadId>) -> Html {
    html! {
        title {
            @match thread {
                Some(t) => { (t.name) " · " (t.project) }
                None => "Threads",
            }
        }
    }
}

/// Every project, and under it its threads, each a link to its address. `read` is when the index was
/// read. In a narrow window it is a drawer: a popover, whose state is the browser's and outlives a merge.
pub fn sidebar(view: &View, read: Option<&Timestamp>) -> Html {
    html! {
        nav.sidebar #sidebar aria-label="Threads" popover {
            @match &view.index {
                Load::Waiting => p.quiet { "Loading…" },
                Load::Failed(_) => p.quiet { "Not loaded" },
                Load::Loaded(projects) => {
                    @for p in projects.iter() { (project(p, view.open.as_ref())) }
                    @if let Some(read) = read {
                        p.quiet {
                            "Read at " (time(read, full(read))) " and not since. Times are in UTC. Start "
                            code { "ai app" } " again to see newer threads."
                        }
                    }
                }
            }
        }
    }
}

fn project(p: &Project, open: Option<&ThreadId>) -> Html {
    html! {
        section.project {
            div.row { h2.name dir="auto" { (p.folder) } }
            @if let Some(e) = &p.error { p.error dir="auto" { (e) } }
            @if !p.threads.is_empty() {
                ul { @for t in &p.threads { li { (row(p, t, open)) } } }
            } @else if p.error.is_none() {
                p.quiet { "No threads" }
            }
        }
    }
}

fn row(p: &Project, t: &Thread, open: Option<&ThreadId>) -> Html {
    let id = ThreadId {
        project: p.folder.clone(),
        name: t.name.clone(),
    };
    html! {
        div.row {
            a.name href=(address::of(&id)) dir="auto"
                aria-current=[(open == Some(&id)).then_some("page")] { (t.name) }
            @if let Some(n) = t.turns { span.turns { (plural(n as u64, "turn")) } }
            @if let Some(at) = &t.last_active { (time(at, short(at, &Timestamp::now()))) }
        }
        @if let Some(e) = &t.error { p.error dir="auto" { (e) } }
    }
}

/// The open thread, or what stands in its place. `html` gives a block's own HTML.
pub fn main(view: &View, html: impl FnMut(&app_core::BlockView) -> Option<Html>) -> Html {
    html! {
        main #thread {
            (heading(view))
            @match (&view.index, &view.list) {
                (Load::Waiting, _) => p.notice role="status" { "Loading the list of threads…" },
                (Load::Failed(e), _) => {
                    // The core asks for the index once, so to try again is to load the page again.
                    (failed("The list of threads could not be read", e, ""))
                }
                (Load::Loaded(_), None) => @match &view.missing {
                    Some(t) => {
                        p.notice role="status" {
                            "There is no thread " b dir="auto" { (t.name) } " in the project "
                            b dir="auto" { (t.project) } ". It may have another name now, or be newer \
                            than the list."
                        }
                    }
                    None => p.notice { "No thread is open. Choose one from the list." },
                },
                (Load::Loaded(_), Some(list)) => @match &list.window {
                    Load::Waiting => p.notice role="status" { "Loading the thread…" },
                    // To open a thread that failed is to ask for it again.
                    Load::Failed(e) => {
                        (failed("The thread could not be read", e, &address::of(&list.thread)))
                    }
                    Load::Loaded(w) if w.blocks.is_empty() => {
                        p.notice { "This thread has no turns yet." }
                    }
                    Load::Loaded(w) => (feed(&list.thread, w, html)),
                },
            }
        }
    }
}

fn failed(what: &str, error: &str, again: &str) -> Html {
    html! {
        div.notice.failed role="alert" {
            h2 { (what) }
            p dir="auto" { (error) }
            a.button.primary href=(again) { "Try again" }
        }
    }
}

/// The open thread's name, its turns and when it was last active. In a narrow window it has the button
/// that opens the drawer.
fn heading(view: &View) -> Html {
    let projects = match &view.index {
        Load::Loaded(projects) => &projects[..],
        _ => &[],
    };
    let open = view.open.as_ref();
    let thread = open.and_then(|id| {
        let mut own = projects.iter().filter(|p| p.folder == id.project);
        own.find_map(|p| p.threads.iter().find(|t| t.name == id.name))
    });
    html! {
        header.head {
            button.toggle popovertarget="sidebar" { "Threads" }
            @if let Some(id) = open {
                h1 { span.quiet dir="auto" { (id.project) } " " span dir="auto" { (id.name) } }
            } @else {
                h1 { "Threads" }
            }
            @if let Some(Thread { turns, last_active, .. }) = thread {
                p.quiet {
                    @if let Some(n) = turns { (plural(*n as u64, "turn")) }
                    @if let Some(at) = last_active { ", last active " (time(at, full(at))) }
                }
            }
        }
    }
}

/// The feed has its thread's address as its id, so that no two threads share one, nor its scroll place.
fn feed(
    thread: &ThreadId,
    w: &WindowView,
    mut html: impl FnMut(&app_core::BlockView) -> Option<Html>,
) -> Html {
    let starts = w.blocks.first().is_some_and(|b| b.starts.is_some());
    html! {
        div.feed id=(address::of(thread)) tabindex="0" role="region" aria-label="The thread" {
            @if w.above > 0 { p.more { (plural(w.above as u64, "earlier block")) } }
            @if let Some(t) = w.turn.filter(|_| !starts) { (turn(&t, ", continued")) }
            @for b in &w.blocks {
                @if let Some(t) = &b.starts { (turn(t, "")) }
                article.block.(class(b.kind)).selected[b.selected] id=(element(&b.id))
                    aria-current=[b.selected.then_some("true")] { @if let Some(h) = html(b) { (h) } }
            }
            @if w.below > 0 { p.more { (plural(w.below as u64, "later block")) } }
        }
    }
}

fn turn(t: &Turn, continued: &str) -> Html {
    html! {
        h2.turn id={ "t" (t.number) } {
            span { "Turn " (t.number) (continued) } " " (time(&t.time, full(&t.time)))
        }
    }
}

/// The id of a block's element.
pub fn element(id: &BlockId) -> String {
    format!("b{}", id.0)
}

fn class(kind: app_core::Kind) -> &'static str {
    match kind {
        app_core::Kind::User => "user",
        app_core::Kind::Agent => "agent",
        app_core::Kind::Assistant => "assistant",
        app_core::Kind::Tools => "tools",
        app_core::Kind::Marker => "marker",
    }
}

/// A block's own HTML, which depends on nothing but the block.
pub fn block(text: &Text) -> Html {
    let said = |who: Html, notice: Option<&str>, text: Html| {
        html! {
            div.by {
                p.who { (who) }
                @if let Some(n) = notice {
                    // Datastar leaves it open when it merges the page.
                    details.harness data-preserve-attr="open" {
                        summary { "From the harness" }
                        p dir="auto" { (n) }
                    }
                }
            }
            div.text { (text) }
        }
    };
    match text {
        Text::User(t) => said(html! { "You" }, None, markdown::typed(t)),
        Text::Agent { from, notice, text } => said(
            html! { "Agent: " span dir="auto" { (from) } },
            notice.as_deref(),
            markdown::html(text),
        ),
        Text::Assistant(t) => said(html! { "Assistant" }, None, markdown::html(t)),
        Text::Tools { calls: 0 } => html! { p { "Tool output" } },
        Text::Tools { calls } => html! { p { (plural(*calls as u64, "tool call")) } },
        Text::Marker(m) => html! {
            p {
                (marker(m))
                @if let crate::thread::Marker::Failed(e) = m && !e.trim().is_empty() {
                    ": " span dir="auto" { (e) }
                }
            }
        },
    }
}

/// `at`, in `words`.
fn time(at: &Timestamp, words: String) -> Html {
    html! { time datetime=(at) { (words) } }
}

/// The minute of `at`, in UTC.
fn full(at: &Timestamp) -> String {
    at.strftime("%-d %b %Y, %H:%M").to_string()
}

/// As much of `at` as tells it from `now`, in UTC: the time, the day, or the day and the year.
fn short(at: &Timestamp, now: &Timestamp) -> String {
    let same = |unit: &str| at.strftime(unit).to_string() == now.strftime(unit).to_string();
    let words = match (same("%F"), same("%Y")) {
        (true, _) => "%H:%M",
        (_, true) => "%-d %b",
        _ => "%-d %b %Y",
    };
    at.strftime(words).to_string()
}
