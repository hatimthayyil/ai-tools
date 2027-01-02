//! The pages of a thread's shape, as HTML. maud escapes every value put into it.

use std::collections::{HashMap, HashSet};

use ai_core::thread_v1::{self as core, Id, Segment, Sidethread, State, view};
use app_core::ThreadId;
use maud::{DOCTYPE, Html, html};
use serde_json::Value;

use super::{
    drawing::{Block, Page, Turn, Unit},
    follow::notice,
    kept::{Call, Link, Read, Says},
};
use crate::{
    app::{
        address, markdown,
        page::{self, full, time},
        said,
    },
    error,
    harness::Framed,
    text::plural,
    thread::{
        Kind,
        render::marker,
        shape::{Holder, MAIN, Misfit, Place, Why, ranges},
    },
};

/// The most items a page draws, and the most misfits that one lists. More are in further parts, each with
/// an address of its own.
const PART: usize = 250;

/// The most of a text of a tool call that is shown at once: so many lines, and no more than so many letters. A
/// call shows no more fields than a text has lines. The rest is a click away.
const LINES: usize = 40;
const LETTERS: usize = 4000;

/// The most letters of a text that stands on the line of its name.
const SHORT: usize = 80;

/// The most letters of what a call was asked on the line that stands for it. The page cuts it where its
/// width ends.
const ASKED: usize = 200;

/// Where the most telling part of what a tool was given is, for the tools of all harnesses: the first of these
/// that it has. One that has none is told by the first text in it.
const TELLING: [&str; 13] = [
    "command",
    "cmd",
    "file_path",
    "pattern",
    "query",
    "url",
    "description",
    "subject",
    "summary",
    "skill",
    "message",
    "path",
    "prompt",
];

/// A branch: the segments of its view, each a link to a page of its own.
pub fn branch(read: &Read, name: &str) -> Option<Page> {
    let shape = &read.shape;
    let thread = &shape.thread;
    let branch = thread.branches.get(name)?;
    let view: Vec<&Segment> = view(&thread.trunk, branch).collect();
    let (trunk, stack) = view.split_at(view.len() - branch.stack.len());
    let holder = Holder::Branch(branch.id);
    let row = |n: usize, segment: &Segment| {
        html! {
            article.block {
                a.enter href=(super::segment(&read.thread, name, n, 1)) { "Segment " (n) }
                " " (about(read, segment))
            }
        }
    };
    let head = html! {
        p { "Branch " b { (shape.holder(holder)) } " " span dir="auto" { (name) } }
        p.quiet { "Read at " (time(&read.at, full(&read.at))) }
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
                p { a.enter href=(super::sidethreads(&read.thread, 1)) { "All sidethreads" } }
            }
        }
        h2.turn { span { "What of the thread did not fit" } }
        article.block {
            @if shape.misfits.is_empty() {
                p.quiet { "Nothing" }
            } @else {
                ul { @for (why, all) in &by_kind(read) { li { (total(read, *why, all)) } } }
                p { a.enter href=(super::misfits(&read.thread, 1)) { "Each of them" } }
            }
        }
    };
    let title = format!("branch {name}");
    Some(still(read, title, &head, body, html! {}))
}

/// A page that is brought on as one.
fn still(read: &Read, title: String, head: &Html, above: Html, end: Html) -> Page {
    Page {
        thread: read.thread.clone(),
        title,
        head: top(&read.thread, head),
        above,
        turns: Vec::new(),
        end,
    }
}

/// A part of segment `n` of the view of branch `name`.
pub fn segment(read: &Read, name: &str, n: usize, part: usize) -> Option<Page> {
    let thread = &read.shape.thread;
    let branch = thread.branches.get(name)?;
    let segments: Vec<&Segment> = view(&thread.trunk, branch).collect();
    let segment = segments.get(n)?;
    let mut shown = Shown::new(read, Holder::Branch(branch.id));
    let to = |n: usize| super::segment(&read.thread, name, n, 1);
    let head = html! {
        p {
            a.up href=(super::branch(&read.thread, name)) {
                "Branch " (read.shape.holder(shown.holder)) " " span dir="auto" { (name) }
            }
        }
        p {
            @if let Some(before) = n.checked_sub(1) { a href=(to(before)) { "Segment " (before) } " " }
            b { "Segment " (n) }
            @if n + 1 < segments.len() { " " a href=(to(n + 1)) { "Segment " (n + 1) } }
        }
        p.quiet { (about(read, segment)) }
    };
    // What comes before the first part is the last part of the segment before.
    let beside = |n: usize, part: usize| {
        let url = super::segment(&read.thread, name, n, part);
        (format!("Segment {n}"), url)
    };
    let before = n
        .checked_sub(1)
        .map(|n| beside(n, count(size(segments[n]))));
    let ways = Ways {
        to: &|part| super::segment(&read.thread, name, n, part),
        before,
        after: (n + 1 < segments.len()).then(|| beside(n + 1, 1)),
    };
    let (more, turns) = shown.part(segment, part, ways)?;
    Some(Page {
        thread: read.thread.clone(),
        title: format!("branch {name}, segment {n}"),
        head: top(&read.thread, &head),
        above: more.clone(),
        turns,
        end: more,
    })
}

/// What a link to the page of the one branch says.
fn the_branch(read: &Read) -> Html {
    let branch = read.shape.thread.branches.get(MAIN);
    let holder = branch.map(|branch| Holder::Branch(branch.id));
    html! { "Branch " @if let Some(holder) = holder { (read.shape.holder(holder)) " " } (MAIN) }
}

/// A part of a sidethread, and each place where it is linked.
pub fn sidethread(read: &Read, id: Id, part: usize) -> Option<Page> {
    let shape = &read.shape;
    let Sidethread { segment, links, .. } = shape.thread.sidethreads.iter().find(|s| s.id == id)?;
    let mut shown = Shown::new(read, Holder::Sidethread(id));
    let task = task(read, segment);
    // Up from here is the item that started it.
    let from = links.first().and_then(|&(one, other)| {
        let mut ends = [one, other].into_iter();
        let place =
            ends.find_map(|id| read.places.get(&id).filter(|p| p.holder != shown.holder))?;
        Some((
            shape.address(place),
            url(read, place, &shape.address(place))?,
        ))
    });
    let head = html! {
        p { a href=(super::of(&read.thread)) { (the_branch(read)) } }
        p { "Sidethread " b { (shape.holder(shown.holder)) } " " b dir="auto" { (task) } }
        @if let Some((address, url)) = from { p { a.up href=(url) { "Back to " (address) } } }
        p.quiet { (about(read, segment)) }
    };
    let to = |part| super::sidethread(&read.thread, id, part);
    let (more, turns) = shown.part(segment, part, Ways::to(&to))?;
    Some(Page {
        thread: read.thread.clone(),
        title: format!("sidethread {task}"),
        head: top(&read.thread, &head),
        above: html! {
            h2.turn { span { "Links: " (links.len()) } }
            article.block { (shown.links(links)) }
            (more)
        },
        turns,
        end: more,
    })
}

/// A part of the list of sidethreads, in the order in which they started.
pub fn sidethreads(read: &Read, part: usize) -> Option<Page> {
    let all = &read.shape.thread.sidethreads;
    let to = |part| super::sidethreads(&read.thread, part);
    let (from, more) = parts(part, all.len(), "sidethread", Ways::to(&to))?;
    let head = html! {
        p { a.up href=(super::of(&read.thread)) { (the_branch(read)) } }
        p { "Sidethreads" }
    };
    let body = html! {
        (more)
        h2.turn { span { "Sidethreads: " (all.len()) } }
        @for Sidethread { id, segment, links } in all.iter().skip(from).take(PART) {
            @let shown = Shown::new(read, Holder::Sidethread(*id));
            article.block {
                a.enter.in href=(super::sidethread(&read.thread, *id, 1)) {
                    (read.shape.holder(shown.holder)) " " span dir="auto" { (task(read, segment)) }
                }
                " " span.quiet { (about(read, segment)) }
                (shown.links(links))
            }
        }
    };
    Some(still(read, "sidethreads".into(), &head, body, more))
}

/// A part of the list of what did not fit, kind by kind.
pub fn misfits(read: &Read, part: usize) -> Option<Page> {
    let all = by_kind(read);
    let rows = all
        .iter()
        .flat_map(|(why, of)| of.iter().map(|&n| (*why, n)));
    let rows: Vec<(Why, usize)> = rows.collect();
    let to = |part| super::misfits(&read.thread, part);
    let (from, more) = parts(part, rows.len(), "misfit", Ways::to(&to))?;
    let head = html! {
        p { "What of the thread did not fit" }
        p { a.up href=(super::of(&read.thread)) { (the_branch(read)) } }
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
    };
    Some(still(read, "what did not fit".into(), &head, body, more))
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

/// What draws the items of a thread, for a page about one branch or sidethread, `holder`.
struct Shown<'r> {
    read: &'r Read,
    holder: Holder,
    /// The items on the page.
    here: HashSet<Id>,
}

/// The turns of a page, as far as they are drawn.
#[derive(Default)]
struct Feed {
    turns: Vec<Turn>,
    /// The tool calls since the last other block.
    calls: Vec<Unit>,
}

impl Feed {
    fn turn(&mut self, address: String, bar: Html) {
        self.end_calls();
        self.turns.push(Turn {
            address,
            bar,
            blocks: Vec::new(),
        });
    }

    fn unit(&mut self, unit: Unit) {
        self.end_calls();
        self.block(Block::One(unit));
    }

    fn block(&mut self, block: Block) {
        if let Some(turn) = self.turns.last_mut() {
            turn.blocks.push(block);
        }
    }

    /// Calls that stand next to each other are in one block.
    fn end_calls(&mut self) {
        let calls = std::mem::take(&mut self.calls);
        if !calls.is_empty() {
            self.block(Block::Calls(calls));
        }
    }
}

impl<'r> Shown<'r> {
    fn new(read: &'r Read, holder: Holder) -> Shown<'r> {
        Shown {
            read,
            holder,
            here: HashSet::new(),
        }
    }

    /// The links from a part of `segment` to its neighbours, and its turns and marks. None if there is no such
    /// part.
    fn part(&mut self, segment: &Segment, part: usize, ways: Ways) -> Option<(Html, Vec<Turn>)> {
        let (from, more) = parts(part, size(segment), "item", ways)?;
        let turns = segment.turns.iter();
        let items = turns.flat_map(|turn| (0..).zip(&turn.items).map(move |i| (turn, i)));
        let items: Vec<(&core::Turn, (usize, &core::Item))> = items.skip(from).take(PART).collect();
        self.here = items.iter().map(|(_, (_, item))| item.id).collect();
        let mut feed = Feed::default();
        for (turn, (i, item)) in items {
            if i == 0 || feed.turns.is_empty() {
                let address = turn_address(self.read, turn);
                let bar = self.bar(&address, turn, i > 0);
                feed.turn(address, bar);
            }
            self.marks(&self.read.before, item.id, &mut feed);
            match self.read.items.get(&item.id).map(|of| &of.says) {
                // It is on the line of its call.
                Some(Says::Output {
                    call: Some(call), ..
                }) if self.here.contains(call) => {}
                Some(Says::Call { .. } | Says::Output { .. }) => {
                    feed.calls.push(self.call(item.id, &closed(item.id)));
                }
                Some(Says::Words(_)) | None => feed.unit(self.block(item.id)),
            }
            self.marks(&self.read.after, item.id, &mut feed);
        }
        feed.end_calls();
        Some((more, feed.turns))
    }

    fn bar(&self, address: &str, turn: &core::Turn, is_continued: bool) -> Html {
        let first = turn.items.first();
        let at = first.and_then(|item| Some(self.read.items.get(&item.id)?.at));
        html! {
            span {
                "Turn " a.here href={ "#" (address) } { (address) }
                @if is_continued { ", continued" }
            }
            @if let Some(at) = &at { " " (time(at, full(at))) }
        }
    }

    /// An item that is a block by itself.
    fn block(&self, id: Id) -> Unit {
        let stored = self.read.items.get(&id);
        let (class, says) = match stored.map(|of| (&of.says, of.harness)) {
            // The user does not speak to a subagent; what reads as his words there is what it was given.
            Some((Says::Words(Kind::User(t)), _))
                if matches!(self.holder, Holder::Sidethread(_)) =>
            {
                (
                    "agent",
                    said::message(&html! { "Task" }, None, &markdown::html(t)),
                )
            }
            Some((Says::Words(Kind::User(t)), _)) => (
                "user",
                said::message(&html! { "You" }, None, &markdown::typed(t)),
            ),
            Some((Says::Words(Kind::Work { from, text }), harness)) => {
                let framed =
                    harness.map_or_else(|| Framed::bare(text), |h| h.adapter().open(from, text));
                let who = html! { "Agent: " span dir="auto" { (from) } };
                let text = markdown::html(&framed.body);
                (
                    "agent",
                    said::message(&who, framed.notice.as_deref(), &text),
                )
            }
            Some((Says::Words(Kind::Text(t)), _)) => (
                "assistant",
                said::message(&html! { "Assistant" }, None, &markdown::html(t)),
            ),
            Some((Says::Words(Kind::Marker(m)), _)) => {
                ("marker", html! { p { (marker(m)) (said::reason(m)) } })
            }
            Some(_) | None => (
                "marker",
                html! { p.error { "The reader did not say what kind of item this is." } },
            ),
        };
        let address = self.address(id);
        let says = html! {
            a.place href={ "#" (address) } { (address) }
            (says)
            (self.linked(&[id]))
        };
        Unit {
            id: address,
            of: id,
            class,
            says,
        }
    }

    /// The line of a tool call and its output, or of an output whose call is not on the page. It leads to
    /// what the two say, and `inside` is what of that is shown already.
    fn call(&self, id: Id, inside: &Html) -> Unit {
        let (call, output) = match self.read.items.get(&id).map(|item| &item.says) {
            Some(Says::Call { output, .. }) => (Some(id), *output),
            Some(Says::Output { call, .. }) => (*call, Some(id)),
            _ => (None, None),
        };
        let says = |id: Option<Id>| self.read.items.get(&id?).map(|item| &item.says);
        let asked = match (call, says(call)) {
            (Some(call), Some(Says::Call { row, .. })) => Some(row.read(call)),
            _ => None,
        };
        let is_error = matches!(says(output), Some(Says::Output { is_error: true, .. }));
        let own: Vec<Id> = [call, output].into_iter().flatten().collect();
        let says = html! {
                a.ask href=(super::call(&self.read.thread, id, false)) {
                    @if call != Some(id) { "Output of " }
                    @match asked {
                        Some(Ok(Kind::ToolCall { name, input, .. })) => {
                            b dir="auto" { (name) } " " code dir="ltr" { (told(&input)) }
                        }
                        Some(Ok(_)) => span.error { "The store has no tool call here." },
                        Some(Err(e)) => span.error dir="auto" { (error::line(&e)) },
                        None => "a call that is not in the thread",
                    }
                }
                span.places {
                    @if is_error { span.error { "failed" } } @else if output.is_none() { span.quiet.waits { "no output" } }
                    @for &part in &own { " " (self.place(part, id)) }
                }
                (inside)
                (self.linked(&own))
        };
        Unit {
            id: self.address(id),
            of: id,
            class: "",
            says,
        }
    }

    /// The address of `id`, one of the two items on the line of `line`. On this page the one that is not the
    /// line's own is found by it here.
    fn place(&self, id: Id, line: Id) -> Html {
        let address = self.address(id);
        let place = self.read.places.get(&id);
        let is_here = self.here.contains(&id);
        let own = format!("#{address}");
        let url = match is_here {
            true => Some(own),
            false => place.and_then(|place| url(self.read, place, &address)),
        };
        html! {
            a.place id=[(is_here && id != line).then_some(&address)] href=[url] { (address) }
        }
    }

    /// The ways to what some items are linked with.
    fn linked(&self, items: &[Id]) -> Html {
        let links = items.iter().filter_map(|id| self.read.links.get(id));
        let links: Vec<&Link> = links.flatten().collect();
        html! {
            @if !links.is_empty() {
                ul.links { @for link in links { li { (self.link(link)) } } }
            }
        }
    }

    fn link(&self, link: &Link) -> Html {
        let place = self.read.places.get(&link.other);
        let sidethreads = &self.read.shape.thread.sidethreads;
        let sidethread = place.and_then(|place| match place.holder {
            Holder::Sidethread(id) if link.leads_in => sidethreads.iter().find(|s| s.id == id),
            _ => None,
        });
        match sidethread {
            Some(s) => {
                let says =
                    html! { "Sidethread " b dir="auto" { (task(self.read, &s.segment)) } " " };
                self.way(link.other, "enter in", &says)
            }
            None => html! { "Linked with " (self.way(link.other, "enter", &html! {})) },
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
                    li {
                        (self.way(own, "", &html! {})) " with " (self.way(other, "enter", &html! {}))
                    }
                }
            }
        }
    }

    /// The way to an item: `says`, and its address.
    fn way(&self, item: Id, class: &str, says: &Html) -> Html {
        let address = self.address(item);
        let place = self.read.places.get(&item);
        html! {
            @match place.and_then(|place| url(self.read, place, &address)) {
                Some(url) => a.(class) href=(url) { (says) (address) },
                None => { (says) (address) },
            }
        }
    }

    fn address(&self, item: Id) -> String {
        let place = self.read.places.get(&item);
        place.map_or("?".into(), |place| self.read.shape.address(place))
    }

    /// Marks the misfits that `at` has for `item`.
    fn marks(&self, at: &HashMap<Id, Vec<usize>>, item: Id, feed: &mut Feed) {
        for &n in at.get(&item).into_iter().flatten() {
            let misfit = &self.read.shape.misfits[n];
            let Misfit { why, left_out, .. } = misfit;
            let (name, says, _) = why.says();
            feed.unit(Unit {
                id: mark(misfit),
                of: misfit.id(),
                class: "marker",
                says: html! {
                    p {
                        @if left_out.is_empty() { "Did not fit" }
                        @else { (plural(left_out.len() as u64, "item")) " left out here" }
                        ", " b { (name) } ". " (says)
                    }
                },
            });
        }
    }
}

/// The address of a turn, by where its first item is.
fn turn_address(read: &Read, turn: &core::Turn) -> String {
    let first = turn.items.first();
    let place = first.and_then(|item| read.places.get(&item.id));
    place.map_or("?".into(), |place| {
        read.shape.turn(place.holder, place.turn)
    })
}

/// What a tool was given, on one line: its most telling part, or all of it if there is no text in it.
fn told(input: &Value) -> String {
    let telling = input.as_object().and_then(|fields| {
        let known = TELLING.iter().find_map(|&name| fields.get(name));
        known.or_else(|| fields.values().find(|value| value.is_string()))
    });
    let text = match telling.unwrap_or(input) {
        Value::Null => String::new(),
        Value::Object(fields) if fields.is_empty() => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    let text = text.trim();
    let line = text.lines().next().unwrap_or_default();
    let end = line
        .char_indices()
        .nth(ASKED)
        .map_or(line.len(), |(i, _)| i);
    match end < text.len() {
        true => format!("{} …", &line[..end]),
        false => line.to_owned(),
    }
}

/// The page of a tool call, for a browser without the script, or for a tab of its own.
pub fn call(read: &Read, id: Id, call: &Call, is_whole: bool) -> Html {
    let place = read.places.get(&id);
    let shown = Shown::new(read, place.map_or(Holder::Trunk, |place| place.holder));
    let address = shown.address(id);
    let head = html! {
        p { "Tool call " b { (address) } }
        @if let Some(url) = place.and_then(|place| url(read, place, &address)) {
            p { a.up href=(url) { "Back to " (address) } }
        }
    };
    let says = shown.call(id, &inside(read, id, call, is_whole)).says;
    let body = html! { article.block.tools { div.use id=(address) { (says) } } };
    alone(&read.thread, &format!("call {address}"), &head, &body)
}

/// What a tool call was given and what came of it, for under its line.
pub fn inside(read: &Read, id: Id, Call { call, output }: &Call, is_whole: bool) -> Html {
    let all = super::call(&read.thread, id, true);
    let rest = (!is_whole).then_some(&*all);
    let part = |name: &str, value: &Value| match value {
        Value::String(text) => words(name, text, false, rest),
        other => words(name, &format!("{other:#}"), false, rest),
    };
    under_line(
        id,
        &html! {
            @match call {
                Some((_, Value::Object(fields))) => {
                    @let most = if is_whole { fields.len() } else { LINES };
                    @for (name, value) in fields.iter().take(most) { (part(name, value)) }
                    @if fields.len() > most {
                        p { a.button.rest href=(all) { "Show all " (plural(fields.len() as u64, "field")) } }
                    }
                    @if fields.is_empty() { p.quiet { "It was given nothing." } }
                }
                Some((_, Value::Null)) => p.quiet { "It was given nothing." },
                Some((_, input)) => (part("Input", input)),
                None => p.quiet { "The call is not in the thread." },
            }
            @match output {
                Some((text, is_error)) => (words(if *is_error { "Error" } else { "Output" }, text, *is_error, rest)),
                None => p.quiet.waits { "The store has no output of it." },
            }
        },
    )
}

/// The same for a call that could not be read.
pub fn not_inside(id: Id, error: &str) -> Html {
    under_line(
        id,
        &html! { p.error role="alert" dir="auto" { "It could not be read: " (error) } },
    )
}

/// The element under the line of a call. The script puts it in the place of the one with its id.
fn under_line(id: Id, says: &Html) -> Html {
    html! { div.inside id=(under(id)) { (says) } }
}

/// The same before the call was opened. A line that is drawn again leaves it to the reader: by the attribute
/// Datastar keeps what is there, and `shape.js` puts it on one that is open too.
fn closed(id: Id) -> Html {
    html! { div.inside id=(under(id)) data-ignore-morph {} }
}

fn under(Id(id): Id) -> String {
    format!("in-{id:016x}")
}

/// A text of a tool call under its name, letter by letter. If it is long and there is a link to the `rest`, it
/// is its first part.
fn words(name: &str, text: &str, is_error: bool, rest: Option<&str>) -> Html {
    let name = html! { span.name.error[is_error] dir="auto" { (name) } };
    let by_lines = text.match_indices('\n').nth(LINES - 1);
    let by_lines = by_lines.map_or(text.len(), |(i, _)| i);
    let by_letters = text.char_indices().nth(LETTERS);
    let by_letters = by_letters.map_or(text.len(), |(i, _)| i);
    let end = by_lines.min(by_letters);
    let rest = rest.filter(|_| end < text.trim_end().len());
    html! {
        @if text.trim().is_empty() {
            p.words { (name) ", empty" }
        } @else if !text.trim_end().contains('\n') && text.chars().count() <= SHORT {
            p.words { (name) " " code dir="ltr" { (text) } }
        } @else {
            div.words {
                p { (name) }
                pre dir="ltr" { code { @if rest.is_some() { (text[..end]) } @else { (text) } } }
                @if let Some(rest) = rest {
                    a.button.rest href=(rest) {
                        "Show all "
                        @if by_lines <= by_letters { (plural(text.lines().count() as u64, "line")) }
                        @else { (plural(text.chars().count() as u64, "letter")) }
                    }
                }
            }
        }
    }
}

/// The ways out of a part: to another part, and from the first and the last to what is beside the whole, each
/// with its name.
struct Ways<'w> {
    to: &'w dyn Fn(usize) -> String,
    before: Option<(String, String)>,
    after: Option<(String, String)>,
}

impl<'w> Ways<'w> {
    fn to(to: &'w dyn Fn(usize) -> String) -> Ways<'w> {
        Ways {
            to,
            before: None,
            after: None,
        }
    }
}

/// How many parts `all` things are in.
fn count(all: usize) -> usize {
    all.div_ceil(PART).max(1)
}

/// Where a part of `all` things begins, and the links from it to the others. None if there is no such part.
fn parts(part: usize, all: usize, what: &str, ways: Ways) -> Option<(usize, Html)> {
    let count = count(all);
    let from = part.checked_sub(1).filter(|_| part <= count)? * PART;
    let to = ways.to;
    let link = |part: usize, words: &str| html! { a href=(to(part)) { (words) } };
    let before = match part {
        1 => ways.before,
        _ => Some(("Earlier".into(), to(part - 1))),
    };
    let after = match part == count {
        true => ways.after,
        false => Some(("Later".into(), to(part + 1))),
    };
    let more = html! {
        @if count > 1 || before.is_some() || after.is_some() {
            p.more {
                @if part > 2 { (link(1, "First")) " " }
                // One reads on from its end.
                @if let Some((words, url)) = &before { a.button rel="prev" href={ (url) "#end" } { (words) } " " }
                "Part " (part) " of " (count) ", of " (plural(all as u64, what))
                @if let Some((words, url)) = &after { " " a.button rel="next" href=(url) { (words) } }
                @if part + 1 < count { " " (link(count, "Last")) }
            }
        }
    };
    Some((from, more))
}

/// A segment's state, session, turns, and when it began.
fn about(read: &Read, segment: &Segment) -> Html {
    let address = |turn: Option<&core::Turn>| Some(turn_address(read, turn?));
    let ends = address(segment.turns.first()).zip(address(segment.turns.last()));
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
    alone(thread, "nothing here", &html! {}, &body)
}

pub fn failed(thread: &ThreadId, error: &str) -> Html {
    let body = page::failed("The thread could not be read", error, "");
    alone(thread, "not read", &html! {}, &body)
}

/// The keys that `shape.js` knows. The browser opens and closes the list.
fn keys() -> Html {
    let rows = [
        (
            "j k",
            "Next and previous item. In a long one, down and up a screen first",
        ),
        ("n p", "Next and previous turn"),
        (
            "N P",
            "Next and previous part, and from the last one the next segment",
        ),
        ("Home End", "First and last item of this page"),
        (
            "Enter",
            "Go to what the item is linked with, such as a sidethread. Else open it, or close it",
        ),
        (
            "-",
            "Open or close it: a tool call, or what the harness wrote around a message",
        ),
        ("+", "Show all of the long texts of an open call"),
        (
            "Escape",
            "Back from a sidethread to where you came from; else up",
        ),
        ("?", "This list"),
    ];
    html! {
        div.keys #keys popover {
            h2 { "Keys" }
            dl {
                @for (keys, does) in rows {
                    dt { @for key in keys.split(' ') { kbd { (key) } " " } }
                    dd { (does) }
                }
            }
        }
    }
}

/// A page about `thread` that is not followed.
fn alone(thread: &ThreadId, title: &str, head: &Html, body: &Html) -> Html {
    let head = html! { header.head { (top(thread, head)) } };
    document(thread, title, &head, body)
}

/// What stands above the feed: the thread's name, and beside it `about`.
fn top(thread: &ThreadId, about: &Html) -> Html {
    html! {
        h1 {
            span.quiet dir="auto" { (thread.project) } " "
            a href=(address::of(thread)) dir="auto" { (thread.name) }
        }
        (about)
        button type="button" popovertarget="keys" { "Keys" }
    }
}

/// A page that is followed, whole.
pub fn whole(page: &Page) -> Html {
    let (head, feed) = page.html();
    document(&page.thread, &page.title, &head, &feed)
}

fn document(thread: &ThreadId, title: &str, head: &Html, feed: &Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width";
                title { (thread.name) ", " (title) " · " (thread.project) }
                link rel="stylesheet" href="/style.css";
                script type="module" src="/shape.js" {}
            }
            body.app.alone {
                main {
                    (head)
                    div.feed tabindex="0" role="region" aria-label="The thread" { (feed) }
                    button.below #below type="button" hidden {}
                }
                (keys())
                p.told #lost role="status" hidden {
                    "No answer from the server; trying again. If ai app was started anew, open the \
                     address it printed."
                }
                (notice(""))
            }
        }
    }
}
