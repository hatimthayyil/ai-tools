//! The index against its specification, `spec/index.qnt`: each property of it as a test of its
//! name, on many stores made at random. A test knows a store by how it was made, and works out
//! what must be true from that in the plainest way, by going through every piece.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

use ai_tools::{
    index::{Answer, Entry, Index, Listing, MINIMUM, Note, Reading, Said, score},
    thread::Id,
    tree::Coord,
};
use regex::{Regex, RegexBuilder};

/// The words that the made notes are of, those of one family beside each other.
const FAMILIES: &[&[&str]] = &[
    &["api", "apis"],
    &["cost", "costs", "costly"],
    &["don't"],
    &["emerge", "merge", "merged", "merges"],
    &["kiln", "kilns"],
    &["lid", "pan-lid"],
    &["licence", "license", "licensed", "licensing"],
    &["stop", "stopped", "stops"],
    &["v2"],
    &["كتاب", "كتابان"],
    &["quay"],
    &["ravel", "unravel"],
    &["sock", "socks"],
    &["tin"],
    &["urn", "urns"],
    &["vat"],
    &["wick"],
    &["yarn", "yarns"],
    &["zinc"],
    &["lid.rs", "lid.rst"],
];

/// Strings of the notes that are no words, among them ids.
const NO_WORDS: &[&str] = &["0", "2026", "12.3", "8+4", "0f92569b1", "20ms"];

/// What stands between two strings of a note. None of them is part of a word.
const BETWEEN: &[&str] = &[" ", ", ", "\n", " (", ") ", "/", ". ", "**", "\u{a0}"];

struct Random(u64);

impl Random {
    /// A number below `n`.
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1);
        (self.0 >> 33) as usize % n
    }

    fn one<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len())]
    }
}

/// A store, as it was made.
struct Made {
    notes: Vec<MadeNote>,
    /// The key of each word, which the words that count as its forms share.
    keys: BTreeMap<&'static str, String>,
}

struct MadeNote {
    text: String,
    /// The strings of each of its pieces, and the piece as it is written.
    pieces: Vec<(BTreeSet<&'static str>, String)>,
}

/// What is asked: a text, or the notes that an id names, the first and how many.
#[derive(Clone, Debug)]
enum Asked {
    Text(String),
    Id(usize, usize),
}

/// A question to a made store, what the index answered, and what the question makes of the store.
struct Case {
    made: Made,
    asked: Asked,
    limit: usize,
    answer: Answer,
    /// Every piece: its note, and the words in it.
    pieces: Vec<(usize, BTreeSet<&'static str>)>,
    /// The words of the text asked about.
    typed: BTreeSet<&'static str>,
    /// The key of the word asked about, when it is one.
    word: Option<String>,
    /// The pieces of the part, by number.
    part: BTreeSet<usize>,
}

fn alphabet() -> Vec<&'static str> {
    let mut a = FAMILIES.concat();
    a.sort();
    a
}

/// A store of up to 120 notes, or few. Its notes are of topics, so that some words come together.
/// Its forms are joined by family, or not at all, or by chance: words that have nothing to do with
/// each other, and a form with only some of the others.
fn made(r: &mut Random) -> Made {
    let words = alphabet();
    let how = r.below(3);
    let keys = words
        .iter()
        .map(|&w| {
            let family = FAMILIES.iter().position(|f| f.contains(&w)).unwrap();
            let key = match how {
                0 => format!("family {family}"),
                1 => w.to_string(),
                _ => r.below(40).to_string(),
            };
            (w, key)
        })
        .collect();
    let topics: Vec<Vec<&'static str>> = (0..4)
        .map(|_| (0..3).flat_map(|_| r.one(FAMILIES)).copied().collect())
        .collect();
    let most = r.one(&[1, 4, 40, 120, 120, 120]);
    let long = r.one(&[1, 1, 4, 12]);
    let full = r.one(&[2, 8, 12, 16]);
    let many = most - r.below(most / 2 + 2).min(most);
    // In some stores the topics come one after another.
    let in_turn = r.below(2) == 0;
    let notes = (0..many)
        .map(|n| {
            // Some notes are of a topic of their own.
            let own = [r.one(&words), r.one(&words), r.one(&words)];
            let topic = match r.below(8) {
                0 => &own[..],
                _ if in_turn => &topics[n * topics.len() / many],
                _ => &topics[r.below(topics.len())],
            };
            let pieces: Vec<_> = (0..if long > 1 { r.below(long) } else { 1 })
                .map(|_| {
                    let mut strings = BTreeSet::new();
                    let mut text = String::new();
                    for _ in 0..r.below(full) {
                        let s = match r.below(20) {
                            0 => r.one(NO_WORDS),
                            1 => r.one(&words),
                            _ => r.one(topic),
                        };
                        strings.insert(s);
                        text += &match r.below(5) {
                            0 => s.to_uppercase(),
                            _ => s.to_string(),
                        };
                        text += r.one(BETWEEN);
                    }
                    (strings, text)
                })
                .collect();
            // Some notes hold text that is not counted.
            let rest = if r.below(4) == 0 { r.one(&words) } else { "" };
            let text = pieces.iter().map(|(_, t)| t.as_str()).collect::<Vec<_>>();
            MadeNote {
                text: format!("{}\n{rest}", text.join("\n")),
                pieces,
            }
        })
        .collect();
    Made { notes, keys }
}

impl Made {
    fn index(&self) -> Index<'_> {
        let notes = (self.notes.iter())
            .map(|n| Note {
                text: &n.text,
                pieces: n.pieces.iter().map(|(_, t)| t.as_str().into()).collect(),
            })
            .collect();
        Index::joined(notes, |_| Box::new(|w| self.keys[w].clone()))
    }

    fn answer(&self, asked: &Asked, limit: usize) -> Answer {
        match asked {
            Asked::Text(t) => self.index().word(t, limit),
            Asked::Id(first, n) => self.index().span(*first, *n, limit),
        }
    }

    /// Whether `grep -i` for `form` finds note `n`.
    fn grep_finds(&self, n: usize, form: &str) -> bool {
        GREPS[form].is_match(&self.notes[n].text)
    }
}

/// What `grep -i` for each word of [`FAMILIES`] matches.
static GREPS: LazyLock<BTreeMap<&str, Regex>> = LazyLock::new(|| {
    let grep = |w: &str| {
        RegexBuilder::new(&regex::escape(w))
            .case_insensitive(true)
            .build()
            .unwrap()
    };
    alphabet().into_iter().map(|w| (w, grep(w))).collect()
});

impl Case {
    fn new(made: Made, r: &mut Random) -> Case {
        let words = alphabet();
        let pieces: Vec<(usize, BTreeSet<&str>)> = (made.notes.iter().enumerate())
            .flat_map(|(n, note)| note.pieces.iter().map(move |(strings, _)| (n, strings)))
            .map(|(n, s)| (n, s.iter().copied().filter(|s| words.contains(s)).collect()))
            .collect();
        let id = r.below(3) == 0;
        // Mostly a word that the notes use, so that there is something to say of it.
        let used: Vec<&str> = pieces.iter().flat_map(|(_, ws)| ws).copied().collect();
        let ask = if used.is_empty() || r.below(6) == 0 {
            &words
        } else {
            &used
        };
        let how_many = match id {
            true => 0,
            false => r.one(&[1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 2]),
        };
        let typed: BTreeSet<&str> = (0..how_many).map(|_| r.one(ask)).collect();
        let limit = r.one(&[1, 2, 5, 30]);
        let asked = if id {
            let n = made.notes.len();
            let first = r.below(n + 1);
            let most = match r.below(8) {
                0 => n + 2,
                1 => 1,
                _ => (n - first).max(1),
            };
            Asked::Id(if r.below(20) == 0 { 0 } else { first }, r.below(most + 1))
        } else {
            let mut asked: Vec<&str> = typed.iter().copied().collect();
            if r.below(8) == 0 {
                asked.push(r.one(NO_WORDS));
            }
            Asked::Text(asked.join(" "))
        };
        let answer = made.answer(&asked, limit);
        let word = match typed.len() {
            1 => typed.first().map(|w| made.keys[w].clone()),
            _ => None,
        };
        let mut case = Case {
            made,
            asked,
            limit,
            answer,
            pieces,
            typed,
            word,
            part: BTreeSet::new(),
        };
        case.part = match &case.word {
            Some(k) => case.holding(k),
            None => (0..case.pieces.len())
                .filter(|&p| match case.asked {
                    Asked::Id(first, n) => (first..first + n).contains(&case.pieces[p].0),
                    Asked::Text(_) => false,
                })
                .collect(),
        };
        case
    }

    /// The pieces that hold the word of key `k`, in any form.
    fn holding(&self, k: &str) -> BTreeSet<usize> {
        let forms: Vec<&str> = (self.made.keys.iter())
            .filter(|(_, key)| *key == k)
            .map(|(w, _)| *w)
            .collect();
        (0..self.pieces.len())
            .filter(|&p| forms.iter().any(|w| self.pieces[p].1.contains(w)))
            .collect()
    }

    /// The pieces of the part that hold the word of key `k`.
    fn sharing(&self, k: &str) -> BTreeSet<usize> {
        self.part.intersection(&self.holding(k)).copied().collect()
    }

    fn notes_of(&self, pieces: &BTreeSet<usize>) -> BTreeSet<usize> {
        pieces.iter().map(|&p| self.pieces[p].0).collect()
    }

    fn key(&self, e: &Entry) -> &str {
        &self.made.keys[e.forms[0].as_str()]
    }

    /// The words of the part but the one asked about, by key.
    fn others(&self) -> BTreeSet<&str> {
        (self.part.iter())
            .flat_map(|&p| &self.pieces[p].1)
            .map(|w| self.made.keys[w].as_str())
            .filter(|k| self.word.as_deref() != Some(*k))
            .collect()
    }

    /// The log-likelihood ratio of the word of key `k` and the part, as the sum over the four
    /// kinds of pieces of how many there are times the logarithm of that over how many chance
    /// would have.
    fn ratio(&self, k: &str) -> f64 {
        let holding = self.holding(k);
        let shared = holding.intersection(&self.part).count();
        let n = self.pieces.len();
        let (part, all) = (self.part.len(), holding.len());
        let term = |pieces: usize, of: usize, by: usize| match pieces {
            0 => 0.0,
            _ => 2.0 * pieces as f64 * (pieces as f64 / (of as f64 * by as f64 / n as f64)).ln(),
        };
        term(shared, part, all)
            + term(part - shared, part, n - all)
            + term(all - shared, n - part, all)
            + term(n - part - (all - shared), n - part, n - all)
    }

    fn above_chance(&self, k: &str) -> bool {
        self.sharing(k).len() * self.pieces.len() > self.holding(k).len() * self.part.len()
    }

    /// Whether what was asked is an id, of notes that there are.
    fn span_is_there(&self) -> bool {
        matches!(self.asked, Asked::Id(first, n) if n > 0 && first + n <= self.made.notes.len())
    }

    /// The words that belong on the list, by key.
    fn strong(&self) -> BTreeSet<&str> {
        let mut strong = self.others();
        strong.retain(|k| {
            self.above_chance(k)
                && self.ratio(k) >= 15.0
                && (self.word.is_none() || self.notes_of(&self.sharing(k)).len() >= 2)
        });
        strong
    }

    fn list(&self) -> Option<&Listing> {
        match &self.answer.said {
            Said::Words(l) => Some(l),
            _ => None,
        }
    }

    /// Every two entries of the list, the one listed first given first.
    fn pairs(&self) -> Vec<(&Entry, &Entry)> {
        let shown = self.list().map_or(&[][..], |l| &l.shown);
        (shown.iter().enumerate())
            .flat_map(|(i, a)| shown[i + 1..].iter().map(move |b| (a, b)))
            .collect()
    }
}

/// Whether two ratios are one but for rounding.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// Calls `f` with each of many questions to many stores.
fn each_case(mut f: impl FnMut(&Case)) {
    let mut r = Random(11);
    for _ in 0..800 {
        let made = made(&mut r);
        f(&Case::new(made, &mut r));
    }
}

/// Calls `f` with each question that is answered with a list, and the list.
fn each_list(mut f: impl FnMut(&Case, &Listing)) {
    let mut lists = 0;
    each_case(|c| {
        if let Some(l) = c.list() {
            f(c, l);
            lists += 1;
        }
    });
    assert!(lists > 300, "only {lists} lists");
}

/// Calls `f` with each entry of each list.
fn each_entry(mut f: impl FnMut(&Case, &Listing, &Entry)) {
    let mut entries = 0;
    each_list(|c, l| {
        for e in &l.shown {
            f(c, l, e);
            entries += 1;
        }
    });
    assert!(entries > 300, "only {entries} entries");
}

// ----- What a list says is true -----

#[test]
fn counts_match_the_notes() {
    each_entry(|c, _, e| {
        let k = c.key(e);
        assert_eq!(e.shared, c.sharing(k).len());
        assert_eq!(e.in_all, c.holding(k).len());
        assert_eq!(e.in_notes, c.notes_of(&c.sharing(k)).len());
        assert_eq!(e.in_all_notes, c.notes_of(&c.holding(k)).len());
    });
}

#[test]
fn sizes_match_the_notes() {
    each_list(|c, l| {
        assert_eq!(l.of_part, c.part.len());
        assert_eq!(l.part_notes, c.notes_of(&c.part).len());
    });
    each_case(|c| {
        let counted = c.made.notes.iter().filter(|n| !n.pieces.is_empty());
        assert_eq!(c.answer.of_store, c.pieces.len());
        assert_eq!(c.answer.store_notes, counted.count());
    });
}

#[test]
fn numbers_of_notes_fit_the_others() {
    each_case(|c| assert!(c.answer.store_notes <= c.answer.of_store));
    each_list(|c, l| assert!(l.part_notes <= c.answer.store_notes && l.part_notes <= l.of_part));
    each_entry(|c, l, e| {
        assert!(1 <= e.in_notes && e.in_notes <= e.in_all_notes);
        assert!(e.in_notes <= l.part_notes && e.in_all_notes <= c.answer.store_notes);
        assert!(e.in_notes <= e.shared && e.in_all_notes <= e.in_all);
    });
}

#[test]
fn asked_word_is_not_listed() {
    each_entry(|c, _, e| {
        for f in &e.forms {
            assert_ne!(Some(&c.made.keys[f.as_str()]), c.word.as_ref());
        }
    });
}

#[test]
fn no_word_is_listed_twice() {
    each_list(|c, _| {
        for (a, b) in c.pairs() {
            assert_ne!(c.key(a), c.key(b));
        }
    });
}

#[test]
fn every_listed_word_is_above_chance() {
    each_entry(|c, l, e| {
        assert!(e.shared * c.answer.of_store > e.in_all * l.of_part);
    });
}

#[test]
fn every_listed_word_reaches_the_minimum() {
    each_entry(|c, l, e| {
        assert!(c.ratio(c.key(e)) >= 15.0);
        assert!(score(e.shared, l.of_part, e.in_all, c.answer.of_store) >= MINIMUM);
    });
}

#[test]
fn no_link_rests_on_one_note() {
    each_entry(|c, _, e| assert!(c.word.is_none() || e.in_notes >= 2));
}

// ----- The order, and what is left out -----

#[test]
fn rarer_and_more_shared_come_first() {
    each_list(|c, _| {
        for (a, b) in c.pairs() {
            if a.in_all == b.in_all {
                assert!(a.shared >= b.shared);
            }
            if a.shared == b.shared {
                assert!(a.in_all <= b.in_all || same(c.ratio(c.key(a)), c.ratio(c.key(b))));
            }
        }
    });
}

#[test]
fn only_one_order_is_possible() {
    each_list(|c, _| {
        for (a, b) in c.pairs() {
            let (x, y) = (c.ratio(c.key(a)), c.ratio(c.key(b)));
            let equal = same(x, y);
            assert!(
                !equal && x > y
                    || equal && a.shared > b.shared
                    || equal && a.shared == b.shared && a.forms[0] < b.forms[0]
            );
        }
    });
}

#[test]
fn every_other_word_is_accounted_for() {
    each_list(|c, l| {
        assert_eq!(l.shown.len() + l.more, c.strong().len());
        assert_eq!(l.shown.len() + l.more + l.weak, c.others().len());
    });
}

#[test]
fn list_is_cut_only_at_the_limit() {
    each_list(|c, l| {
        assert!(l.shown.len() <= c.limit);
        assert!(l.more == 0 || l.shown.len() == c.limit);
    });
}

#[test]
fn words_cut_are_no_stronger() {
    each_list(|c, l| {
        for k in c.strong() {
            let listed = l.shown.iter().any(|e| c.key(e) == k);
            for e in &l.shown {
                let (cut, shown) = (c.ratio(k), c.ratio(c.key(e)));
                assert!(listed || cut < shown || same(cut, shown));
            }
        }
    });
}

// ----- The forms of a word -----

#[test]
fn every_form_gives_the_same_answer() {
    let mut unused = 0;
    each_case(|c| {
        let Some(k) = &c.word else {
            return;
        };
        let index = c.made.index();
        for (w, _) in c.made.keys.iter().filter(|(_, key)| *key == k) {
            assert_eq!(index.word(w, c.limit), c.answer, "{w}");
            let written = c.pieces.iter().any(|(_, ws)| ws.contains(w));
            unused += usize::from(!written && c.list().is_some());
        }
    });
    assert!(unused > 20, "only {unused} forms that no note uses");
}

#[test]
fn answer_says_how_it_read_the_argument() {
    each_case(|c| match &c.answer.read {
        Reading::Word(forms) => {
            let k = c.word.as_ref().unwrap();
            let written: BTreeSet<&str> = (c.pieces.iter())
                .flat_map(|(_, ws)| ws.iter().copied())
                .filter(|w| c.made.keys[w] == *k)
                .collect();
            assert_eq!(forms.len(), written.len());
            assert!(forms.iter().all(|f| written.contains(f.as_str())));
        }
        Reading::Span(notes) => {
            assert!(matches!(c.asked, Asked::Id(first, n) if *notes == (first..first + n)));
        }
        Reading::Neither => {
            assert!(matches!(c.asked, Asked::Text(_)) && c.typed.len() != 1);
        }
    });
}

// ----- What a listed word promises to whoever searches for it -----

#[test]
fn grep_for_the_forms_shown_finds_every_note_counted() {
    each_entry(|c, _, e| {
        for n in c.notes_of(&c.sharing(c.key(e))) {
            assert!(e.forms.iter().any(|f| c.made.grep_finds(n, f)));
        }
    });
}

#[test]
fn every_form_shown_is_needed() {
    let mut several = 0;
    each_entry(|c, _, e| {
        let notes = c.notes_of(&c.sharing(c.key(e)));
        for (i, f) in e.forms.iter().enumerate() {
            let before = |n: usize| e.forms[..i].iter().any(|g| c.made.grep_finds(n, g));
            assert!((notes.iter()).any(|&n| c.made.grep_finds(n, f) && !before(n)));
        }
        several += usize::from(e.forms.len() > 1);
    });
    assert!(several > 15, "only {several} entries show several forms");
}

#[test]
fn every_form_shown_is_written_there() {
    each_entry(|c, _, e| {
        for f in &e.forms {
            assert_eq!(c.made.keys[f.as_str()], c.key(e));
            assert!((c.part.iter()).any(|&p| c.pieces[p].1.contains(f.as_str())));
        }
    });
}

#[test]
fn every_listed_word_can_be_asked_in_turn() {
    each_list(|c, l| {
        let index = c.made.index();
        for (e, f) in (l.shown.iter()).flat_map(|e| e.forms.iter().map(move |f| (e, f))) {
            assert!(Coord::parse(f).is_none() && Id::parse(f).is_none());
            let answer = index.word(f, c.limit);
            assert_eq!(notes_with_it(&answer), e.in_all_notes);
            match answer.read {
                Reading::Word(forms) => assert!(forms.contains(f)),
                read => panic!("{f} read as {read:?}"),
            }
        }
    });
}

/// How many notes have the word asked about, as the answer to it tells.
fn notes_with_it(a: &Answer) -> usize {
    match &a.said {
        Said::Words(l) => l.part_notes,
        Said::InOneNote(_) => 1,
        Said::WholeStore => a.store_notes,
        _ => 0,
    }
}

#[test]
fn link_shows_from_both_sides() {
    let mut links = 0;
    each_case(|c| {
        let (Some(asked), Some(l)) = (&c.word, c.list()) else {
            return;
        };
        let index = c.made.index();
        for e in &l.shown {
            let Said::Words(back) = index.word(&e.forms[0], usize::MAX).said else {
                panic!("{} has no list", e.forms[0]);
            };
            let back = back.shown.iter().find(|b| c.key(b) == asked).unwrap();
            assert_eq!((back.shared, back.in_notes), (e.shared, e.in_notes));
            links += 1;
        }
    });
    assert!(links > 200, "only {links} links");
}

// ----- When there is no list -----

#[test]
fn every_reason_for_no_list_is_true() {
    each_case(|c| {
        let notes = c.notes_of(&c.part);
        match c.answer.said {
            Said::Words(_) => {}
            Said::NotOneWord(n) => {
                assert!(matches!(c.asked, Asked::Text(_)));
                assert!(n == c.typed.len() && n != 1);
            }
            Said::NoSuchSpan(n) => {
                assert!(matches!(c.asked, Asked::Id(..)) && !c.span_is_there());
                assert_eq!(n, c.made.notes.len());
            }
            Said::NoWordsThere => {
                assert!(c.span_is_there());
                assert!(c.part.iter().all(|&p| c.pieces[p].1.is_empty()));
            }
            Said::NotWritten => assert!(c.word.is_some() && c.part.is_empty()),
            Said::InOneNote(n) => assert!(c.word.is_some() && notes == BTreeSet::from([n])),
            Said::WholeStore => {
                assert!(c.word.is_some() || c.span_is_there());
                assert_eq!(c.part.len(), c.pieces.len());
            }
        }
    });
}

#[test]
fn list_means_there_was_something_to_compare() {
    each_list(|c, _| {
        assert!(c.part.iter().any(|&p| !c.pieces[p].1.is_empty()));
        assert!(c.part.len() < c.pieces.len());
        assert!(c.span_is_there() || c.notes_of(&c.part).len() >= 2);
    });
}

#[test]
fn empty_list_says_whether_any_word_is_there() {
    each_list(|c, l| {
        if l.shown.is_empty() {
            assert_eq!(l.more, 0);
            assert_eq!(l.weak == 0, c.others().is_empty());
        }
    });
}

// ----- The whole answer -----

/// The forms to show of the word of key `k`, as the specification has them: the one that finds
/// most of its notes, then the one that finds most of the rest. Ties go to the form that more
/// pieces use, then to the alphabet.
fn forms_to_show(c: &Case, k: &str) -> Vec<String> {
    let mine = c.sharing(k);
    let mut left = c.notes_of(&mine);
    let mut shown = Vec::new();
    while !left.is_empty() {
        let finds = |w: &str| left.iter().filter(|&&n| c.made.grep_finds(n, w)).count();
        let uses = |w: &str| mine.iter().filter(|&&p| c.pieces[p].1.contains(w)).count();
        let mut best = ("", 0, 0);
        for w in alphabet() {
            if c.made.keys[w] == k && uses(w) > 0 && (finds(w), uses(w)) > (best.1, best.2) {
                best = (w, finds(w), uses(w));
            }
        }
        left.retain(|&n| !c.made.grep_finds(n, best.0));
        shown.push(best.0.to_string());
    }
    shown
}

/// Each entry has the forms that the specification computes, not only forms that will do.
#[test]
fn the_forms_shown_are_those_the_specification_computes() {
    each_entry(|c, _, e| assert_eq!(e.forms, forms_to_show(c, c.key(e))));
}

/// The situations that the specification observes come up, so that the properties speak of
/// something.
#[test]
fn every_situation_comes_up() {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    each_case(|c| {
        let mut see = |what, yes: bool| *seen.entry(what).or_default() += usize::from(yes);
        see(
            "notes hold nothing",
            c.pieces.is_empty() && !c.made.notes.is_empty(),
        );
        match &c.answer.said {
            Said::NotOneWord(n) => see(if *n == 0 { "no word" } else { "two words" }, true),
            Said::NoSuchSpan(n) => see("the span is not there", *n > 0),
            Said::NoWordsThere => see("the span has no words", true),
            Said::NotWritten => see("the word is not written", c.answer.of_store > 0),
            Said::InOneNote(_) => see("one note has the word", c.pieces.len() > 1),
            Said::WholeStore => see("the part is the whole store", true),
            Said::Words(l) => {
                see("a list is cut", l.more > 0);
                see(
                    "a list is ordered by the alphabet",
                    c.pairs().iter().any(|(a, b)| {
                        a.shared == b.shared && same(c.ratio(c.key(a)), c.ratio(c.key(b)))
                    }),
                );
                see(
                    "an entry shows two forms",
                    l.shown.iter().any(|e| e.forms.len() > 1),
                );
                see(
                    "an entry counts two pieces of one note",
                    l.shown.iter().any(|e| e.shared > e.in_notes),
                );
                see(
                    "an entry is in notes outside the part",
                    l.shown.iter().any(|e| e.in_notes < e.in_all_notes),
                );
                let both = |e: &Entry| {
                    let holding = c.notes_of(&c.holding(c.key(e)));
                    c.notes_of(&c.part).intersection(&holding).count()
                };
                see(
                    "a note has both words only in different pieces",
                    c.word.is_some() && l.shown.iter().any(|e| e.in_notes < both(e)),
                );
                see(
                    "a link resting on one note is left out",
                    c.word.is_some()
                        && c.others().iter().any(|k| {
                            c.above_chance(k)
                                && c.ratio(k) >= 15.0
                                && c.notes_of(&c.sharing(k)).len() == 1
                        }),
                );
                see(
                    "a list is empty and links are weak",
                    l.shown.is_empty() && l.weak > 0,
                );
                see(
                    "a list is empty and no other word is there",
                    l.shown.is_empty() && l.weak == 0,
                );
            }
        }
    });
    let rare: Vec<_> = seen.iter().filter(|(_, n)| **n == 0).collect();
    assert!(rare.is_empty(), "never: {rare:?} of {seen:?}");
}
