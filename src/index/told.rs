//! An index's answer as it is printed: a few lines of a name and its value, then a table.

use std::{iter, sync::LazyLock};

use anyhow::{Result, bail};
use regex::Regex;

use crate::{
    index::{
        Answer, Entry, Reading, Said, Suggestions,
        words::{LONGEST, has_long_run, words},
    },
    text::{plural, word},
};

/// How the answers about a store name it and what is in it.
pub struct Names<'a> {
    /// The command of the store, `ai memory`, whose `index`, `grep` and `zoom` the answers name.
    pub ai: &'static str,
    /// The argument that tells the store from others, after a space: ` -t pots`. The memory has none.
    pub pick: String,
    /// The store: `memory`, or `thread pots`.
    pub store: String,
    /// What a note is called: "note", or "message".
    pub note: &'static str,
    /// How a keyword of a word is to it in the notes that its first number counts: "with", when both
    /// are anywhere in the note, or "near".
    pub beside: &'static str,
    /// The turns that the notes are of, when the store has turns.
    pub turns: Option<Turns>,
    /// The id of a note, given its number.
    pub id: &'a dyn Fn(usize) -> String,
    /// Whether the store's `grep -i` finds a string in what the index does not count.
    pub elsewhere: &'a dyn Fn(&str) -> bool,
}

/// How many turns there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turns {
    /// In the whole thread.
    pub store: usize,
    /// In the span, when an id was asked about.
    pub part: Option<usize>,
}

impl Names<'_> {
    /// The line of the command that finds every note with one of `forms`.
    fn search(&self, forms: &[String]) -> String {
        let forms = match forms {
            [w] => format!(" {}", word(w)),
            ws => ws.iter().map(|w| format!(" -e {}", word(w))).collect(),
        };
        format!("search: {} grep{} -i{forms}\n", self.ai, self.pick)
    }

    /// The line of the command that lists all `n` words of the answer to `asked`.
    fn all(&self, asked: &str, n: usize) -> String {
        let asked = word(asked);
        format!("all: {} index {asked}{} -m {n}\n", self.ai, self.pick)
    }

    fn notes(&self, n: usize) -> String {
        plural(n as u64, self.note)
    }
}

/// The index's `answer` to `asked`, as lines. An error when `asked` is neither one
/// word nor notes that there are.
pub fn told(answer: &Answer, asked: &str, names: &Names) -> Result<String> {
    let note = names.note;
    match answer.said {
        Said::NotOneWord(0) => bail!(
            "'{asked}' {}. Search for it: {} grep{} -F {}{}",
            match has_long_run(asked) {
                true => format!("is not one word: a word has at most {LONGEST} letters"),
                false => "holds no word: numbers, hashes and dates are not counted".into(),
            },
            names.ai,
            names.pick,
            if asked.starts_with('-') { "-- " } else { "" },
            word(asked)
        ),
        Said::NotOneWord(n) => bail!("'{asked}' holds {n} words. Ask for one at a time."),
        Said::NoSuchSpan(n) => {
            let are = if n == 1 { "is" } else { "are" };
            bail!("No {note}s {asked}: there {are} {}.", names.notes(n))
        }
        _ => {}
    }
    // The word as the index reads it, which a command can name bare, or the id as typed.
    let (asked, first) = match answer.read {
        Reading::Word(_) => (words(asked).join(" "), names.beside),
        _ => (asked.into(), "in"),
    };
    let body = match &answer.said {
        Said::NotWritten(near) => suggestions(near, &asked, names),
        Said::Words(l) if l.shown.is_empty() => match l.weak {
            0 => "keywords: 0 (no other words)\n".into(),
            n => format!(
                "keywords: 0 ({}, too weak)\n",
                plural(n as u64, "other word")
            ),
        },
        Said::Words(l) => {
            let numbers = |e: &Entry| vec![e.in_notes, e.in_all_notes];
            let list = List {
                of: "keywords",
                order: "strongest first",
                more: l.more,
                titles: vec![format!("{first}-{asked}"), format!("{note}s")],
                rows: (l.shown.iter())
                    .map(|e| (numbers(e), e.forms.join(", ")))
                    .collect(),
            };
            list.told(&asked, names, &names.search(&l.shown[0].forms))
        }
        Said::InOneNote(n) => format!(
            "keywords: not computed (1 {note} only)\nopen: {} zoom{} {}\n",
            names.ai,
            names.pick,
            (names.id)(*n)
        ),
        Said::WholeStore => format!("keywords: not computed (this is every {note})\n"),
        _ => "keywords: not computed (no words)\n".into(),
    };
    Ok(format!("{}{body}", head(answer, &asked, names)))
}

/// The line of the store and its size, and that of what was `asked`.
fn head(answer: &Answer, asked: &str, names: &Names) -> String {
    let sized = |turns: Option<usize>, notes: Option<usize>| {
        let turns = turns.map(|n| plural(n as u64, "turn"));
        let sizes: Vec<String> = turns
            .into_iter()
            .chain(notes.map(|n| names.notes(n)))
            .collect();
        sizes.join(", ")
    };
    let notes = match (&answer.said, &answer.read) {
        (Said::Words(l), _) => Some(l.part_notes),
        (Said::InOneNote(_), _) => Some(1),
        (Said::NotWritten(_), _) => Some(0),
        (Said::WholeStore, _) => Some(answer.store_notes),
        // In a thread, the notes of an id include tool calls, which are not counted.
        (_, Reading::Span(notes)) if names.turns.is_none() => Some(notes.len()),
        _ => None,
    };
    let forms = match (&answer.said, &answer.read) {
        (Said::NotWritten(_), _) => " as a word".into(),
        (_, Reading::Word(forms)) if *forms != [asked] => format!(" ({})", forms.join(", ")),
        _ => String::new(),
    };
    format!(
        "{}: {}\n{asked}: {}{forms}\n",
        names.store,
        sized(names.turns.map(|t| t.store), Some(answer.store_notes)),
        sized(names.turns.and_then(|t| t.part), notes)
    )
}

/// The words `near` what was `typed`, and the search for that, if it finds any.
fn suggestions(near: &Suggestions, typed: &str, names: &Names) -> String {
    let search = match near.found || (names.elsewhere)(typed) {
        true => names.search(&[typed.into()]),
        false => String::new(),
    };
    if near.suggested.is_empty() {
        return format!("suggestions: 0\n{search}");
    }
    let list = List {
        of: "suggestions",
        order: "nearest first",
        more: near.more,
        titles: vec![format!("{}s", names.note)],
        rows: (near.suggested.iter())
            .map(|s| (vec![s.in_notes], s.form.clone()))
            .collect(),
    };
    list.told(typed, names, &search)
}

/// Words with their numbers, under a heading.
struct List {
    /// What the words are called.
    of: &'static str,
    order: &'static str,
    /// How many more there are than rows.
    more: usize,
    /// The names of the numbers.
    titles: Vec<String>,
    /// The numbers of each word, and its forms.
    rows: Vec<(Vec<usize>, String)>,
}

impl List {
    /// The list as an answer to `asked`, with the command that lists all when it is cut, and the
    /// line `search` after it.
    fn told(self, asked: &str, names: &Names, search: &str) -> String {
        let (shown, all) = (self.rows.len(), self.rows.len() + self.more);
        let (count, whole) = match self.more {
            0 => (shown.to_string(), String::new()),
            _ => (format!("{shown} of {all}"), names.all(asked, all)),
        };
        let mut out = format!("\n{}: {count}, {}\n", self.of, self.order);
        out += &table(self.titles, self.rows);
        match format!("{whole}{search}") {
            foot if foot.is_empty() => out,
            foot => format!("{out}\n{foot}"),
        }
    }
}

/// Each row's numbers in columns under `titles`, then its word.
fn table(titles: Vec<String>, rows: Vec<(Vec<usize>, String)>) -> String {
    let rows: Vec<(Vec<String>, String)> = iter::once((titles, "word".into()))
        .chain((rows.into_iter()).map(|(ns, w)| (ns.iter().map(usize::to_string).collect(), w)))
        .collect();
    let mut out = String::new();
    for (row, word) in &rows {
        for (c, n) in row.iter().enumerate() {
            let widest = rows.iter().map(|(r, _)| width(&r[c])).max().unwrap_or(0);
            out += &format!("{}{n}  ", " ".repeat(widest - width(n)));
        }
        out += &format!("{word}\n");
    }
    out
}

/// How many columns of a terminal `s` takes. A mark, such as an Arabic vowel sign, is on the letter
/// before it.
fn width(s: &str) -> usize {
    static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{M}").expect("a regex"));
    s.chars().count() - MARK.find_iter(s).count()
}
