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
                button.icon-button.show-sidebar #show-sidebar autofocus popover="manual" aria-label="Show the sidebar"
                    popovertarget="show-sidebar" popovertargetaction="hide" {
                    (sidebar_icon())
                }
                (sidebar(view))
                (main(view, None, |_| None))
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

/// Every project, and under it its threads, each a link to its address. Its state is the browser's, needs no
/// script and outlives a merge. In a narrow window it is a drawer: a popover. In a wide one it shows except
/// while `#show-sidebar` does: the button that brings it back, which is a popover too, and which the button
/// at the sidebar's head opens.
pub fn sidebar(view: &View) -> Html {
    html! {
        nav.sidebar #sidebar aria-label="Threads" popover {
            header.sidebar-head {
                button.icon-button aria-label="Hide the sidebar"
                    popovertarget="show-sidebar" popovertargetaction="show" { (sidebar_icon()) }
            }
            div.sidebar-scroll {
                @match &view.index {
                    Load::Waiting => p.quiet { "Loading…" },
                    Load::Failed(_) => p.quiet { "Not loaded" },
                    Load::Loaded(projects) => {
                        @for p in projects.iter() { (project(p, view.open.as_ref())) }
                    }
                }
            }
        }
    }
}

fn sidebar_icon() -> Html {
    html! {
        svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" {
            path d="M3.5 4h13a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1ZM7.5 4v12" {}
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

/// A thread's row. Its turns and its time are not shown: the style sheet hides them. They are here because
/// the index of `spec/app.qnt` has them, and its replay reads that index from the rows.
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
            @if let Some(at) = &t.last_active { (time(at, full(at))) }
        }
        @if let Some(e) = &t.error { p.error dir="auto" { (e) } }
    }
}

/// What stands under the stored turns of the open thread: what was said in its conversation, and the field
/// that writes to it.
pub struct Foot {
    pub exchange: Html,
    pub field: Html,
}

/// The open thread, or what stands in its place. `html` gives a block's own HTML.
pub fn main(
    view: &View,
    foot: Option<&Foot>,
    html: impl FnMut(&app_core::BlockView) -> Option<Html>,
) -> Html {
    html! {
        // The script says by its class that the message field takes all of it.
        main #thread data-preserve-attr="class" {
            (heading(view.open.as_ref()))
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
                    None => p.notice { "No thread is open." },
                },
                (Load::Loaded(_), Some(list)) => @match &list.window {
                    Load::Waiting => p.notice role="status" { "Loading the thread…" },
                    // To open a thread that failed is to ask for it again.
                    Load::Failed(e) => {
                        (failed("The thread could not be read", e, &address::of(&list.thread)))
                    }
                    Load::Loaded(w) => {
                        (feed(&list.thread, w, foot.map(|f| &f.exchange), html))
                        @if let Some(f) = foot { (f.field) }
                    }
                },
            }
        }
    }
}

pub fn failed(what: &str, error: &str, again: &str) -> Html {
    html! {
        div.notice.failed role="alert" {
            h2 { (what) }
            p dir="auto" { (error) }
            a.button.primary href=(again) { "Try again" }
        }
    }
}

/// The title bar: the open thread's name. In a narrow window it has the button that opens the drawer.
fn heading(open: Option<&ThreadId>) -> Html {
    html! {
        header.title-bar {
            button.toggle popovertarget="sidebar" { "Threads" }
            @if let Some(id) = open {
                h1 { span.quiet dir="auto" { (id.project) } " " span dir="auto" { (id.name) } }
                a href=(super::shape::of(id)) { "Trunk and branches" }
            } @else {
                h1 { "Threads" }
            }
        }
    }
}

/// The feed has its thread's address as its id, so that no two threads share one, nor its scroll place.
fn feed(
    thread: &ThreadId,
    w: &WindowView,
    exchange: Option<&Html>,
    mut html: impl FnMut(&app_core::BlockView) -> Option<Html>,
) -> Html {
    let starts = w.blocks.first().is_some_and(|b| b.starts.is_some());
    html! {
        div.feed id=(address::of(thread)) tabindex="0" role="region" aria-label="The thread" {
            @if w.blocks.is_empty() { p.notice { "This thread has no turns yet." } }
            @if w.above > 0 { p.more { (plural(w.above as u64, "earlier block")) } }
            @if let Some(t) = w.turn.filter(|_| !starts) { (turn(&t, ", continued")) }
            @for b in &w.blocks {
                @if let Some(t) = &b.starts { (turn(t, "")) }
                article.block.(class(b.kind)).selected[b.selected] id=(element(&b.id))
                    aria-current=[b.selected.then_some("true")] { @if let Some(h) = html(b) { (h) } }
            }
            @if w.below > 0 { p.more { (plural(w.below as u64, "later block")) } }
            @if let Some(e) = exchange { (e) }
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
        // The pages of a thread's shape draw a message by it too.
        super::said::message(&who, notice, &text)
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
                (marker(m)) (super::said::reason(m))
            }
        },
    }
}

/// `at`, in `words`.
pub fn time(at: &Timestamp, words: String) -> Html {
    html! { time datetime=(at) { (words) } }
}

/// The minute of `at`, and the zone it is given in, UTC.
pub fn full(at: &Timestamp) -> String {
    at.strftime("%-d %b %Y, %H:%M UTC").to_string()
}
