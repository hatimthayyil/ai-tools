//! What a page shows, as HTML: the parts of the core's view, each in the element that has its id.
//! maud escapes every value put into it, in text and in attributes.

use app_core::{
    BlockId, BlockView, ListView, Load, Project, Thread, ThreadId, ThreadKey, Turn, View,
    WindowView, find,
};
use jiff::Timestamp;
use maud::{DOCTYPE, Html, html};

use super::{
    address,
    blocks::{Piece, Text},
    markdown,
};
use crate::{text::plural, thread::render::marker};

/// The page at the address of the thread `of`, before its stream has said anything. It has the thread's name
/// in its title, since one that is opened in the background has no stream until it is shown.
pub fn whole(of: Option<(&Project, &Thread)>) -> Html {
    let view = &View::default();
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width";
                (title(of))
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
                (server_lost(None))
                p #lost role="status" hidden {
                    "No answer from the server; trying again. If ai app was started anew, open the \
                     address it printed."
                }
            }
        }
    }
}

/// That `ai`'s server does not answer, and why.
pub fn server_lost(why: Option<&str>) -> Html {
    html! {
        p.told #server-lost role="status" dir="auto" hidden[why.is_none()] {
            @if let Some(why) = why { (why) " Trying again." }
        }
    }
}

/// The open thread and its project.
pub fn opened(view: &View) -> Option<(&Project, &Thread)> {
    match (&view.index, &view.open) {
        (Load::Loaded(projects), Some(open)) => find(projects, open),
        _ => None,
    }
}

pub fn title(of: Option<(&Project, &Thread)>) -> Html {
    html! {
        title {
            @match of {
                Some((p, t)) => { (t.name) " · " (p.name()) }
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
                        @if projects.is_empty() { p.quiet { "No threads" } }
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

fn project(p: &Project, open: Option<&ThreadKey>) -> Html {
    html! {
        section.project {
            div.row { h2.name dir="auto" { (p.name()) } }
            ul { @for t in &p.threads { li { (row(t, open)) } } }
        }
    }
}

fn row(t: &Thread, open: Option<&ThreadKey>) -> Html {
    html! {
        div.row {
            a.name href=(address::to(&t.key)) dir="auto"
                aria-current=[(open == Some(&t.key)).then_some("page")] { (t.name) }
        }
    }
}

/// What stands under the stored turns of the open thread: what was said in its conversation, and the field
/// that writes to it.
pub struct Foot {
    pub exchange: Html,
    /// `None` while it is not known where a conversation would work.
    pub field: Option<Html>,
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
            (heading(view))
            @match (&view.index, &view.list) {
                (Load::Waiting, _) => p.notice role="status" { "Loading the list of threads…" },
                // The server is asked for it again and again.
                (Load::Failed(e), _) => div.notice.failed role="alert" {
                    h2 { "The list of threads could not be read" }
                    p dir="auto" { (e) " Trying again." }
                },
                (Load::Loaded(_), None) => @match &view.missing {
                    Some(ThreadKey(id)) => p.notice role="status" {
                        "There is no thread " b dir="auto" { (id) } "."
                    },
                    None => p.notice { "No thread is open." },
                },
                (Load::Loaded(_), Some(list)) => @match &list.window {
                    Load::Waiting => p.notice role="status" { "Loading the thread…" },
                    // To open a thread that failed is to ask for it again.
                    Load::Failed(e) => {
                        (failed("The thread could not be read", e, &address::to(&list.thread)))
                    }
                    Load::Loaded(w) => {
                        (feed(list, w, foot.map(|f| &f.exchange), html))
                        @if let Some(field) = foot.and_then(|f| f.field.as_ref()) { (field) }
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

/// The title bar: the open thread's name, and that somebody is at work on it. In a narrow window it has the
/// button that opens the drawer.
pub fn heading(view: &View) -> Html {
    let is_working = view.list.as_ref().is_some_and(|list| list.is_working);
    html! {
        header.title-bar #title-bar {
            button.toggle popovertarget="sidebar" { "Threads" }
            @if let Some((p, t)) = opened(view) {
                h1 { span.quiet dir="auto" { (p.name()) } " " span.of dir="auto" { (t.name) } }
                @if is_working { span.working role="status" { "Working" } }
                @if let Some(id) = in_folder(p, t) {
                    a href=(super::shape::of(&id)) { "Trunk and branches" }
                }
            } @else {
                h1 { "Threads" }
            }
        }
    }
}

/// The thread of the same name in the project's folder of `~/ai/projects`, for what still reads that one.
pub fn in_folder(p: &Project, t: &Thread) -> Option<ThreadId> {
    Some(ThreadId {
        project: p.folder.clone()?,
        name: t.name.clone(),
    })
}

/// The feed has its thread's address as its id, so that no two threads share one, nor its scroll place.
fn feed(
    list: &ListView,
    w: &WindowView,
    exchange: Option<&Html>,
    html: impl FnMut(&BlockView) -> Option<Html>,
) -> Html {
    html! {
        div.feed id=(address::to(&list.thread)) tabindex="0" role="region" aria-label="The thread" {
            (before(list, w))
            (blocks(&w.blocks, html))
            (after(w))
            (trouble(list))
            (others(list))
            div.live #live { @if let Some(e) = exchange { (e) } }
        }
    }
}

/// What stands before the window's first block. The script asks for more once this is near.
pub fn before(list: &ListView, w: &WindowView) -> Html {
    let has_more = w.above > 0 || w.has_earlier;
    let continued = w
        .turn
        .filter(|_| w.blocks.first().is_some_and(|b| b.starts.is_none()));
    html! {
        p.notice #empty hidden[!w.blocks.is_empty()] { "This thread has no turns yet." }
        div.more #earlier hidden[!has_more] {
            @match &list.trouble.earlier {
                Some(e) => (unread("Earlier turns could not be read. ", e, list)),
                None => p { "Loading earlier turns…" },
            }
        }
        @match continued {
            Some(t) => h2.turn #continued { (turn_bar(&t, ", continued")) },
            None => h2.turn #continued hidden {},
        }
    }
}

/// What stands after the window's last block, likewise.
pub fn after(w: &WindowView) -> Html {
    html! { div.more #later hidden[w.below == 0] { p { "Loading later turns…" } } }
}

/// Why what the thread has gained is not there, after its last block.
pub fn trouble(list: &ListView) -> Html {
    let trouble = &list.trouble.news;
    html! {
        div #trouble hidden[trouble.is_none()] {
            @if let Some(e) = trouble { (unread("The thread could not be read on. ", e, list)) }
        }
    }
}

/// The branches beside the one that is shown that have new turns, each a link that shows it.
pub fn others(list: &ListView) -> Html {
    html! {
        div.others #others role="status" hidden[list.others.is_empty()] {
            @for o in &list.others {
                p {
                    a href=(address::of_branch(&list.thread, &o.branch)) {
                        "The branch " bdi { (o.name) } " has new turns"
                    }
                }
            }
        }
    }
}

fn unread(what: &str, e: &str, list: &ListView) -> Html {
    html! {
        div.trouble role="alert" {
            p.error dir="auto" { (what) (e) }
            // To open a thread that failed is to ask for it again.
            a.button href=(address::to(&list.thread)) { "Try again" }
        }
    }
}

/// `html` gives a block's own HTML.
pub fn blocks(blocks: &[BlockView], mut html: impl FnMut(&BlockView) -> Option<Html>) -> Html {
    html! {
        @for b in blocks {
            @if let Some(t) = &b.starts { h2.turn id=(bar(t)) { (turn_bar(t, "")) } }
            (article(b, html(b)))
        }
    }
}

pub fn article(b: &BlockView, html: Option<Html>) -> Html {
    html! {
        article.block.(class(b.kind)).selected[b.selected] id=(element(&b.id))
            aria-current=[b.selected.then_some("true")] { @if let Some(h) = html { (h) } }
    }
}

fn turn_bar(t: &Turn, continued: &str) -> Html {
    html! {
        span { "Turn " (t.number) (continued) }
        @if let Some(at) = &t.time { " " (time(at, full(at))) }
    }
}

/// The id of the bar that opens a turn.
pub fn bar(t: &Turn) -> String {
    format!("t{}", t.number)
}

/// The id of a block's element.
pub fn element(id: &BlockId) -> String {
    format!("b{}", id.0)
}

/// The block whose element has the id `element`.
pub fn block_of(element: &str) -> BlockId {
    BlockId(element.strip_prefix('b').unwrap_or_default().into())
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
pub fn block(piece: &Piece) -> Html {
    let said = |who: Html, notice: Option<&str>, text: Html| {
        html! {
            // The pages of a thread's shape draw a message by it too.
            (super::said::message(&who, notice, &text))
            @if !piece.notes.is_empty() {
                div.partly { (aside(&html! { "Not all of it is here" }, notes(&piece.notes))) }
            }
        }
    };
    match &piece.text {
        Text::User(t) => said(html! { "You" }, None, markdown::typed(t)),
        Text::Agent { from, notice, text } => said(
            html! { "Agent: " span dir="auto" { (from) } },
            notice.as_deref(),
            markdown::html(text),
        ),
        Text::Assistant(t) => said(html! { "Assistant" }, None, markdown::html(t)),
        Text::Tools {
            calls,
            unknown,
            has_output,
        } => {
            let mut has = Vec::new();
            if *calls > 0 {
                has.push(plural(*calls as u64, "tool call"));
            } else if *has_output {
                has.push("Tool output".into());
            }
            if *unknown > 0 {
                has.push(plural(*unknown as u64, "unknown item"));
            }
            aside(&html! { (has.join(", ")) }, notes(&piece.notes))
        }
        Text::Marker(m) => aside(
            &html! { (marker(m)) (super::said::reason(m)) },
            notes(&piece.notes),
        ),
    }
}

/// A line for what is no message, which opens to what there is to say of it.
pub fn aside(line: &Html, inside: Option<Html>) -> Html {
    html! {
        @match inside {
            None => p { (line) },
            // Datastar leaves it open when it merges the page.
            Some(inside) => details.aside data-preserve-attr="open" {
                summary { (line) }
                div.inside { (inside) }
            },
        }
    }
}

/// Each note once, with how often it comes.
fn notes(notes: &[String]) -> Option<Html> {
    let mut all: Vec<(&str, usize)> = Vec::new();
    for note in notes {
        match all.iter_mut().find(|(known, _)| known == note) {
            Some((_, times)) => *times += 1,
            None => all.push((note, 1)),
        }
    }
    let notes = html! {
        @for (note, times) in &all {
            p dir="auto" { (note) @if *times > 1 { " × " (times) } }
        }
    };
    (!all.is_empty()).then_some(notes)
}

/// `at`, in `words`.
pub fn time(at: &Timestamp, words: String) -> Html {
    html! { time datetime=(at) { (words) } }
}

/// The minute of `at`, and the zone it is given in, UTC.
pub fn full(at: &Timestamp) -> String {
    at.strftime("%-d %b %Y, %H:%M UTC").to_string()
}
