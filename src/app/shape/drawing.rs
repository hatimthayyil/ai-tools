//! What a page is made of, and what brings one that is open to a later drawing of it.
//!
//! Each part of a page that can change by itself has a mark in its HTML: which part it is, and how it was
//! drawn. A page that asks for its stream names the marks that it has, and the server sends the parts whose
//! marks are others now. So it need not remember what any page shows, and a page that was hidden for an hour
//! is brought on as one is that saw the last change.
//!
//! Up to the first part that is another one than before, a part that is drawn otherwise takes the place of the
//! old. From there on the old parts go and the new ones come. In a thread that goes on there is no such part
//! but the end; after a rewind it is the first item that was taken back.

use std::{
    fmt,
    hash::{DefaultHasher, Hash, Hasher},
    str::FromStr,
};

use ai_core::thread_v1::Id;
use app_core::ThreadId;
use datastar::{consts::ElementPatchMode, prelude::PatchElements};
use maud::{Html, display, html};

/// The most events that bring a page to a later drawing.
pub const EVENTS: usize = 5;

/// A page of a thread that is followed.
pub struct Page {
    pub thread: ThreadId,
    pub title: String,
    /// What stands above the feed.
    pub head: Html,
    /// What the feed has above its turns, which is all of it if it has none.
    pub above: Html,
    pub turns: Vec<Turn>,
    pub end: Html,
}

/// The items of a turn that are on the page.
pub struct Turn {
    pub address: String,
    pub bar: Html,
    pub blocks: Vec<Block>,
}

pub enum Block {
    One(Unit),
    /// Tool calls that stand next to each other.
    Calls(Vec<Unit>),
}

/// An item, or a mark of what was left out.
pub struct Unit {
    /// Its element's.
    pub id: String,
    /// What it is of: a part of the same id is another one if it is of another.
    pub of: Id,
    pub class: &'static str,
    pub says: Html,
}

/// Which part of a page this is, and how it was drawn: sums of the two.
#[derive(Clone, Copy, PartialEq)]
pub struct Mark {
    part: u64,
    drawn: u32,
}

/// The bits of the sum that tells a part, which are enough to tell it from the few hundred others of a page.
const BITS: u32 = 48;

impl Mark {
    fn new(part: impl Hash, drawn: &Html) -> Mark {
        fn sum(of: impl Hash) -> u64 {
            let mut hasher = DefaultHasher::new();
            of.hash(&mut hasher);
            hasher.finish()
        }
        Mark {
            part: sum(part) >> (u64::BITS - BITS),
            drawn: (sum(drawn.clone().into_string()) >> 32) as u32,
        }
    }
}

impl fmt::Display for Mark {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:x}-{:x}", self.part, self.drawn)
    }
}

impl FromStr for Mark {
    type Err = ();

    fn from_str(s: &str) -> Result<Mark, ()> {
        let (part, drawn) = s.split_once('-').ok_or(())?;
        Ok(Mark {
            part: u64::from_str_radix(part, 16).map_err(drop)?,
            drawn: u32::from_str_radix(drawn, 16).map_err(drop)?,
        })
    }
}

/// `html` without carriage returns, which would end a line of the stream in the middle of a text. A browser reads
/// those of a page as line feeds, so they are that here too.
pub fn sent(html: Html) -> String {
    html.into_string().replace("\r\n", "\n").replace('\r', "\n")
}

/// The marks of the parts of a page, in their order.
pub struct Marks(Vec<Mark>);

/// Takes those that a page names. There are three at least: of its head, and of what is above and below its
/// turns.
impl FromStr for Marks {
    type Err = ();

    fn from_str(s: &str) -> Result<Marks, ()> {
        let marks: Vec<Mark> = s.split(' ').map(str::parse).collect::<Result<_, _>>()?;
        match marks.len() {
            3.. => Ok(Marks(marks)),
            _ => Err(()),
        }
    }
}

/// A part of a page, as its HTML.
struct Part {
    kind: Kind,
    mark: Mark,
    html: Html,
}

enum Kind {
    /// The bar of the turn with this address, and with it the turn's element.
    Bar(String),
    One,
    /// A tool call. One that `joins` stands in the same block as the call before it.
    Call {
        joins: bool,
    },
}

impl Part {
    fn is_bar(&self) -> bool {
        matches!(self.kind, Kind::Bar(_))
    }

    fn joins(&self) -> bool {
        matches!(self.kind, Kind::Call { joins: true })
    }
}

/// The blocks of one turn, and its bar if it is among them.
fn blocks(parts: &[Part]) -> Html {
    html! {
        @for run in parts.chunk_by(|_, next| next.joins()) {
            @match run[0].kind {
                Kind::Call { .. } => article.block.tools { @for call in run { (call.html) } },
                Kind::Bar(_) | Kind::One => (run[0].html),
            }
        }
    }
}

/// Whole turns.
fn turns(parts: &[Part]) -> Html {
    html! {
        @for turn in parts.chunk_by(|_, next| !next.is_bar()) {
            @if let Kind::Bar(address) = &turn[0].kind { section id=(address) { (blocks(turn)) } }
        }
    }
}

impl Page {
    fn head(&self) -> (Mark, Html) {
        let mark = Mark::new("head", &self.head);
        (
            mark,
            html! { header.head #head data-mark=(display(mark)) { (self.head) } },
        )
    }

    fn above(&self) -> (Mark, Html) {
        let mark = Mark::new("above", &self.above);
        (
            mark,
            html! { div #above data-mark=(display(mark)) { (self.above) } },
        )
    }

    fn end(&self) -> (Mark, Html) {
        let mark = Mark::new("end", &self.end);
        (
            mark,
            html! { div #end data-mark=(display(mark)) { (self.end) } },
        )
    }

    fn parts(&self) -> Vec<Part> {
        let mut parts = Vec::new();
        for turn in &self.turns {
            let address = &turn.address;
            let mark = Mark::new(("bar", address), &turn.bar);
            let id = format!("turn-{address}");
            parts.push(Part {
                kind: Kind::Bar(address.clone()),
                mark,
                html: html! { h2.turn id=(id) data-mark=(display(mark)) { (turn.bar) } },
            });
            for block in &turn.blocks {
                match block {
                    Block::One(Unit {
                        id,
                        of,
                        class,
                        says,
                    }) => {
                        let mark = Mark::new((address, id, of.0, class), says);
                        parts.push(Part {
                            kind: Kind::One,
                            mark,
                            html: html! {
                                article.block.(class) id=(id) data-mark=(display(mark)) { (says) }
                            },
                        });
                    }
                    Block::Calls(calls) => {
                        for (n, Unit { id, of, says, .. }) in calls.iter().enumerate() {
                            let joins = n > 0;
                            let mark = Mark::new((address, id, of.0, joins), says);
                            parts.push(Part {
                                kind: Kind::Call { joins },
                                mark,
                                html: html! { div.use id=(id) data-mark=(display(mark)) { (says) } },
                            });
                        }
                    }
                }
            }
        }
        parts
    }

    /// The page's head and its feed.
    pub fn html(&self) -> (Html, Html) {
        let feed = html! { (self.above().1) (turns(&self.parts())) (self.end().1) };
        (self.head().1, feed)
    }

    /// The marks of this drawing, and what brings a page that has `before` to it: at most [`EVENTS`].
    pub fn since(&self, Marks(before): &Marks) -> (Marks, Vec<PatchElements>) {
        let (parts, frame) = (self.parts(), [self.head(), self.above(), self.end()]);
        let [head, above, end] = &frame;
        let marks = [head.0, above.0].into_iter();
        let marks = marks.chain(parts.iter().map(|part| part.mark));
        let marks = Marks(marks.chain([end.0]).collect());

        let inner = |marks: &[Mark]| marks[2..marks.len() - 1].to_vec();
        let (had, has) = (inner(before), inner(&marks.0));
        let same = had.iter().zip(&has).take_while(|(a, b)| a.part == b.part);
        let same = same.count();
        let put = |html: Html, at: String, mode| {
            let html = Some(sent(html)).filter(|html| !html.is_empty())?;
            Some(PatchElements::new(html).selector(at).mode(mode))
        };
        let mut events = Vec::new();
        if had.len() > same {
            let gone = had[same..].iter();
            let gone: Vec<String> = gone.map(|mark| format!("[data-mark=\"{mark}\"]")).collect();
            let gone = gone.join(",");
            // With them goes what holds nothing else.
            let empty = format!(".feed :is(section, .tools):not(:has([data-mark]:not({gone})))");
            events.push(PatchElements::new_remove(format!("{gone},{empty}")));
        }
        let new = &parts[same..];
        let (in_run, new) = new.split_at(new.iter().take_while(|part| part.joins()).count());
        let (in_turn, new) = new.split_at(new.iter().take_while(|part| !part.is_bar()).count());
        let last = parts[..same]
            .iter()
            .rev()
            .find_map(|part| match &part.kind {
                Kind::Bar(address) => Some(format!("[id=\"{address}\"]")),
                _ => None,
            });
        if let Some(turn) = last {
            let run = html! { @for call in in_run { (call.html) } };
            let run_at = format!("{turn} > .tools:last-child");
            events.extend(put(run, run_at, ElementPatchMode::Append));
            events.extend(put(blocks(in_turn), turn, ElementPatchMode::Append));
        }
        events.extend(put(turns(new), "#end".into(), ElementPatchMode::Before));
        let kept = parts.iter().zip(&had).take(same);
        let changed = kept.filter(|(part, had)| part.mark != **had);
        let frame = frame
            .iter()
            .zip([before[0], before[1], before[before.len() - 1]]);
        let frame = frame.filter(|((mark, _), had)| mark != had);
        let changed = sent(html! {
            @for (part, _) in changed { (part.html) }
            @for ((_, html), _) in frame { (html) }
        });
        if !changed.is_empty() {
            events.push(PatchElements::new(changed));
        }
        (marks, events)
    }
}
