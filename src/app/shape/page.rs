//! The pages of a thread's shape, as HTML. maud escapes every value put into it.

use std::collections::HashMap;

use ai_core::thread::{self as core, Id, Segment, Sidethread, State, turn_number, view};
use app_core::ThreadId;
use jiff::Timestamp;
use maud::{DOCTYPE, Html, html};

use super::kept::Read;
use crate::{
    app::{
        address, markdown,
        page::{self, full, time},
        said,
    },
    harness::Framed,
    text::plural,
    thread::{
        Kind,
        render::marker,
        shape::{Holder, MAIN, Misfit, Place, Why, number, ranges},
    },
};

/// The most items a page draws, and the most misfits that one lists. More are in further parts, each with
/// an address of its own.
const PART: usize = 250;

/// A branch: the segments of its view, each a link to a page of its own.
pub fn branch(read: &Read, name: &str) -> Option<Html> {
    let shape = &read.shape;
    let thread = &shape.thread;
    let branch = thread.branches.get(name)?;
    let view: Vec<&Segment> = view(&thread.trunk, branch).collect();
    let (trunk, stack) = view.split_at(view.len() - branch.stack.len());
    let row = |n: usize, segment: &Segment| {
        html! {
            article.block {
                a href=(super::segment(&read.thread, name, n, 1)) { "Segment " (n) }
                " " (about(read, &view, segment))
            }
        }
    };
    let head = html! {
        p { "Branch " b dir="auto" { (name) } }
        p.quiet { "Read at " (time(&read.at, full(&read.at))) ", in UTC" }
    };
    let body = html! {
        h2.turn { span { "Trunk, up to the base: " (plural(trunk.len() as u64, "segment")) } }
        @for (n, segment) in trunk.iter().enumerate() { (row(n, segment)) }
        h2.turn { span { "Stack: " (plural(stack.len() as u64, "segment")) } }
        @for (n, segment) in stack.iter().enumerate() { (row(trunk.len() + n, segment)) }
        h2.turn { span { "Sidethreads of the thread: " (thread.sidethreads.len()) } }
        article.block {
            p.quiet { "Each is reached from the items that it is linked with too." }
            @if !thread.sidethreads.is_empty() {
                p { a href=(super::sidethreads(&read.thread, 1)) { "All sidethreads" } }
            }
        }
        h2.turn { span { "What of the thread did not fit" } }
        article.block {
            @if shape.misfits.is_empty() {
                p.quiet { "Nothing" }
            } @else {
                ul { @for (why, all) in &by_kind(read) { li { (total(read, *why, all)) } } }
                p { a href=(super::misfits(&read.thread, 1)) { "Each of them" } }
            }
        }
    };
    let title = format!("branch {name}");
    Some(whole(&read.thread, &title, &head, &body))
}

/// A part of segment `n` of the view of branch `name`.
pub fn segment(read: &Read, name: &str, n: usize, part: usize) -> Option<Html> {
    let thread = &read.shape.thread;
    let branch = thread.branches.get(name)?;
    let segments: Vec<&Segment> = view(&thread.trunk, branch).collect();
    let shown = Shown {
        read,
        holder: Holder::Branch(branch.id),
        segment: segments.get(n)?,
        segments: &segments,
    };
    let to = |n: usize| super::segment(&read.thread, name, n, 1);
    let head = html! {
        p { a href=(super::branch(&read.thread, name)) { "Branch " span dir="auto" { (name) } } }
        p {
            @if let Some(before) = n.checked_sub(1) { a href=(to(before)) { "Segment " (before) } " " }
            b { "Segment " (n) }
            @if n + 1 < segments.len() { " " a href=(to(n + 1)) { "Segment " (n + 1) } }
        }
        p.quiet { (about(read, &segments, shown.segment)) }
    };
    let body = shown.part(part, |part| super::segment(&read.thread, name, n, part))?;
    let title = format!("branch {name}, segment {n}");
    Some(whole(&read.thread, &title, &head, &body))
}

/// A part of a sidethread, and each place where it is linked.
pub fn sidethread(read: &Read, id: Id, part: usize) -> Option<Html> {
    let shape = &read.shape;
    let Sidethread { segment, links, .. } = shape.thread.sidethreads.iter().find(|s| s.id == id)?;
    let shown = Shown {
        read,
        holder: Holder::Sidethread(id),
        segment,
        segments: &[segment],
    };
    let task = task(read, segment);
    let head = html! {
        p { a href=(super::of(&read.thread)) { "Branch " (MAIN) } }
        p { "Sidethread: " b dir="auto" { (task) } }
        p.quiet { (about(read, &[segment], segment)) }
    };
    let feed = shown.part(part, |part| super::sidethread(&read.thread, id, part))?;
    let body = html! {
        h2.turn { span { "Links: " (links.len()) } }
        article.block { (shown.links(links)) }
        (feed)
    };
    Some(whole(
        &read.thread,
        &format!("sidethread {task}"),
        &head,
        &body,
    ))
}

/// A part of the list of sidethreads, in the order in which they started.
pub fn sidethreads(read: &Read, part: usize) -> Option<Html> {
    let all = &read.shape.thread.sidethreads;
    let to = |part| super::sidethreads(&read.thread, part);
    let (from, more) = parts(part, all.len(), "sidethread", to)?;
    let head = html! {
        p { a href=(super::of(&read.thread)) { "Branch " (MAIN) } }
        p { "Sidethreads" }
    };
    let body = html! {
        (more)
        h2.turn { span { "Sidethreads: " (all.len()) } }
        @for Sidethread { id, segment, links } in all.iter().skip(from).take(PART) {
            @let shown = Shown {
                read,
                holder: Holder::Sidethread(*id),
                segment,
                segments: &[segment],
            };
            article.block {
                a href=(super::sidethread(&read.thread, *id, 1)) dir="auto" { (task(read, segment)) }
                " " span.quiet { (about(read, &[segment], segment)) }
                (shown.links(links))
            }
        }
        (more)
    };
    Some(whole(&read.thread, "sidethreads", &head, &body))
}

/// A part of the list of what did not fit, kind by kind.
pub fn misfits(read: &Read, part: usize) -> Option<Html> {
    let all = by_kind(read);
    let rows = all
        .iter()
        .flat_map(|(why, of)| of.iter().map(|&n| (*why, n)));
    let rows: Vec<(Why, usize)> = rows.collect();
    let to = |part| super::misfits(&read.thread, part);
    let (from, more) = parts(part, rows.len(), "misfit", to)?;
    let head = html! {
        p { "What of the thread did not fit" }
        p { a href=(super::of(&read.thread)) { "Branch " (MAIN) } }
    };
    let shown = &rows[from..rows.len().min(from + PART)];
    let body = html! {
        (more)
        @for of in shown.chunk_by(|(one, _), (next, _)| one == next) {
            @let why = of[0].0;
            h2.turn { span {
                @if let Some((_, all)) = all.iter().find(|(kind, _)| *kind == why) { (total(read, why, all)) }
            } }
            article.block {
                p { (why.says().1) }
                ul.links { @for &(_, n) in of { li { (misfit(read, n)) } } }
            }
        }
        (more)
    };
    Some(whole(&read.thread, "what did not fit", &head, &body))
}

fn misfit(read: &Read, n: usize) -> Html {
    let Misfit {
        act,
        of,
        item,
        left_out,
        spot,
        ..
    } = &read.shape.misfits[n];
    let place = spot.and_then(|spot| read.places.get(&spot.item()));
    html! {
        (act) ", item " (item) " of " (of)
        @if !left_out.is_empty() { "; left out: " (ranges(left_out)) }
        ". "
        @match place.and_then(|place| url(read, place, &mark(&read.shape.misfits[n]))) {
            Some(url) => a href=(url) { "Its place" },
            None => span.quiet { "It has no place in the thread." },
        }
    }
}

/// The misfits by kind, each by its number in the shape's list.
fn by_kind(read: &Read) -> Vec<(Why, Vec<usize>)> {
    let all = &read.shape.misfits;
    let mut order: Vec<usize> = (0..all.len()).collect();
    order.sort_by_key(|&n| all[n].why);
    let kinds = order.chunk_by(|&one, &next| all[one].why == all[next].why);
    kinds.map(|of| (all[of[0]].why, of.to_vec())).collect()
}

/// The name of a kind, how often it was met, and what it leaves out.
fn total(read: &Read, why: Why, all: &[usize]) -> Html {
    let left_out: usize = (all.iter())
        .map(|&n| read.shape.misfits[n].left_out.len())
        .sum();
    html! {
        (why.says().0) ": " (plural(all.len() as u64, "time")) ", "
        (plural(left_out as u64, "item")) " left out"
    }
}

/// The id of the mark of a misfit.
fn mark(misfit: &Misfit) -> String {
    format!("m{}", misfit.id().0)
}

/// A segment on a page of its own.
struct Shown<'r> {
    read: &'r Read,
    holder: Holder,
    segment: &'r Segment,
    /// All that its turns are numbered among.
    segments: &'r [&'r Segment],
}

impl<'r> Shown<'r> {
    /// The bars, blocks and marks of a part, between the links to its neighbours. None if there is no such
    /// part. `to` gives the address of one.
    fn part(&self, part: usize, to: impl Fn(usize) -> String) -> Option<Html> {
        let first = self.segment.turns.first()?;
        let first = turn_number(self.segments.iter().copied(), first.id)?;
        let turns = (first..).zip(&self.segment.turns);
        let items = turns.flat_map(|(t, turn)| (0..).zip(&turn.items).map(move |i| (t, turn, i)));
        let (from, more) = parts(part, size(self.segment), "item", to)?;
        let mut feed: Vec<Html> = Vec::new();
        let mut run = Run::default();
        for (t, turn, (i, item)) in items.skip(from).take(PART) {
            if i == 0 || feed.is_empty() {
                run.end(self, &mut feed);
                feed.push(self.bar(t, turn, i > 0));
            }
            self.marks(&self.read.before, item.id, &mut run, &mut feed);
            let at = number(t, i);
            let kind = self.read.items.get(&item.id).map(|of| &of.kind);
            match kind {
                Some(Kind::ToolCall { .. }) => run.add(at, item.id, true),
                Some(Kind::ToolResult { .. }) => run.add(at, item.id, false),
                _ => {
                    run.end(self, &mut feed);
                    feed.push(self.block(at, item));
                }
            }
            self.marks(&self.read.after, item.id, &mut run, &mut feed);
        }
        run.end(self, &mut feed);
        Some(html! { (more) @for piece in &feed { (piece) } (more) })
    }

    fn bar(&self, number: usize, turn: &core::Turn, is_continued: bool) -> Html {
        let first = turn.items.first().map(|item| item.id);
        let at = first.and_then(|id| self.time(id));
        html! {
            h2.turn {
                span { "Turn " (number) @if is_continued { ", continued" } }
                @if let Some(at) = &at { " " (time(at, full(at))) }
            }
        }
    }

    fn time(&self, item: Id) -> Option<Timestamp> {
        self.read.items.get(&item).map(|item| item.at)
    }

    /// An item that is a block by itself.
    fn block(&self, at: String, item: &core::Item) -> Html {
        let stored = self.read.items.get(&item.id);
        let (class, says) = match stored.map(|of| (&of.kind, of.harness)) {
            // The user does not speak to a subagent; what reads as his words there is what it was given.
            Some((Kind::User(t), _)) if matches!(self.holder, Holder::Sidethread(_)) => (
                "agent",
                said::message(&html! { "Task" }, None, &markdown::html(t)),
            ),
            Some((Kind::User(t), _)) => (
                "user",
                said::message(&html! { "You" }, None, &markdown::typed(t)),
            ),
            Some((Kind::Work { from, text }, harness)) => {
                let framed = harness.map_or_else(|| Framed::bare(text), |h| h.adapter().open(text));
                let who = html! { "Agent: " span dir="auto" { (from) } };
                let text = markdown::html(&framed.body);
                (
                    "agent",
                    said::message(&who, framed.notice.as_deref(), &text),
                )
            }
            Some((Kind::Text(t), _)) => (
                "assistant",
                said::message(&html! { "Assistant" }, None, &markdown::html(t)),
            ),
            Some((Kind::Marker(m), _)) => ("marker", html! { p { (marker(m)) (said::reason(m)) } }),
            Some((Kind::ToolCall { .. } | Kind::ToolResult { .. }, _)) | None => (
                "marker",
                html! { p.error { "The reader did not say what kind of item this is." } },
            ),
        };
        self.article(class, &[(at, item.id)], &says)
    }

    /// A block of one item or more, with their numbers, and the way to what each is linked with. The first
    /// number is the block's id.
    fn article<'i>(&self, class: &str, items: &'i [(String, Id)], says: &Html) -> Html {
        let (Some((id, _)), Some((last, _))) = (items.first(), items.last()) else {
            return html! {};
        };
        let numbers = match items.len() {
            1 => id.clone(),
            _ => format!("{id} to {last}"),
        };
        let linked = |(at, id): &'i (String, Id)| Some((at, self.read.links.get(id)?));
        let linked: Vec<(&String, &Vec<Id>)> = items.iter().filter_map(linked).collect();
        html! {
            article.block.(class) id=(id) {
                a.place href={ "#" (id) } { (numbers) }
                (says)
                @if !linked.is_empty() {
                    ul.links {
                        @for (at, others) in linked {
                            li id=[(at != id).then_some(at)] {
                                @if items.len() > 1 { (at) ": " }
                                @for (n, &other) in others.iter().enumerate() {
                                    @if n > 0 { ", " }
                                    (self.link(other))
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    /// The way to an item that one here is linked with.
    fn link(&self, other: Id) -> Html {
        let sidethreads = &self.read.shape.thread.sidethreads;
        let place = self.read.places.get(&other);
        let sidethread = place.and_then(|place| match place.holder {
            Holder::Sidethread(id) => sidethreads.iter().find(|s| s.id == id),
            _ => None,
        });
        html! {
            @match sidethread {
                Some(s) => { "Sidethread " b dir="auto" { (task(self.read, &s.segment)) } ", " },
                None => "Linked with ",
            }
            (self.address(other))
        }
    }

    /// The links of a sidethread that is shown: each its own item, and the other.
    fn links(&self, links: &[core::Link]) -> Html {
        let is_own = |id: &Id| {
            let place = self.read.places.get(id);
            place.is_some_and(|place| place.holder == self.holder)
        };
        html! {
            ul.links {
                @for &(one, other) in links {
                    @let (own, other) = if is_own(&one) { (one, other) } else { (other, one) };
                    li { (self.address(own)) " with " (self.address(other)) }
                }
            }
        }
    }

    /// The address of an item, which leads to it.
    fn address(&self, item: Id) -> Html {
        let Some(place) = self.read.places.get(&item) else {
            return html! { "?" };
        };
        let address = self.read.shape.address(place, self.holder);
        html! {
            @match url(self.read, place, &number(place.turn, place.item)) {
                Some(url) => a href=(url) { (address) },
                None => (address),
            }
        }
    }

    /// Marks the misfits that `at` has for `item`.
    fn marks(&self, at: &HashMap<Id, Vec<usize>>, item: Id, run: &mut Run, feed: &mut Vec<Html>) {
        for &n in at.get(&item).into_iter().flatten() {
            run.end(self, feed);
            let misfit = &self.read.shape.misfits[n];
            let Misfit { why, left_out, .. } = misfit;
            let (name, says, _) = why.says();
            feed.push(html! {
                article.block.marker id=(mark(misfit)) {
                    p {
                        @if left_out.is_empty() { "Did not fit" }
                        @else { (plural(left_out.len() as u64, "item")) " left out here" }
                        ", " b { (name) } ". " (says)
                    }
                }
            });
        }
    }
}

/// The tool calls and outputs since the last other block.
#[derive(Default)]
struct Run {
    items: Vec<(String, Id)>,
    calls: u64,
}

impl Run {
    fn add(&mut self, at: String, item: Id, is_call: bool) {
        self.items.push((at, item));
        self.calls += u64::from(is_call);
    }

    /// Puts them into `feed` as one block, as the page of a thread has them.
    fn end(&mut self, shown: &Shown, feed: &mut Vec<Html>) {
        let Run { items, calls } = std::mem::take(self);
        if !items.is_empty() {
            let says = match calls {
                0 => html! { p { "Tool output" } },
                calls => html! { p { (plural(calls, "tool call")) } },
            };
            feed.push(shown.article("tools", &items, &says));
        }
    }
}

/// Where a part of `all` things begins, and the links from it to the others. None if there is no such part.
fn parts(
    part: usize,
    all: usize,
    what: &str,
    to: impl Fn(usize) -> String,
) -> Option<(usize, Html)> {
    let count = all.div_ceil(PART).max(1);
    let from = part.checked_sub(1).filter(|_| part <= count)? * PART;
    let link = |part: usize, words: &str| html! { a href=(to(part)) { (words) } };
    let more = html! {
        @if count > 1 {
            p.more {
                @if part > 1 { (link(1, "First")) " " (link(part - 1, "Earlier")) " " }
                "Part " (part) " of " (count) ", of " (plural(all as u64, what))
                @if part < count { " " (link(part + 1, "Later")) " " (link(count, "Last")) }
            }
        }
    };
    Some((from, more))
}

/// A segment's state, session, turns, and when it began.
fn about(read: &Read, all: &[&Segment], segment: &Segment) -> Html {
    let number = |turn: Option<&core::Turn>| turn_number(all.iter().copied(), turn?.id);
    let ends = number(segment.turns.first()).zip(number(segment.turns.last()));
    let first = segment.turns.first().and_then(|turn| turn.items.first());
    let began = first.and_then(|item| read.items.get(&item.id));
    html! {
        @match segment.state { State::Open => "open", State::Ended => "ended" }
        @match ends {
            Some((first, last)) if first == last => { ", turn " (first) },
            Some((first, last)) => { ", turns " (first) " to " (last) },
            None => {},
        }
        ", " (plural(size(segment) as u64, "item"))
        @if let Some(began) = began { ", from " (time(&began.at, full(&began.at))) }
        ", session " span dir="auto" { (read.shape.name(segment.session_id)) }
    }
}

/// How many items a segment holds.
fn size(segment: &Segment) -> usize {
    segment.turns.iter().map(|turn| turn.items.len()).sum()
}

/// What a sidethread was started for, or the name of its session if that is not known.
fn task<'r>(read: &'r Read, segment: &Segment) -> &'r str {
    let session = segment.session_id;
    let task = read.shape.tasks.get(&session).map(String::as_str);
    let task = task.filter(|task| !task.is_empty());
    task.unwrap_or_else(|| read.shape.name(session))
}

/// The address of the page that shows the item at `place`, at the element `id`. None if no page does: that
/// of a deleted branch, or of a segment that no branch sees.
fn url(read: &Read, place: &Place, id: &str) -> Option<String> {
    let part = place.before / PART + 1;
    let branches = &read.shape.thread.branches;
    let name = match place.holder {
        Holder::Sidethread(sidethread) => {
            let page = super::sidethread(&read.thread, sidethread, part);
            return Some(format!("{page}#{id}"));
        }
        Holder::Branch(id) => branches.iter().find(|(_, branch)| branch.id == id),
        Holder::Trunk => branches.iter().find(|(_, b)| b.base > place.segment),
    };
    let page = super::segment(&read.thread, name?.0, place.segment, part);
    Some(format!("{page}#{id}"))
}

/// The page when there is nothing at its address.
pub fn missing(thread: &ThreadId) -> Html {
    let body = html! {
        p.notice {
            "There is no such thread, or this is not in it. A thread that has grown or was renamed since \
             can have other addresses."
        }
    };
    whole(thread, "nothing here", &html! {}, &body)
}

pub fn failed(thread: &ThreadId, error: &str) -> Html {
    let body = page::failed("The thread could not be read", error, "");
    whole(thread, "not read", &html! {}, &body)
}

/// A page about `thread`. `head` stands beside the thread's name.
fn whole(thread: &ThreadId, title: &str, head: &Html, body: &Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width";
                title { (thread.name) ", " (title) " · " (thread.project) }
                link rel="stylesheet" href="/style.css";
            }
            body.app.alone {
                main {
                    header.head {
                        h1 {
                            span.quiet dir="auto" { (thread.project) } " "
                            a href=(address::of(thread)) dir="auto" { (thread.name) }
                        }
                        (head)
                    }
                    div.feed tabindex="0" role="region" aria-label="The thread" { (body) }
                }
            }
        }
    }
}
