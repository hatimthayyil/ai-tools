//! A message's Markdown as HTML.
//!
//! This is the page's wall against what a message holds. The parser's events become a tree of
//! [`Node`]s, and [`Node::append_html_to`] writes each as one of the elements spelled out there; maud
//! escapes every text and every value. HTML in a message is text like any other. The one text of a
//! message in an attribute is the address of a link, and only if it is `http` or `https`.
//!
//! A message is also shown whole: every letter and digit of it is on the page, in its order, but for
//! these:
//!
//! - The address of a link to the web is in its `href`.
//! - The `x` of a task that is done is a ticked box.
//! - A link whose text is where it leads says it once.
//! - An entity such as `&amp;` is the character it stands for.
//!
//! Markdown would leave out more: lines that define a reference, the cells of a table's row that no
//! heading stands over, a link's title, what stands after a code block's mark, and the numbers that the
//! user gave the items of a list.
//!
//! Text can be Arabic, English, or both in one sentence:
//!
//! - Each paragraph, heading, list, item, quote and cell runs in the direction of most of its letters.
//!   The first letter, by which `dir="auto"` goes, would turn round an English sentence that opens
//!   with an Arabic word. A table goes by its headings. Code does not count.
//! - Each run of text from right to left is set apart, or the numbers and brackets beside it would
//!   change places.
//! - Code runs from left to right.

use std::{
    borrow::Cow,
    ops::{AddAssign, Range},
    sync::LazyLock,
};

use maud::{Html, Output, ToHtml, html, html_lazy};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use regex::Regex;

/// The most elements one can stand inside another. One that is deeper is shown as it was typed, so that
/// no message can use up the stack.
const DEPTH: usize = 32;

/// The Markdown that a message can use.
const OPTIONS: Options = Options::ENABLE_TABLES
    .union(Options::ENABLE_STRIKETHROUGH)
    .union(Options::ENABLE_TASKLISTS);

/// The HTML of a message that is Markdown.
pub fn html(text: &str) -> Html {
    render(text, false)
}

/// The HTML of a message the user typed. He ends a line where he wants it to end, and writes his
/// answer on the line under a quote, which Markdown would take into the quote.
pub fn typed(text: &str) -> Html {
    render(&quotes_end(text), true)
}

fn render(text: &str, keeps_lines: bool) -> Html {
    let nodes = without_definitions(text).map(|text| parse(&text, keeps_lines));
    let nodes = nodes
        .filter(|all| all.iter().any(Node::is_seen))
        .unwrap_or_else(|| vec![plain(text)]);
    html! { @for n in &nodes { (n) } }
}

/// `text` as it is, in one paragraph.
fn plain(text: &str) -> Node {
    let mut lines = Vec::new();
    for line in text.trim().lines() {
        if !lines.is_empty() {
            lines.push(Node::Break);
        }
        lines.push(Node::Text(line.to_owned()));
    }
    Node::Element(Element::Paragraph, lines)
}

/// `text` with an empty line after each quote that another line follows.
fn quotes_end(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut in_quote = false;
    // The mark of the code block that is open: its character, and how many there are.
    let mut fence: Option<(char, usize)> = None;
    for line in text.split_inclusive('\n') {
        let t = line.trim();
        let mark = t.chars().next().filter(|c| "`~".contains(*c));
        let marks = mark.map_or(0, |m| t.chars().take_while(|c| *c == m).count());
        match fence {
            Some((m, n)) => {
                if mark == Some(m) && marks >= n && t.chars().count() == marks {
                    fence = None;
                }
            }
            None => {
                let quotes = t.starts_with('>');
                if in_quote && !quotes && !t.is_empty() {
                    out.push('\n');
                }
                in_quote = quotes;
                // Code within a line can begin with three backticks too, and ends in the line.
                let is_within = mark == Some('`') && t[marks..].contains('`');
                fence = mark
                    .filter(|_| marks >= 3 && !is_within)
                    .map(|m| (m, marks));
            }
        }
        out.push_str(line);
    }
    out
}

/// `text` in which no line defines a reference, as `[kiln]: https://kiln.example` does: Markdown takes
/// such a line out of the message. A backslash makes it text, and `[the kiln][kiln]` with it. `None`
/// when that does not get rid of them all.
fn without_definitions(text: &str) -> Option<Cow<'_, str>> {
    /// Where such a line can begin, behind the marks of the quotes and lists it stands in.
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^(?:[ \t]|>|[-+*][ \t]|[0-9]{1,9}[.)][ \t])*(\[)(?:[^\]\\\n]|\\.)*\]:")
            .expect("a valid pattern")
    });
    let mut text = Cow::Borrowed(text);
    // Without one such line another can come to be one, so it looks again.
    for _ in 0..4 {
        let parser = Parser::new_ext(&text, OPTIONS);
        let definitions = parser.reference_definitions().iter();
        let mut at: Vec<usize> = definitions.map(|(_, d)| d.span.start).collect();
        if at.is_empty() {
            return Some(text);
        }
        // What is shown as it was typed, where a backslash would be seen.
        let typed: Vec<Range<usize>> = parser
            .into_offset_iter()
            .filter(|(e, _)| {
                matches!(
                    e,
                    Event::Code(_) | Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock)
                )
            })
            .map(|(_, range)| range)
            .collect();
        // Of two lines that define the same, the parser tells of one.
        let mut next = 0;
        for c in LINE.captures_iter(&text) {
            let i = c.get(1).map_or(0, |m| m.start());
            while typed.get(next).is_some_and(|t| t.end <= i) {
                next += 1;
            }
            if typed.get(next).is_none_or(|t| i < t.start) {
                at.push(i);
            }
        }
        at.sort_unstable();
        at.dedup();
        let mut marked = String::with_capacity(text.len() + at.len());
        let mut done = 0;
        for i in at {
            marked.push_str(&text[done..i]);
            marked.push('\\');
            done = i;
        }
        marked.push_str(&text[done..]);
        text = Cow::Owned(marked);
    }
    None
}

/// A piece of a message.
enum Node {
    Text(String),
    Code(String),
    Break,
    Rule,
    /// The box of a task in a list.
    Task(bool),
    Element(Element, Vec<Node>),
}

enum Element {
    Paragraph,
    Heading(HeadingLevel),
    Quote,
    /// With the number of its first item, if they are numbered.
    List(Option<u64>),
    Item(Number),
    CodeBlock,
    /// What stands after a code block's mark: its language, or anything else.
    Caption,
    Table,
    Head,
    Row,
    Cell(Alignment),
    Emphasis,
    Strong,
    Deleted,
    Link(Target),
    Image(Target),
}

/// The number of an item in a list.
enum Number {
    /// The list has none, or this is one more than the last.
    Next,
    Other(u64),
    /// As it was typed, when that is not how a browser writes it: `01`.
    Typed(u64, String),
}

/// Where a link leads.
struct Target {
    to: String,
    title: String,
}

impl Node {
    /// Whether there is something of it to see.
    fn is_seen(&self) -> bool {
        match self {
            Node::Text(t) | Node::Code(t) => !t.trim().is_empty(),
            Node::Break => false,
            Node::Rule | Node::Task(_) => true,
            Node::Element(Element::Link(t) | Element::Image(t), _) if !t.to.is_empty() => true,
            Node::Element(_, inside) => inside.iter().any(Node::is_seen),
        }
    }
}

fn parse(text: &str, keeps_lines: bool) -> Vec<Node> {
    let mut root = Vec::new();
    let mut open: Vec<(Element, Vec<Node>)> = Vec::new();
    // How many elements are open that are too deep, and are passed over; and the source of the first of
    // them, which is shown in their place.
    let (mut deeper, mut typed) = (0, 0..0);
    // Where the last item of a list began.
    let mut item_start = 0;
    // Of the open table: its columns, the column of the next cell, and where the last one ended.
    let (mut columns, mut column, mut cell_end) = (Vec::new(), 0, 0);
    // Of each open list, the number of its next item if it is one more than the last.
    let mut numbers: Vec<Option<u64>> = Vec::new();
    for (event, range) in Parser::new_ext(text, OPTIONS).into_offset_iter() {
        // The parser takes the box of a task before a table, and does not tell of it.
        if let (Event::Start(Tag::Table(_)), 0) = (&event, deeper)
            && let Some((Element::Item(_), inside)) = open.last_mut()
            && inside.is_empty()
            && let Some(done) = task(&text[item_start..range.start])
        {
            inside.push(Node::Task(done));
        }
        let node = match event {
            Event::Start(_) if deeper > 0 => {
                deeper += 1;
                continue;
            }
            Event::End(_) if deeper > 0 => {
                deeper -= 1;
                continue;
            }
            // Its box stands before the paragraph that it is told in.
            Event::TaskListMarker(done) if deeper > 0 && !typed.contains(&range.start) => {
                if let Some((_, inside)) = open.last_mut() {
                    inside.insert(inside.len().saturating_sub(1), Node::Task(done));
                }
                continue;
            }
            _ if deeper > 0 => continue,
            Event::Start(ref tag)
                // A table needs room for its rows and cells too.
                if open.len() + usize::from(matches!(tag, Tag::Table(_))) * 2 >= DEPTH =>
            {
                deeper = 1;
                typed = range.clone();
                Node::Text(text[range].to_owned())
            }
            Event::Start(tag) => {
                if matches!(tag, Tag::Item) {
                    item_start = range.start;
                }
                let element = match tag {
                    Tag::Heading { level, .. } => Element::Heading(level),
                    Tag::BlockQuote(_) => Element::Quote,
                    Tag::CodeBlock(kind) => {
                        if let CodeBlockKind::Fenced(says) = kind
                            && !says.trim().is_empty()
                        {
                            let to = open.last_mut().map_or(&mut root, |(_, inside)| inside);
                            let says = vec![Node::Text(says.into_string())];
                            to.push(Node::Element(Element::Caption, says));
                        }
                        Element::CodeBlock
                    }
                    Tag::List(first) => {
                        numbers.push(first);
                        Element::List(first)
                    }
                    Tag::Item => Element::Item(match numbers.last_mut() {
                        Some(Some(next)) => {
                            let digits = digits(&text[range.start..]);
                            let own = digits.parse().unwrap_or(*next);
                            let is_next = own == *next;
                            *next = own + 1;
                            if !digits.is_empty() && digits != own.to_string() {
                                Number::Typed(own, digits.to_owned())
                            } else if is_next {
                                Number::Next
                            } else {
                                Number::Other(own)
                            }
                        }
                        _ => Number::Next,
                    }),
                    Tag::Table(all) => {
                        columns = all;
                        Element::Table
                    }
                    Tag::TableHead => {
                        column = 0;
                        Element::Head
                    }
                    Tag::TableRow => {
                        column = 0;
                        Element::Row
                    }
                    Tag::TableCell => {
                        column += 1;
                        let at = columns.get(column - 1);
                        Element::Cell(at.copied().unwrap_or(Alignment::None))
                    }
                    Tag::Emphasis => Element::Emphasis,
                    Tag::Strong => Element::Strong,
                    Tag::Strikethrough => Element::Deleted,
                    Tag::Link {
                        dest_url, title, ..
                    } => Element::Link(Target {
                        to: dest_url.into_string(),
                        title: title.into_string(),
                    }),
                    Tag::Image {
                        dest_url, title, ..
                    } => Element::Image(Target {
                        to: dest_url.into_string(),
                        title: title.into_string(),
                    }),
                    // A block of HTML is a paragraph that shows it. The rest are of extensions that
                    // are off.
                    Tag::Paragraph
                    | Tag::HtmlBlock
                    | Tag::FootnoteDefinition(_)
                    | Tag::DefinitionList
                    | Tag::DefinitionListTitle
                    | Tag::DefinitionListDefinition
                    | Tag::Superscript
                    | Tag::Subscript
                    | Tag::MetadataBlock(_) => Element::Paragraph,
                };
                open.push((element, Vec::new()));
                continue;
            }
            Event::End(tag) => {
                let Some((element, mut inside)) = open.pop() else {
                    continue;
                };
                match tag {
                    TagEnd::List(_) => _ = numbers.pop(),
                    TagEnd::TableCell => cell_end = range.end,
                    TagEnd::TableRow => inside.extend(cells_beyond(&text[cell_end..range.end])),
                    _ => {}
                }
                Node::Element(element, inside)
            }
            Event::Html(t) => {
                let to = open.last_mut().map_or(&mut root, |(_, inside)| inside);
                // It comes a line at a time.
                if !to.is_empty() {
                    to.push(Node::Break);
                }
                Node::Text(t.trim_end_matches(['\r', '\n']).to_owned())
            }
            Event::Text(t)
            | Event::InlineHtml(t)
            | Event::InlineMath(t)
            | Event::DisplayMath(t)
            | Event::FootnoteReference(t) => Node::Text(t.into_string()),
            Event::Code(t) => Node::Code(t.into_string()),
            Event::SoftBreak if keeps_lines => Node::Break,
            Event::SoftBreak => Node::Text("\n".into()),
            Event::HardBreak => Node::Break,
            Event::Rule => Node::Rule,
            Event::TaskListMarker(done) => Node::Task(done),
        };
        let to = open.last_mut().map_or(&mut root, |(_, inside)| inside);
        match (to.last_mut(), node) {
            // The parser cuts a text at each character it looked at.
            (Some(Node::Text(before)), Node::Text(more)) => before.push_str(&more),
            (_, node) => to.push(node),
        }
    }
    root
}

/// The digits of the number that `item`, an item of a numbered list, begins with. If a tab stands after
/// the mark of a quote, the parser counts both to the item.
fn digits(item: &str) -> &str {
    let item = item.trim_start_matches([' ', '\t', '>']);
    let end = item.find(|c: char| !c.is_ascii_digit());
    &item[..end.unwrap_or(item.len())]
}

/// Whether the task is done whose box is in `mark`, what stands before an item's text.
fn task(mark: &str) -> Option<bool> {
    let (_, mark) = mark.split_once('[')?;
    match mark.trim_end() {
        " ]" | "\t]" => Some(false),
        "x]" | "X]" => Some(true),
        _ => None,
    }
}

/// The cells that `rest` holds, what stands in a table's row after its last cell under a heading.
fn cells_beyond(rest: &str) -> Vec<Node> {
    let rest = rest.trim();
    let rest = rest.strip_prefix('|').unwrap_or(rest);
    let rest = rest.strip_suffix('|').unwrap_or(rest);
    if rest.trim().is_empty() {
        return Vec::new();
    }
    let cell = |t: &str| {
        let says = Node::Text(t.trim().to_owned());
        Node::Element(Element::Cell(Alignment::None), vec![says])
    };
    rest.split('|').map(cell).collect()
}

/// How many letters run from right to left, and how many from left to right.
#[derive(Clone, Copy, Default)]
struct Letters {
    rtl: usize,
    ltr: usize,
}

impl AddAssign for Letters {
    fn add_assign(&mut self, other: Letters) {
        self.rtl += other.rtl;
        self.ltr += other.ltr;
    }
}

impl Letters {
    fn of(nodes: &[Node]) -> Letters {
        let mut all = Letters::default();
        for n in nodes {
            all += match n {
                Node::Text(t) => {
                    t.chars()
                        .filter(|c| c.is_alphabetic())
                        .fold(Letters::default(), |mut l, c| {
                            *(if is_rtl(c) { &mut l.rtl } else { &mut l.ltr }) += 1;
                            l
                        })
                }
                Node::Element(Element::CodeBlock, _) => Letters::default(),
                Node::Element(Element::Table, rows) => match rows.first() {
                    Some(Node::Element(_, headings)) => Letters::of(headings),
                    _ => Letters::default(),
                },
                Node::Element(_, inside) => Letters::of(inside),
                Node::Code(_) | Node::Break | Node::Rule | Node::Task(_) => Letters::default(),
            }
        }
        all
    }

    /// The value of `dir`. `None` when there is no letter: the text around it decides.
    fn dir(self) -> Option<&'static str> {
        match self {
            Letters { rtl: 0, ltr: 0 } => None,
            Letters { rtl, ltr } if rtl > ltr => Some("rtl"),
            _ => Some("ltr"),
        }
    }
}

/// Hebrew, Arabic, and the scripts between and after them that run from right to left too.
const RTL: &str = r"\x{0590}-\x{08FF}\x{FB1D}-\x{FDFF}\x{FE70}-\x{FEFC}";

/// Whether `c` is in [`RTL`].
fn is_rtl(c: char) -> bool {
    matches!(c, '\u{0590}'..='\u{08FF}' | '\u{FB1D}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFC}')
}

/// Text in which each run from right to left is set apart from what stands around it. A run goes on
/// over the spaces and hyphens between its words.
struct Apart<'t>(&'t str);

impl ToHtml for Apart<'_> {
    fn append_html_to(&self, out: &mut Output) {
        static RUN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(&format!("[{RTL}]+(?:[ +-]+[{RTL}]+)*")).expect("a valid pattern")
        });
        let mut done = 0;
        for run in RUN.find_iter(self.0) {
            out.push(&self.0[done..run.start()]);
            out.push(html_lazy! { bdi { (run.as_str()) } });
            done = run.end();
        }
        out.push(&self.0[done..]);
    }
}

impl ToHtml for Node {
    fn append_html_to(&self, out: &mut Output) {
        let (element, inside) = match self {
            Node::Text(t) => return out.push(Apart(t)),
            Node::Code(t) => return out.push(html_lazy! { code dir="ltr" { (Apart(t)) } }),
            Node::Break => return out.push(html_lazy! { br; }),
            Node::Rule => return out.push(html_lazy! { hr; }),
            Node::Task(done) => {
                return out.push(html_lazy! { input type="checkbox" disabled checked[*done]; " " });
            }
            Node::Element(element, inside) => (element, inside),
        };
        let all = html_lazy! { @for n in inside { (n) } };
        let dir = Letters::of(inside).dir();
        match element {
            Element::Paragraph => out.push(html_lazy! { p dir=[dir] { (all) } }),
            // The page's own headings are the first two levels.
            Element::Heading(HeadingLevel::H1) => out.push(html_lazy! { h3 dir=[dir] { (all) } }),
            Element::Heading(HeadingLevel::H2) => out.push(html_lazy! { h4 dir=[dir] { (all) } }),
            Element::Heading(_) => out.push(html_lazy! { h5 dir=[dir] { (all) } }),
            Element::Quote => out.push(html_lazy! { blockquote dir=[dir] { (all) } }),
            Element::List(None) => out.push(html_lazy! { ul dir=[dir] { (all) } }),
            Element::List(Some(1)) => out.push(html_lazy! { ol dir=[dir] { (all) } }),
            Element::List(Some(first)) => {
                out.push(html_lazy! { ol start=(first) dir=[dir] { (all) } });
            }
            Element::Item(Number::Next) => out.push(html_lazy! { li dir=[dir] { (all) } }),
            Element::Item(Number::Other(n)) => {
                out.push(html_lazy! { li value=(n) dir=[dir] { (all) } });
            }
            Element::Item(Number::Typed(n, typed)) => out.push(html_lazy! {
                li.typed value=(n) dir=[dir] { span { (typed) ". " } (all) }
            }),
            Element::Caption => out.push(html_lazy! { p.caption dir=[dir] { (all) } }),
            Element::CodeBlock => out.push(html_lazy! { pre dir="ltr" { code { (all) } } }),
            Element::Table => {
                let dir = Letters::of(std::slice::from_ref(self)).dir();
                // The first row is the headings.
                let (head, rows) = inside.split_at(inside.len().min(1));
                out.push(html_lazy! {
                    div.wide {
                        table dir=[dir] {
                            thead { @for n in head { (n) } }
                            tbody { @for n in rows { (n) } }
                        }
                    }
                });
            }
            Element::Head => out.push(html_lazy! {
                tr { @for n in inside { (Heading(n)) } }
            }),
            Element::Row => out.push(html_lazy! { tr { (all) } }),
            Element::Cell(at) => {
                out.push(html_lazy! { td class=[aligned(*at)] dir=[dir] { (all) } })
            }
            Element::Emphasis => out.push(html_lazy! { em { (all) } }),
            Element::Strong => out.push(html_lazy! { strong { (all) } }),
            Element::Deleted => out.push(html_lazy! { del { (all) } }),
            Element::Link(target) => out.push(Link { target, inside }),
            Element::Image(target) => {
                out.push("Image: ");
                out.push(Link { target, inside });
            }
        }
    }
}

/// A cell of a table's first row.
struct Heading<'n>(&'n Node);

impl ToHtml for Heading<'_> {
    fn append_html_to(&self, out: &mut Output) {
        match self.0 {
            Node::Element(Element::Cell(at), inside) => out.push(html_lazy! {
                th scope="col" class=[aligned(*at)] dir=[Letters::of(inside).dir()] {
                    @for n in inside { (n) }
                }
            }),
            other => out.push(other),
        }
    }
}

/// The class for a column's alignment: the page's policy refuses an inline style.
fn aligned(at: Alignment) -> Option<&'static str> {
    match at {
        Alignment::None | Alignment::Left => None,
        Alignment::Center => Some("center"),
        Alignment::Right => Some("number"),
    }
}

/// A link, or the picture that a message would load. One that leads to another place than the web,
/// as a file's path does, is text with that place beside it.
struct Link<'n> {
    target: &'n Target,
    inside: &'n [Node],
}

impl ToHtml for Link<'_> {
    fn append_html_to(&self, out: &mut Output) {
        let Target { to, title } = self.target;
        let web = ["http://", "https://"].iter().any(|s| {
            to.get(..s.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(s))
        });
        // One that says nothing shows where it leads.
        let is_named = self.inside.iter().any(Node::is_seen)
            && !matches!(self.inside, [Node::Text(t) | Node::Code(t)] if t == to);
        let says = html_lazy! {
            @if is_named { @for n in self.inside { (n) } } @else { (Apart(to)) }
        };
        if web {
            out.push(html_lazy! { a href=(to) target="_blank" rel="noreferrer" { (says) } });
        } else {
            out.push(says);
            if is_named && !to.is_empty() {
                out.push(html_lazy! { " (" code dir="ltr" { (Apart(to)) } ")" });
            }
        }
        if !title.is_empty() {
            out.push(html_lazy! { " “" (Apart(title)) "”" });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The letters and digits of a text.
    fn letters(text: &str) -> String {
        let all = text.chars().filter(|c| c.is_alphanumeric());
        all.flat_map(char::to_lowercase).collect()
    }

    /// The letters and digits of the page's `html`, with what the elements say of the message: where a
    /// link leads, the number of an item, and the `x` of a box.
    fn drawn(html: &str) -> String {
        let plain = |t: &str| {
            let t = t.replace("&lt;", "<").replace("&gt;", ">");
            t.replace("&quot;", "\"")
                .replace("&#13;", "\r")
                .replace("&amp;", "&")
        };
        let piece = Regex::new(r#"<(/?)([a-z0-9]+)([^>]*)>|[^<]+"#).unwrap();
        let value = |all: &str, name: &str| {
            let (_, rest) = all.split_once(&format!(" {name}=\""))?;
            Some(plain(rest.split_once('"')?.0))
        };
        let (mut out, mut lists, mut link) = (String::new(), Vec::new(), None);
        for c in piece.captures_iter(html) {
            let Some(name) = c.get(2) else {
                out.push_str(&plain(&c[0]));
                continue;
            };
            let number = |n: &str| value(&c[3], n).and_then(|n| n.parse::<u64>().ok());
            match (&c[1], name.as_str()) {
                ("", "ol") => lists.push(Some(number("start").unwrap_or(1))),
                ("", "ul") => lists.push(None),
                ("/", "ol" | "ul") => _ = lists.pop(),
                ("", "li") => {
                    if let Some(Some(next)) = lists.last_mut() {
                        let own = number("value").unwrap_or(*next);
                        // Else its text begins with the number.
                        if value(&c[3], "class").is_none() {
                            out.push_str(&format!(" {own} "));
                        }
                        *next = own + 1;
                    }
                }
                ("", "input") if c[3].contains("checked") => out.push('x'),
                ("", "a") => link = value(&c[3], "href").map(|to| (to, out.len())),
                ("/", "a") => {
                    if let Some((to, at)) = link.take()
                        && out[at..] != to
                    {
                        out.push_str(&to);
                    }
                }
                _ => {}
            }
        }
        letters(&out)
    }

    /// Every tag that the page can hold of a message, with every attribute and value.
    const TAGS: &str = concat!(
        r#"</?(?:p|h3|h4|h5|blockquote|ul|ol|li|pre|code|div|table|thead|tbody|tr|th|td|em|strong|del|bdi|a|span)"#,
        r#"(?: dir="(?:ltr|rtl)"| (?:start|value)="[0-9]+"| scope="col"| class="(?:wide|number|center|caption|typed)""#,
        r#"| href="(?i:https?)://[^"<>]*"| target="_blank"| rel="noreferrer")*>"#,
        r#"|<(?:br|hr)>|<input type="checkbox" disabled(?: checked)?>"#
    );

    /// Whatever a message holds, wherever it stands in it, only those tags reach the page.
    #[test]
    fn nothing_of_a_message_reaches_the_page_as_markup() {
        let payloads = [
            "<script>alert(1)</script>",
            "<img src=x onerror=alert(1)>",
            "<p data-on:click=\"alert(1)\" data-init='alert(1)'>",
            "\" onmouseover=\"alert(1)\" data-init=\"alert(1)",
            "' onmouseover='alert(1)",
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "&#106;avascript&colon;alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "https://site.example/\"onclick=\"alert(1)\" x=\"",
            "https://site.example/&quot;&#34;&gt;<b>",
            "//site.example/a.js",
            "</code></pre></article></template></body></html><script>",
            "<!--",
            "-->",
            "<![CDATA[",
            "<?php",
            "<svg><style>",
            "&lt;b&gt;",
            "\r\n<b>\r",
            "\0<b>",
        ];
        let places = [
            "$",
            "a $ b",
            "`$`",
            "```\n$\n```",
            "```$\nx\n```",
            "    $",
            "# $",
            "- $",
            "7. $",
            "- [x] $",
            "> $",
            "*$*",
            "**$**",
            "~~$~~",
            "[a]($)",
            "[a](<$>)",
            "[$](https://a.example)",
            "[a](https://a.example \"$\")",
            "[a](https://a.example/$)",
            "![$]($)",
            "<$>",
            "[a][b]\n\n[b]: $",
            "[a][b]\n\n[b]: <$> '$'",
            "|$|b|\n|:-:|-:|\n|a|$|",
            "<div>\n$\n</div>",
            "<div $>",
            "$\n===",
            "&$;",
            "\\$",
        ];
        let tags = Regex::new(TAGS).unwrap();
        for (place, payload) in places.iter().flat_map(|p| payloads.map(|x| (p, x))) {
            let text = place.replace('$', payload);
            for html in [html(&text), typed(&text)].map(Html::into_string) {
                let rest = tags.replace_all(&html, "");
                let raw = rest.find(['<', '>', '"']);
                assert_eq!(raw, None, "{text:?} became {html}");
            }
        }
        let deep = html(&format!("{} a", ">".repeat(100_000))).into_string();
        assert_eq!(deep.matches("<blockquote").count(), DEPTH);
    }

    #[test]
    fn a_message_keeps_what_the_user_typed() {
        let text = "> Is it cold?\nIt is.\nAnd dry.\n\n```\n> x\ny\n```";
        assert_eq!(
            typed(text).into_string(),
            "<blockquote dir=\"ltr\"><p dir=\"ltr\">Is it cold?</p></blockquote>\
             <p dir=\"ltr\">It is.<br>And dry.</p>\
             <pre dir=\"ltr\"><code>&gt; x\ny\n</code></pre>"
        );
        assert_eq!(
            html("See [the kiln](src/kiln.rs:7).\n<b>Hot</b>").into_string(),
            "<p dir=\"ltr\">See the kiln (<code dir=\"ltr\">src/kiln.rs:7</code>).\n\
             &lt;b&gt;Hot&lt;/b&gt;</p>"
        );
    }

    /// The words are those of `tests/app.rs`: "project" and, twice, "a project".
    #[test]
    fn text_runs_the_way_of_most_of_its_letters() {
        assert_eq!(
            html("مشروع is 15 (مشروع), `مشروع`").into_string(),
            "<p dir=\"rtl\"><bdi>مشروع</bdi> is 15 (<bdi>مشروع</bdi>), \
             <code dir=\"ltr\"><bdi>مشروع</bdi></code></p>"
        );
        assert_eq!(
            html("مشروع is the word.\n\n- مشروع مشروع\n- `long code`").into_string(),
            "<p dir=\"ltr\"><bdi>مشروع</bdi> is the word.</p>\
             <ul dir=\"rtl\"><li dir=\"rtl\"><bdi>مشروع مشروع</bdi></li>\
             <li><code dir=\"ltr\">long code</code></li></ul>"
        );
        assert_eq!(
            html("|مشروع|\n|-:|\n|A long English cell|").into_string(),
            "<div class=\"wide\"><table dir=\"rtl\"><thead><tr>\
             <th scope=\"col\" class=\"number\" dir=\"rtl\"><bdi>مشروع</bdi></th></tr></thead>\
             <tbody><tr><td class=\"number\" dir=\"ltr\">A long English cell</td></tr></tbody>\
             </table></div>"
        );
    }

    /// What Markdown would take out of a message, or change, is on the page as it was typed.
    #[test]
    fn every_letter_and_digit_of_a_message_is_drawn() {
        // In more quotes than the page draws.
        let deep = |text: &str| {
            let quotes = ">".repeat(DEPTH - 2);
            let lines = text.lines().map(|l| format!("{quotes} {l}\n"));
            lines.collect::<String>()
        };
        let cases = [
            "[todo]: buy-bread",
            "[note]: https://e.example/kept \"and this\"",
            "[a]: one\n[a]: two\n\nSee [the kiln][a] and [a].",
            "> [a]: one\n\n- [b]: two\n\n```\n[c]: three\n```\n\n`[d]: four`",
            "[a\nb]: one",
            "|a|b|\n|-|-|\n|1|2|3|4|\n|5|\n|6|7|`8`|",
            "> |a|\n> |-|\n> |1|2|\n\nAfter.",
            "2. two\n3. three\n5. five\n5. five again\n   1. one\n   3. three\n9. nine",
            "7) seven\n9) nine",
            "[the kiln](https://kiln.example/a \"is hot\") and [](https://empty.example)",
            "[the kiln](src/kiln.rs:7 \"is hot\"), [](src/oven.rs), ![](oven.png)",
            "```rust title=kiln.rs\nfn main() {}\n```",
            "```rust\nfn main() {}\n```\n\n```12:15:src/kiln.rs\nx\n```",
            "01. one\n02. two\n3. three\n007. seven",
            ">\t1. one\n>\t2. two",
            ">\t11. eleven\n>\t13. thirteen\n\n-\t07. seven",
            "- [x] | a |\n  |---|\n  | b |\n- [ ] | c |\n  |---|",
            &deep("- [x] done\n\n- [ ] not done\n\n- [x] | a |\n  |---|"),
            "[the kiln](https://kiln.example) is [k]: hot\n[k]: one\n\n<i>\n[k]: two\n</i>",
            &format!("First.\n\n{}", deep("|a|b|\n|-|-|\n|1|2|3|\n|4|5|6|")),
            &deep("7. [the kiln](https://kiln.example \"hot\")\n9. ```rust\n   x\n   ```"),
            "```js x``` first\n> Is it cold?\nIt is.",
            "- [x] done\n- [ ] not done",
            "<!-- hidden -->\n\n<details><summary>Kiln</summary>hot</details>",
            "# ",
            "\\",
        ];
        for text in cases {
            for html in [html(text), typed(text)].map(Html::into_string) {
                let html = html.replace("Image: ", "");
                assert_eq!(drawn(&html), letters(text), "{text:?} became {html}");
                assert_ne!(html, "", "{text:?}");
            }
        }
        assert_eq!(
            typed("```js x``` first\n> Is it cold?\nIt is.").into_string(),
            "<p dir=\"ltr\"><code dir=\"ltr\">js x</code> first</p>\
             <blockquote dir=\"ltr\"><p dir=\"ltr\">Is it cold?</p></blockquote>\
             <p dir=\"ltr\">It is.</p>"
        );
    }
}
