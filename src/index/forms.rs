//! The forms of a word: which words, as they are written, count as one. "license", "licensed" and
//! the British "licence" do; "approve" and "approval" do not, being two words.

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// British and other spellings, each with the American one.
const AMERICAN: &str = include_str!("american.txt");

static SPELLINGS: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| lines(AMERICAN).collect());

/// Words, in order, with the letters of their regular forms, which [`ENDINGS`] and [`DOUBLED`] tell.
/// After "=" are the words that a word is a form of, or nothing if it is a word of its own.
const INFLECTIONS: &str = include_str!("inflections.txt");

/// How a regular form is written: its letter in the table, its ending, and what the plain word has
/// in place of that.
const ENDINGS: [(char, &str, &str); 8] = [
    ('i', "ies", "y"),
    ('s', "s", ""),
    ('e', "es", ""),
    ('j', "ied", "y"),
    ('D', "ed", "e"),
    ('d', "ed", ""),
    ('G', "ing", "e"),
    ('g', "ing", ""),
];

/// The regular forms with the last letter of the plain word twice: "stopped", "stopping".
const DOUBLED: [(char, &str); 2] = [('t', "ed"), ('n', "ing")];

/// Words that the table has as a form of another, and that are more often a word or a name of their
/// own: "left" is a side, and "opera" is not of "opus".
const APART: [&str; 38] = [
    "abode", "bani", "bit", "bode", "bound", "clove", "cola", "could", "crew", "dice", "dive",
    "dos", "dove", "evening", "ground", "https", "its", "kent", "lasting", "lay", "left", "maria",
    "media", "might", "modi", "opera", "overlay", "rent", "rung", "should", "slew", "sos", "stove",
    "weed", "willing", "would", "wound", "writ",
];

/// The lines of a table: a word, and what follows the space after it.
fn lines(table: &str) -> impl Iterator<Item = (&str, &str)> {
    let lines = table.lines().filter(|l| !l.starts_with('#'));
    lines.filter_map(|l| l.split_once(' '))
}

/// What the table of inflections has after `w`. The text is searched as it is, so a run pays only for
/// the words that it looks up.
fn entry(w: &str) -> Option<&'static str> {
    let bytes = INFLECTIONS.as_bytes();
    let newline = |b: &u8| *b == b'\n';
    let (mut from, mut to) = (0, bytes.len());
    while from < to {
        let middle = from + (to - from) / 2;
        let before = bytes[from..middle].iter().rposition(newline);
        let start = before.map_or(from, |i| from + i + 1);
        let word = bytes[start..].iter().take_while(|b| **b != b' ');
        match word.cmp(w.as_bytes()) {
            Ordering::Less => from = middle + bytes[middle..to].iter().position(newline)? + 1,
            Ordering::Equal => return INFLECTIONS[start + w.len() + 1..].lines().next(),
            Ordering::Greater => to = start,
        }
    }
    None
}

/// Each word that `w` reads as a regular form of, with the letter of that form.
fn readings(w: &str) -> impl Iterator<Item = (char, String)> {
    let regular = ENDINGS.iter().filter_map(move |&(letter, ending, end)| {
        let stem = w.strip_suffix(ending)?;
        Some((letter, format!("{stem}{end}")))
    });
    let doubled = DOUBLED.iter().filter_map(move |&(letter, ending)| {
        let stem = w.strip_suffix(ending)?;
        let last = stem.chars().next_back()?;
        let b = stem.strip_suffix(last)?;
        b.ends_with(last).then(|| (letter, b.into()))
    });
    regular.chain(doubled)
}

/// A word that a store uses.
#[derive(Clone, Copy, Debug)]
pub struct Used<'a> {
    pub word: &'a str,
    /// In how many pieces.
    pub pieces: usize,
    /// Whether it is written in capitals alone, wherever it is.
    pub capitals: bool,
}

/// Joins the forms of a word in one store: each word to a key, which its forms have in common. A
/// table has the forms of English words. A word that it lacks is joined by its spelling, and only
/// to a word that the store uses, so the keys depend on the store.
#[derive(Debug, Default)]
pub struct Forms {
    /// Names, of projects say, which are never a form of another word.
    names: HashSet<String>,
    /// How many pieces use each word, in any spelling of it, and whether in capitals alone.
    used: HashMap<String, (usize, bool)>,
}

impl Forms {
    /// For a store with these `names`, which uses `words`.
    pub fn new<'a>(names: HashSet<String>, words: impl IntoIterator<Item = Used<'a>>) -> Forms {
        let mut forms = Forms {
            names,
            used: HashMap::new(),
        };
        for w in words {
            let used = forms.used.entry(forms.spelled(w.word));
            let (pieces, capitals) = used.or_insert((0, true));
            *pieces += w.pieces;
            *capitals &= w.capitals;
        }
        forms
    }

    /// What the forms of `w` have in common, for any word `w`, whether the store uses it or not.
    pub fn key(&self, w: &str) -> String {
        let w = self.spelled(w);
        match self.plain(&w) {
            // "findings" is of "finding", which is of "find". No other form has forms: "founded" is
            // not of "find" by way of "found".
            Some(b) if b.ends_with("ing") => self.plain(&b).unwrap_or(b),
            Some(b) => b,
            None => w,
        }
    }

    /// `w` with a plain apostrophe and, unless it is a name, in its American spelling.
    fn spelled(&self, w: &str) -> String {
        let w = w.replace('’', "'");
        match self.names.contains(&w) {
            true => w,
            false => SPELLINGS.get(w.as_str()).map_or(w, |us| us.to_string()),
        }
    }

    /// The word of which `w` is a form.
    fn plain(&self, w: &str) -> Option<String> {
        if self.stands_alone(w) {
            return None;
        }
        if let Some((_, words)) = entry(w).and_then(|e| e.split_once('=')) {
            // Of several, the one that the store uses most, or else the first, which `max_by_key`
            // finds as the last.
            let words = words.split_terminator(' ').rev();
            let used = |b: &&str| self.used.get(*b).map(|(pieces, _)| *pieces);
            return words.max_by_key(used).map(String::from);
        }
        let in_table = |(letter, b): &(char, String)| {
            let letters = entry(b).and_then(|e| e.split('=').next());
            letters.is_some_and(|l| l.contains(*letter))
        };
        // "ios" is not of "io".
        let by_spelling = |(letter, b): &(char, String)| {
            b.chars().count() >= 3 && self.used.contains_key(b) && spells(*letter, b, w)
        };
        let of = (readings(w).find(in_table)).or_else(|| readings(w).find(by_spelling));
        of.map(|(_, b)| b)
    }

    /// Whether `w` is a form of no other word: a name, a word with a digit or a mark that words of a
    /// language don't have, or one written in capitals alone. "SAT" is not of "sit".
    fn stands_alone(&self, w: &str) -> bool {
        w.contains(|c: char| c.is_ascii_digit() || "_./:".contains(c))
            || APART.contains(&w)
            || self.names.contains(w)
            || self.used.get(w).is_some_and(|(_, capitals)| *capitals)
    }
}

/// Whether `w`, which the table lacks, is spelled as the regular form `letter` of `b`, whose ending
/// it has.
fn spells(letter: char, b: &str, w: &str) -> bool {
    match letter {
        's' | 'e' if w.ends_with("ss") => false,
        's' | 'i' | 'j' => true,
        // "notes" is not of "not".
        'e' => ["s", "x", "z", "ch", "sh", "o"]
            .iter()
            .any(|e| b.ends_with(e)),
        // "scraping" is not of "scrap", whose form is "scrapping".
        'd' | 'g' if doubles(b) => false,
        // "thing" is not of "the", nor "seed" of "see", nor "substring" of "substr".
        _ => {
            let stem = w.strip_suffix("ed").or_else(|| w.strip_suffix("ing"));
            stem.is_some_and(|s| unaccented(s).contains(['a', 'e', 'i', 'o', 'u', 'y']))
                && !(w.ends_with("eed") && w.len() < 6)
                && !w.ends_with("string")
        }
    }
}

/// Whether the word `w` doubles its last letter before "ed" and "ing", as "stop" does: it is of one
/// syllable, and ends in one vowel and one consonant other than w, x and y.
fn doubles(w: &str) -> bool {
    // The u of "quit" is no vowel, nor is a y that starts a word.
    let w = unaccented(w).replace("qu", "q");
    let vowel = |(i, c): (usize, char)| "aeiou".contains(c) || c == 'y' && i > 0;
    let mut vowels = w.char_indices().rev().map(vowel);
    let ends_so = (vowels.next(), vowels.next()) == (Some(false), Some(true));
    ends_so && !w.ends_with(['w', 'x']) && !vowels.any(|v| v)
}

/// `w` without its accents: an accented vowel is one too, and "début" has two.
fn unaccented(w: &str) -> String {
    w.nfd().filter(|&c| !is_combining_mark(c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The forms in a store of projects `names`, which uses each word in so many pieces, and always
    /// writes it as it is here.
    fn store(names: &[&str], used: &[(&str, usize)]) -> Forms {
        let words: Vec<String> = used.iter().map(|(w, _)| w.to_lowercase()).collect();
        let used = used.iter().zip(&words).map(|(&(w, pieces), word)| Used {
            word,
            pieces,
            capitals: w != word && w == w.to_uppercase(),
        });
        Forms::new(names.iter().map(|n| n.to_string()).collect(), used)
    }

    /// The forms in a store that uses each of `used` in two pieces, and is of project `quilts`.
    fn forms(used: &str) -> Forms {
        store(
            &["quilts"],
            &used.split(' ').map(|w| (w, 2)).collect::<Vec<_>>(),
        )
    }

    /// `words` in groups that share a key.
    fn joined(used: &str, words: &str) -> String {
        let f = forms(used);
        let mut groups: Vec<(String, Vec<&str>)> = Vec::new();
        for w in words.split(' ') {
            let k = f.key(w);
            match groups.iter_mut().find(|(g, _)| *g == k) {
                Some((_, ws)) => ws.push(w),
                None => groups.push((k, vec![w])),
            }
        }
        let groups: Vec<String> = groups.into_iter().map(|(_, ws)| ws.join(" ")).collect();
        groups.join(", ")
    }

    #[test]
    fn the_forms_of_a_word_are_joined() {
        for one in [
            "stop stops stopped stopping",
            "bake bakes baked baking",
            "query queries queried querying",
            "box boxes boxed",
            "fix fixes fixed fixing",
            "bug bugs",
            "undergo undergoes",
            "show shows showed showing",
            "début débuts débuted",
            "fête fêtes fêted fêting",
            "crêpe crêped",
            "spire spires",
            "write wrote written writes",
            "keep kept",
            "index indices indexes",
            "license licence licensed licences licencing",
            "color colour colours coloured",
            "summarize summarise summarising",
            "sub-agent sub-agents",
            "don't don’t",
            "api apis",
            "gpu gpus",
            "cpu cpus",
            "llm llms",
            "pdf pdfs",
            "id ids",
            "cli clis",
            "wiki wikis",
            "emoji emojis",
            "menu menus",
            "chili chilies",
            "bus buses bused",
            "go goes went gone",
            "do does did done",
            "run runs ran",
            "find found findings finding",
            "bacterium bacteria",
        ] {
            assert_eq!(joined(one, one), one);
        }
    }

    #[test]
    fn different_words_stay_apart() {
        for two in [
            "approve, approval",
            "implement, implementation",
            "the, thing",
            "she, shed",
            "see, seed",
            "new, news",
            "even, evening",
            "leave, left",
            "len, lens",
            "find found, founded founding",
            "aerology, areology",
            "ceres, crees",
            "peracid, preacid",
            "viers, vires",
            "aerography, areography",
            "aerometer, areometer",
            "perambulatory, preambulatory",
            "veery, verey",
            "loess loesses, lesses",
            "coste, costae",
            "penne, pennae",
            "process, proces",
            "stat, status",
            "port80, port80s",
            "main.rs, main.r",
            "كتاب, كتب",
            "his, hissed",
            "discus, discussed",
            "cal, called",
            "corps, corpses",
            "unit, united",
            "past, pasted",
            "rang, ranged",
            "sing, singed",
            "will, willing",
            "uncommit, uncommitted",
            "scrap, scraping",
            "it, its",
            "hi, his",
            "opus, opera",
            "overlay overlays, overlie",
            "substr, substring",
        ] {
            let words = two.replace(',', "");
            assert_eq!(joined(&words, &words), two);
        }
    }

    #[test]
    fn the_table_has_the_words_that_no_note_uses() {
        assert_eq!(joined("raises", "raises raised"), "raises raised");
        assert_eq!(joined("scrap", "scrap scraping"), "scrap, scraping");
        // Of two plain words, to the one used more.
        assert_eq!(joined("leaf", "leaves leaf leave"), "leaves leaf, leave");
        assert_eq!(joined("leave", "leaves leaf leave"), "leaves leave, leaf");
    }

    #[test]
    fn a_word_that_the_table_lacks_joins_only_a_word_that_the_store_uses() {
        let words = "restacks restacked restacking";
        assert_eq!(joined("a", words), "restacks, restacked, restacking");
        let once = store(&[], &[("restack", 1), ("restacks", 9)]);
        assert_eq!(once.key("restacks"), once.key("restack"));
    }

    #[test]
    fn a_form_of_a_rare_word_joins_no_other() {
        for (rare, form, other) in [
            ("note", "notes", "not"),
            ("mode", "modes", "mod"),
            ("theme", "themes", "them"),
            ("scrape", "scraping", "scrap"),
            ("note", "noted", "not"),
            ("quote", "quoted", "quot"),
            ("yoke", "yoked", "yok"),
            // The table lacks these.
            ("stope", "stoped", "stop"),
            ("vape", "vapes", "vap"),
        ] {
            // Written, and only typed.
            for n in [8, 0] {
                let used = [(other, 40), (rare, 1), (form, n)];
                let f = store(&[], &used[..if n > 0 { 3 } else { 2 }]);
                assert_ne!(f.key(form), f.key(other), "{form} {other}");
            }
        }
    }

    #[test]
    fn a_name_is_a_form_of_no_word() {
        assert_eq!(joined("quilt quilts", "quilt quilts"), "quilt, quilts");
        assert_eq!(joined("sock socks", "sock socks"), "sock socks");
        let f = store(&["colour"], &[("color", 5), ("colour", 5)]);
        assert_ne!(f.key("color"), f.key("colour"));
    }

    #[test]
    fn a_word_written_in_capitals_alone_is_a_form_of_no_other() {
        for (used, words, groups) in [
            ("SAT sit sits", "sat sit sits", "sat, sit sits"),
            ("LED lead", "led lead", "led, lead"),
            ("DID do", "did do", "did, do"),
            // By the rules of spelling.
            ("KILNXS kilnx", "kilnxs kilnx", "kilnxs, kilnx"),
            // Others are forms of it.
            ("API APIs", "api apis", "api apis"),
            ("LED LEDs lead", "led leds lead", "led leds, lead"),
            (
                "LICENSE licence licensed",
                "license licence licensed",
                "license licence licensed",
            ),
            // Written both ways.
            ("sat sit", "sat sit", "sat sit"),
        ] {
            assert_eq!(joined(used, words), groups);
        }
    }

    /// Every line of the table is found by its word, and no American spelling is itself changed, so
    /// one look finds it.
    #[test]
    fn the_tables_read() {
        assert!(SPELLINGS.len() > 5000 && lines(INFLECTIONS).count() > 25000);
        for (w, us) in lines(AMERICAN) {
            assert!(!us.contains(' ') && !SPELLINGS.contains_key(us), "{w}");
        }
        for (w, rest) in lines(INFLECTIONS) {
            assert_eq!(entry(w), Some(rest), "{w}");
        }
        for none in ["", "a", "colour", "zzz"] {
            assert_eq!(entry(none), None, "{none}");
        }
    }
}
