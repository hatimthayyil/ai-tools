//! Which words are linked to part of a store, and how strongly: `spec/index.qnt` says what an
//! answer must be.

use std::{
    borrow::Cow,
    cmp::Reverse,
    collections::{HashMap, HashSet},
    ops::Range,
};

use crate::index::{
    forms::{Forms, Used},
    near::{Near, near},
    words::{each_word, has_long_run, lowered, words},
};

/// The least a word scores to be listed, as [`score`] gives it: a log-likelihood ratio of 15.
pub const MINIMUM: u64 = 15 * SCALE;

/// How many units of a [`score`] a log-likelihood ratio of 1 is.
const SCALE: u64 = 1_000_000;

/// The fewest notes that a link between two words rests on, and a word that sets a span apart.
const LINK: usize = 2;
const APART: usize = 1;

/// A note as the index reads it.
#[derive(Clone, Debug)]
pub struct Note<'a> {
    /// Its whole text, as grep searches it.
    pub text: &'a str,
    /// What is counted of it: the lengths of text it is cut into, none when it is not counted.
    pub pieces: Vec<Cow<'a, str>>,
}

/// How the index read what was asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    /// As a word, whose forms the store has are these, the one in the most pieces first.
    Word(Vec<String>),
    /// As an id, of these notes.
    Span(Range<usize>),
    /// As neither a word nor an id.
    Neither,
}

/// What the index says to a question, and what it says that about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub read: Reading,
    /// How many pieces the store has, and how many notes they are of.
    pub of_store: usize,
    pub store_notes: usize,
    pub said: Said,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Words(Listing),
    /// What was asked holds this many words, not one. A run too long for a word makes it none.
    NotOneWord(usize),
    /// The store has this many notes, and those asked about are none, or go past them.
    NoSuchSpan(usize),
    /// The notes asked about have no words to count.
    NoWordsThere,
    /// No note that is counted has the word in any form. These words are near it.
    NotWritten(Suggestions),
    /// Only this note has the word.
    InOneNote(usize),
    /// The part is the whole store, so nothing in it is above chance.
    WholeStore,
}

/// The words that are more common in part of a store than in the whole of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    /// How many pieces the part has, and how many notes they are of.
    pub of_part: usize,
    pub part_notes: usize,
    /// The words, the most strongly linked first.
    pub shown: Vec<Entry>,
    /// How many more are linked strongly enough, cut from the end of the list.
    pub more: usize,
    /// How many other words of the part are not linked strongly enough.
    pub weak: usize,
}

/// A word of a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The forms that find, with `grep -i`, every note the entry counts, each one that those
    /// before it do not.
    pub forms: Vec<String>,
    /// How many pieces of the part hold it, and how many of the store.
    pub shared: usize,
    pub in_all: usize,
    /// How many notes those pieces are of: of the part, and of the store.
    pub in_notes: usize,
    pub in_all_notes: usize,
}

/// The words of a store that are near one it does not hold: close in spelling, or containing it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestions {
    /// The nearest first.
    pub suggested: Vec<Suggestion>,
    /// How many more are near it, cut from the end.
    pub more: usize,
    /// Whether `grep -i` finds what was typed in a note that is counted, though maybe in a string
    /// that is no word.
    pub found: bool,
}

/// A word near what was typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// Its form nearest to what was typed.
    pub form: String,
    /// How many notes hold it, in any form.
    pub in_notes: usize,
}

/// What joins the forms of a word: each word to a key that they share.
type Join<'a> = Box<dyn Fn(&str) -> String + 'a>;

/// How a link is scored, and how strong one is that is listed: values that the specification leaves
/// open.
pub struct Measures<'a> {
    /// How strongly a word is linked to the part, from what [`score`] is given.
    pub score: Box<dyn Fn(usize, usize, usize, usize) -> u64 + 'a>,
    /// The least that a listed word scores.
    pub minimum: u64,
}

impl Default for Measures<'_> {
    fn default() -> Self {
        Measures {
            score: Box::new(score),
            minimum: MINIMUM,
        }
    }
}

/// The words of a store, counted by piece. Words and keys are numbered.
pub struct Index<'a> {
    notes: Vec<Note<'a>>,
    pieces: Vec<Piece>,
    words: Vec<String>,
    /// The key of each word.
    key_of: Vec<usize>,
    keys: HashMap<String, usize>,
    /// How many pieces hold each key, and how many notes these are of.
    in_all: Vec<usize>,
    in_all_notes: Vec<usize>,
    join: Join<'a>,
    by: Measures<'a>,
}

/// A piece: the note it is of, and each word and key in it, once.
struct Piece {
    note: usize,
    words: Vec<usize>,
    keys: Vec<usize>,
}

/// A word of the part, by its key, with its numbers.
#[derive(Clone, Copy)]
struct Count {
    key: usize,
    shared: usize,
    in_notes: usize,
    score: u64,
}

/// For each of `keys` keys, how many of `pieces` hold it, and how many notes these are of. The pieces
/// of a note are beside each other.
fn tally<'p>(pieces: impl IntoIterator<Item = &'p Piece>, keys: usize) -> Vec<(usize, usize)> {
    let mut seen = vec![(0, 0); keys];
    let mut last = vec![None; keys];
    for p in pieces {
        for &k in &p.keys {
            seen[k].0 += 1;
            if last[k].replace(p.note) != Some(p.note) {
                seen[k].1 += 1;
            }
        }
    }
    seen
}

/// How many notes `pieces` are of. The pieces of a note are beside each other.
fn notes_of<'p>(pieces: impl IntoIterator<Item = &'p Piece>) -> usize {
    let mut notes: Vec<usize> = pieces.into_iter().map(|p| p.note).collect();
    notes.dedup();
    notes.len()
}

fn once(mut v: Vec<usize>) -> Vec<usize> {
    v.sort_unstable();
    v.dedup();
    v
}

impl<'a> Index<'a> {
    /// The index of `notes`, in their order, where none of `names` is a form of another word.
    pub fn new(notes: Vec<Note<'a>>, names: HashSet<String>) -> Index<'a> {
        Index::joined(notes, |used| {
            let forms = Forms::new(names, used.iter().copied());
            Box::new(move |w| forms.key(w))
        })
    }

    /// The index of `notes`, with the forms of a word joined as `join` does it, given the words
    /// they use.
    pub fn joined(notes: Vec<Note<'a>>, join: impl FnOnce(&[Used]) -> Join<'a>) -> Index<'a> {
        let mut numbers: HashMap<String, usize> = HashMap::new();
        let mut pieces = Vec::new();
        // In how many pieces each word is, and whether in capitals alone.
        let mut used: Vec<usize> = Vec::new();
        let mut in_capitals: Vec<bool> = Vec::new();
        for (note, n) in notes.iter().enumerate() {
            for text in &n.pieces {
                let mut ws = Vec::new();
                each_word(text, |w, capitals| {
                    let new = numbers.len();
                    ws.push(match numbers.get(w) {
                        Some(&i) => {
                            in_capitals[i] &= capitals;
                            i
                        }
                        None => {
                            numbers.insert(w.into(), new);
                            in_capitals.push(capitals);
                            new
                        }
                    });
                });
                let ws = once(ws);
                used.resize(numbers.len(), 0);
                ws.iter().for_each(|&w| used[w] += 1);
                pieces.push(Piece {
                    note,
                    words: ws,
                    keys: Vec::new(),
                });
            }
        }
        let mut words = vec![String::new(); numbers.len()];
        for (w, i) in numbers {
            words[i] = w;
        }
        let used: Vec<Used> = (words.iter().zip(used).zip(in_capitals))
            .map(|((word, pieces), capitals)| Used {
                word,
                pieces,
                capitals,
            })
            .collect();
        let join = join(&used);
        let mut keys = HashMap::new();
        let mut key_of = Vec::with_capacity(words.len());
        for w in &words {
            let new = keys.len();
            key_of.push(*keys.entry(join(w)).or_insert(new));
        }
        for p in &mut pieces {
            p.keys = once(p.words.iter().map(|&w| key_of[w]).collect());
        }
        let (in_all, in_all_notes) = tally(&pieces, keys.len()).into_iter().unzip();
        Index {
            notes,
            pieces,
            words,
            key_of,
            keys,
            in_all,
            in_all_notes,
            join,
            by: Measures::default(),
        }
    }

    /// The same index, which measures by `by` in place of its own values.
    pub fn measured(self, by: Measures<'a>) -> Index<'a> {
        Index { by, ..self }
    }

    /// The words found in the same pieces as the one word of `text`, or suggested in its place: at
    /// most `limit`.
    pub fn word(&self, text: &str, limit: usize) -> Answer {
        // In a note such a run is cut into its parts, but none of them is what was typed.
        let asked = match has_long_run(text) {
            true => Vec::new(),
            false => words(text),
        };
        let [asked] = &asked[..] else {
            return self.answer(Reading::Neither, Said::NotOneWord(asked.len()));
        };
        let Some(&key) = self.keys.get(&(self.join)(asked)) else {
            let near = self.suggestions(asked, limit);
            return self.answer(Reading::Word(Vec::new()), Said::NotWritten(near));
        };
        let part: Vec<&Piece> = self.pieces.iter().filter(|p| p.has(key)).collect();
        let forms = self.written(&part, key).into_iter().map(|(w, _)| w);
        let read = Reading::Word(forms.cloned().collect());
        let first = part[0].note;
        let said = if part.iter().all(|p| p.note == first) {
            Said::InOneNote(first)
        } else if part.len() == self.pieces.len() {
            Said::WholeStore
        } else {
            Said::Words(self.list(&part, Some(key), LINK, limit))
        };
        self.answer(read, said)
    }

    /// The words that set `count` notes from `first` on apart from the rest, at most `limit`.
    pub fn span(&self, first: usize, count: usize, limit: usize) -> Answer {
        let notes = first..first.saturating_add(count);
        let part: Vec<&Piece> = (self.pieces.iter())
            .filter(|p| notes.contains(&p.note))
            .collect();
        let said = if notes.is_empty() || notes.end > self.notes.len() {
            Said::NoSuchSpan(self.notes.len())
        } else if part.iter().all(|p| p.keys.is_empty()) {
            Said::NoWordsThere
        } else if part.len() == self.pieces.len() {
            Said::WholeStore
        } else {
            Said::Words(self.list(&part, None, APART, limit))
        };
        self.answer(Reading::Span(notes), said)
    }

    /// The words near `typed`, which the store does not hold, at most `limit`: the nearest first, then
    /// the one in the most notes, then by the alphabet.
    fn suggestions(&self, typed: &str, limit: usize) -> Suggestions {
        let mut near: Vec<(Near, &String, usize)> = (self.words.iter().zip(&self.key_of))
            .filter_map(|(w, &key)| Some((near(typed, w)?, w, key)))
            .collect();
        let in_notes = &self.in_all_notes;
        near.sort_unstable_by_key(|&(how, w, key)| (how, Reverse(in_notes[key]), w));
        let mut seen = HashSet::new();
        near.retain(|&(_, _, key)| seen.insert(key));
        let mut counted = self.notes.iter().filter(|n| !n.pieces.is_empty());
        let typed = lowered(typed);
        Suggestions {
            more: near.len().saturating_sub(limit),
            found: counted.any(|n| lowered(n.text).contains(&typed)),
            suggested: (near.into_iter().take(limit))
                .map(|(_, w, key)| Suggestion {
                    form: w.clone(),
                    in_notes: in_notes[key],
                })
                .collect(),
        }
    }

    fn answer(&self, read: Reading, said: Said) -> Answer {
        Answer {
            read,
            of_store: self.pieces.len(),
            store_notes: notes_of(&self.pieces),
            said,
        }
    }

    /// The words but `asked` that are linked to `part`, each in `least` notes of it or more, the
    /// strongest first and at most `limit`.
    fn list(&self, part: &[&Piece], asked: Option<usize>, least: usize, limit: usize) -> Listing {
        let mut counts = self.counts(part);
        counts.retain(|c| Some(c.key) != asked);
        let others = counts.len();
        counts.retain(|c| {
            let above_chance = c.shared * self.pieces.len() > self.in_all[c.key] * part.len();
            above_chance && c.score >= self.by.minimum && c.in_notes >= least
        });
        let strong = counts.len();
        // Words that score the same and are shared as often go by the alphabet, by the forms they
        // show, which are found only for those that may be listed.
        let place = |c: &Count| Reverse((c.score, c.shared));
        counts.sort_unstable_by_key(place);
        if let Some(last) = counts.get(limit.wrapping_sub(1)).map(place) {
            counts.retain(|c| place(c) <= last);
        }
        let mut shown: Vec<(Count, Vec<String>)> = self.with_forms(part, counts);
        shown.sort_by(|(a, f), (b, g)| place(a).cmp(&place(b)).then_with(|| f.cmp(g)));
        shown.truncate(limit);
        Listing {
            of_part: part.len(),
            part_notes: notes_of(part.iter().copied()),
            more: strong - shown.len(),
            weak: others - strong,
            shown: (shown.into_iter())
                .map(|(c, forms)| Entry {
                    forms,
                    shared: c.shared,
                    in_all: self.in_all[c.key],
                    in_notes: c.in_notes,
                    in_all_notes: self.in_all_notes[c.key],
                })
                .collect(),
        }
    }

    /// Every word of `part` with its numbers.
    fn counts(&self, part: &[&Piece]) -> Vec<Count> {
        (tally(part.iter().copied(), self.in_all.len())
            .into_iter()
            .enumerate())
        .filter(|(_, (pieces, _))| *pieces > 0)
        .map(|(key, (shared, in_notes))| Count {
            key,
            shared,
            in_notes,
            score: (self.by.score)(shared, part.len(), self.in_all[key], self.pieces.len()),
        })
        .collect()
    }

    /// The forms of `key` written in `part`, each with how many of its pieces do, most first, then
    /// by the alphabet.
    fn written(&self, part: &[&Piece], key: usize) -> Vec<(&String, usize)> {
        let words = part.iter().flat_map(|p| &p.words);
        self.by_use(words.copied().filter(|&w| self.key_of[w] == key))
    }

    /// Each of `words` with how often it comes, most first, then by the alphabet.
    fn by_use(&self, words: impl IntoIterator<Item = usize>) -> Vec<(&String, usize)> {
        let mut uses: HashMap<usize, usize> = HashMap::new();
        for w in words {
            *uses.entry(w).or_default() += 1;
        }
        let mut forms: Vec<(&String, usize)> = (uses.into_iter())
            .map(|(w, n)| (&self.words[w], n))
            .collect();
        forms.sort_unstable_by_key(|&(w, n)| (Reverse(n), w));
        forms
    }

    /// `counts` with the forms to show for each: the one that finds most of the notes of `part`
    /// that hold the word, then the one that finds most of the rest, until each is found. Of two
    /// that find as many, the one more pieces use goes first, then the first in the alphabet.
    fn with_forms(&self, part: &[&Piece], counts: Vec<Count>) -> Vec<(Count, Vec<String>)> {
        // The words of each key in the pieces, with the note of each.
        let mut holding: HashMap<usize, Vec<(usize, usize)>> =
            counts.iter().map(|c| (c.key, Vec::new())).collect();
        for p in part {
            for &w in &p.words {
                if let Some(h) = holding.get_mut(&self.key_of[w]) {
                    h.push((w, p.note));
                }
            }
        }
        let mut lower: HashMap<usize, String> = HashMap::new();
        counts
            .into_iter()
            .map(|c| {
                let holding = &holding[&c.key];
                let written = self.by_use(holding.iter().map(|&(w, _)| w));
                let mut left: Vec<usize> = holding.iter().map(|&(_, note)| note).collect();
                left.dedup();
                let mut forms = Vec::new();
                while let ([_, _, ..], [_, ..]) = (&written[..], &left[..]) {
                    let mut finds = |n: usize, w: &str| {
                        (lower.entry(n))
                            .or_insert_with(|| lowered(self.notes[n].text))
                            .contains(&lowered(w))
                    };
                    let mut best = (0, "");
                    for (w, _) in &written {
                        let found = left.iter().filter(|&&n| finds(n, w)).count();
                        if found > best.0 {
                            best = (found, w);
                        }
                    }
                    if best.0 == 0 {
                        break;
                    }
                    left.retain(|&n| !finds(n, best.1));
                    forms.push(best.1.to_string());
                }
                if forms.is_empty() {
                    forms.push(written[0].0.clone());
                }
                (c, forms)
            })
            .collect()
    }
}

impl Piece {
    fn has(&self, key: usize) -> bool {
        self.keys.binary_search(&key).is_ok()
    }
}

/// How strongly a word is linked to part of a store: Dunning's log-likelihood ratio of how the
/// pieces fall by being of the part and by holding the word, in whole [`SCALE`]ths, so that
/// scores that differ only by rounding are equal. `shared` pieces do both, of `of_part` and
/// `in_all` that do each, and `of_store` in all.
///
/// The terms are added in order of size, so a link scores the same from both sides.
pub fn score(shared: usize, of_part: usize, in_all: usize, of_store: usize) -> u64 {
    let sum = |mut xs: [usize; 4]| {
        xs.sort_unstable();
        let term = |x: usize| match x {
            0 => 0.0,
            x => x as f64 * (x as f64).ln(),
        };
        xs.into_iter().map(term).sum::<f64>()
    };
    let neither = of_store + shared - of_part - in_all;
    let cells = sum([shared, of_part - shared, in_all - shared, neither]);
    let sides = sum([of_part, of_store - of_part, in_all, of_store - in_all]);
    let ratio = 2.0 * (cells - sides + sum([of_store, 0, 0, 0]));
    (ratio * SCALE as f64).round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scores_are_log_likelihood_ratios() {
        // Dunning's G² of [[10, 5], [20, 965]], worked out by hand.
        let g = 2.0
            * (10.0 * (10.0 * 1000.0 / (15.0 * 30.0f64)).ln()
                + 5.0 * (5.0 * 1000.0 / (15.0 * 970.0f64)).ln()
                + 20.0 * (20.0 * 1000.0 / (985.0 * 30.0f64)).ln()
                + 965.0 * (965.0 * 1000.0 / (985.0 * 970.0f64)).ln());
        let s = score(10, 15, 30, 1000) as f64 / SCALE as f64;
        assert!((s - g).abs() < 1e-5, "{s} {g}");
        assert_eq!(score(3, 10, 30, 100), 0, "as chance has it");
        assert_eq!(score(4, 4, 4, 4), 0);
    }

    /// `grep -i` has one sigma, at the end of a word or not.
    #[test]
    fn a_form_that_ends_in_a_sigma_is_found_in_its_notes() {
        let notes = ["kiln λόγος", "kiln λόγου", "peas"].map(|text| Note {
            text,
            pieces: vec![text.into()],
        });
        let index = Index::joined(notes.into(), |_| Box::new(|w| w.chars().take(3).collect()));
        let any = Measures {
            minimum: 0,
            ..Measures::default()
        };
        let Said::Words(l) = index.measured(any).word("kiln", 1).said else {
            panic!("no list");
        };
        assert_eq!(l.shown[0].forms, ["λόγος", "λόγου"]);
    }

    /// "SAT" is not of "sit" while no note has it otherwise.
    #[test]
    fn a_word_is_a_form_of_no_other_while_every_note_has_it_in_capitals() {
        let forms = |texts: &[&'static str]| {
            let notes = texts.iter().map(|&text| Note {
                text,
                pieces: vec![text.into()],
            });
            Index::new(notes.collect(), HashSet::new())
                .word("sit", 1)
                .read
        };
        let read = |forms: &[&str]| Reading::Word(forms.iter().map(|f| f.to_string()).collect());
        let notes = ["The SAT in May", "Sit by the kiln", "SAT results"];
        assert_eq!(forms(&notes), read(&["sit"]));
        let sat = [&notes[..], &["They sat by it"]].concat();
        assert_eq!(forms(&sat), read(&["sat", "sit"]));
    }

    /// What `isAcceptable` asks of a score, of every link in a store of up to 24 pieces: the same
    /// from both sides, and above chance no lower for a rarer word or one shared more.
    #[test]
    fn the_score_is_acceptable() {
        for n in 1..=24_usize {
            for part in 1..=n {
                for all in 1..=n {
                    let least = (part + all).saturating_sub(n);
                    for shared in least..=part.min(all) {
                        let s = score(shared, part, all, n);
                        assert_eq!(s, score(shared, all, part, n));
                        if shared * n <= all * part {
                            continue;
                        }
                        if all > shared {
                            assert!(score(shared, part, all - 1, n) >= s);
                        }
                        if shared < part.min(all) {
                            assert!(score(shared + 1, part, all, n) >= s);
                        }
                    }
                }
            }
        }
    }
}
