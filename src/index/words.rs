//! What the index counts as a word, and how it is written: in lower case, and found by `grep -i`
//! wherever it was read.

use std::sync::LazyLock;

use regex::Regex;

/// A run of what words are made of. No character of one but the full stop is special in a basic
/// regex. A `/` ends one, so a path is several.
static TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\W_](?:[\w'’.\-:]*\w)?").expect("a regex"));

/// A file's name with the lines of a place in it: `cli.rs:12`, `cli.rs:12-14`, `cli.rs:12:5`.
static PLACE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(.*\.\w*[a-z]\w*?)(?::\d+(?:-\d+)?)+$").expect("a regex"));

/// The most letters a word has. A longer run of them is a key, or data written as text.
pub const LONGEST: usize = 100;

/// What a run longer than a word is cut at, first at the first of these that it has: `a.b::c-d` is
/// `a.b` and `c-d`, and then `a`, `b`, `c` and `d`, each cut only while it is too long.
const SEPARATORS: [char; 3] = [':', '.', '-'];

/// The units that make a number a quantity or an ordinal: `20ms`, `3rd`.
const UNITS: [&str; 13] = [
    "ms", "s", "m", "h", "k", "kb", "mb", "gb", "tb", "th", "st", "nd", "rd",
];

/// Calls `f` with each word of `text`, as often as it occurs, and with whether it [is written in
/// capitals](in_capitals) there.
pub fn each_word(text: &str, mut f: impl FnMut(&str, bool)) {
    each(text, &mut f);
}

fn each(text: &str, f: &mut dyn FnMut(&str, bool)) {
    let mut word = String::new();
    for m in TOKEN.find_iter(text) {
        word.clear();
        word.extend(m.as_str().chars().map(lower));
        let w = trimmed(&word);
        if is_long(w) {
            if !is_hash(w)
                && let Some(s) = SEPARATORS.into_iter().find(|&s| w.contains(s))
            {
                m.as_str().split(s).for_each(|part| each(part, f));
            }
            continue;
        }
        if !is_word(w) {
            continue;
        }
        let as_written = || m.as_str().chars().zip(w.chars()).map(|(c, _)| c);
        let capitals = in_capitals(as_written());
        match m.as_str().contains('Σ') {
            true => f(
                &with_final_sigma(&as_written().collect::<String>()),
                capitals,
            ),
            false => f(w, capitals),
        }
    }
}

/// Whether a word of the letters `cs` is written in capitals alone, two or more: "SAT", not "Sat".
fn in_capitals(cs: impl Iterator<Item = char>) -> bool {
    let mut capitals = 0;
    for c in cs {
        if c.is_lowercase() {
            return false;
        }
        capitals += usize::from(c.is_uppercase());
    }
    capitals > 1
}

/// Whether `text` has a run that is too long for a word. A long number or hash is none, as a short
/// one is.
pub fn has_long_run(text: &str) -> bool {
    TOKEN.find_iter(text).any(|m| {
        let run: String = m.as_str().chars().map(lower).collect();
        let w = trimmed(&run);
        is_long(w) && w.contains(char::is_alphabetic) && !is_hash(w)
    })
}

fn is_long(w: &str) -> bool {
    w.len() > LONGEST && w.chars().count() > LONGEST
}

/// `w` in lower case as a whole, where a sigma at the end is "ς". An "İ" stays, as in [`lower`].
fn with_final_sigma(w: &str) -> String {
    let parts: Vec<String> = w.split('İ').map(str::to_lowercase).collect();
    parts.join("İ")
}

/// The words of `text`, each once, in the order they first occur.
pub fn words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    each_word(text, |w, _| {
        if !out.iter().any(|o| o == w) {
            out.push(w.into());
        }
    });
    out
}

/// `text` with one character for each that `grep -i` sees alike, to search it for a word that is
/// `lowered` too: in lower case, where a character whose lower case is two stays as it is, and with
/// one sigma, at the end of a word or not.
pub fn lowered(text: &str) -> String {
    let one = |c| if c == 'ς' { 'σ' } else { lower(c) };
    text.chars().map(one).collect()
}

fn lower(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let mut l = c.to_lowercase();
    match (l.next(), l.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// `w` without what is no part of the word: a possessive `'s`, the lines after a file's name, and
/// punctuation this leaves at the end. A trimmed word trims to itself.
fn trimmed(w: &str) -> &str {
    let mut w = w;
    loop {
        let mut t = w
            .strip_suffix("'s")
            .or_else(|| w.strip_suffix("’s"))
            .unwrap_or(w);
        if t.contains(':')
            && let Some(p) = PLACE.captures(t).and_then(|c| c.get(1))
        {
            t = p.as_str();
        }
        t = t.trim_end_matches(['.', ':', '\'', '’', '-', '_']);
        if t.len() == w.len() {
            return w;
        }
        w = t;
    }
}

/// Whether `w` is a word: it has two letters together, or is short and numbered, like `v2`. A
/// hash, a time stamp and a number with a unit are none. So no word reads as an id.
fn is_word(w: &str) -> bool {
    (letters_together(w) || is_numbered(w))
        && !is_hash(w)
        && !is_quantity(w)
        && !digits_together(w, 8)
}

fn letters_together(w: &str) -> bool {
    let mut last = false;
    w.chars().any(|c| {
        let both = last && c.is_alphabetic();
        last = c.is_alphabetic();
        both
    })
}

/// A short name with a digit in it: `v2`, `d11`, `e2e`.
fn is_numbered(w: &str) -> bool {
    let b = w.as_bytes();
    b.first().is_some_and(u8::is_ascii_lowercase)
        && b.len() <= 4
        && b.iter().all(u8::is_ascii_alphanumeric)
        && b.iter().any(u8::is_ascii_digit)
}

/// A commit's hash, or the like: seven hex digits or more, one of them a digit; or a UUID.
fn is_hash(w: &str) -> bool {
    let hex = |s: &str| s.bytes().all(|b| b.is_ascii_hexdigit());
    match w.split_once('-') {
        None => w.len() >= 7 && hex(w) && w.bytes().any(|b| b.is_ascii_digit()),
        Some((a, rest)) => a.len() == 8 && hex(a) && rest.split('-').all(hex),
    }
}

/// A number with a unit after it.
fn is_quantity(w: &str) -> bool {
    let unit = w.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    unit.len() < w.len() && UNITS.contains(&unit)
}

/// Whether `w` has `n` digits in a row.
fn digits_together(w: &str, n: usize) -> bool {
    w.as_bytes()
        .windows(n)
        .any(|d| d.iter().all(u8::is_ascii_digit))
}

#[cfg(test)]
mod tests {
    use regex::RegexBuilder;

    use super::*;

    #[test]
    fn text_splits_into_words_in_lower_case() {
        for (text, want) in [
            (
                "The Kettle's lid, and the kettle.",
                vec!["the", "kettle", "lid", "and"],
            ),
            (
                "a pan-lid in snake_case or crate::pan",
                vec!["pan-lid", "in", "snake_case", "or", "crate::pan"],
            ),
            (
                "see src/pan/lid.rs:12-14, lid.rs:9 and lid.rs:9:5.",
                vec!["see", "src", "pan", "lid.rs", "and"],
            ),
            (
                "don't, DON’T, the Joneses' **bold** _it_",
                vec!["don't", "don’t", "the", "joneses", "bold", "it"],
            ),
            ("الكتاب والقلم", vec!["الكتاب", "والقلم"]),
            ("كِتَابٌ", vec!["كِتَابٌ"]),
            ("Café Ångström", vec!["café", "ångström"]),
            ("ΛΌΓΟΣ, λόγος, ΛΌΓΟΣ'S", vec!["λόγος"]),
        ] {
            assert_eq!(words(text), want, "{text}");
        }
    }

    #[test]
    fn numbers_hashes_and_times_are_no_words() {
        for none in [
            "",
            "2026",
            "12.3",
            "8+4",
            "2048+256",
            "2026-12-24",
            "x",
            "0f92569",
            "0f9256931ab",
            "1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed",
            "20ms",
            "1.5gb",
            "3rd",
            "1920x1080",
            "20261224t101500z",
            "2:255",
            "- . '",
        ] {
            assert_eq!(words(none), Vec::<String>::new(), "{none}");
        }
        for one in ["v2", "d11", "sha256", "deadbeef", "utf-8", "2fa", "e2e"] {
            assert_eq!(words(one), [one]);
        }
    }

    #[test]
    fn a_word_has_at_most_100_letters() {
        let (long, longer) = ("é".repeat(100), "é".repeat(101));
        assert_eq!(words(&format!("{long}'s {longer} {longer}'s")), [&*long]);
        // A longer one is cut into its parts.
        let text = format!("{longer}-Kiln::ΛΌΓΟΣ.v2.{long}:2031-05-02:0f92569-lid's");
        assert_eq!(words(&text), ["kiln", "λόγος", "v2", &long, "0f92569-lid"]);
        let whole = format!("{}-kiln", "x".repeat(95));
        assert_eq!(words(&whole), [whole]);
    }

    #[test]
    fn a_long_run_is_cut_no_further_than_it_must_be() {
        let uuid = "1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed";
        let fired = format!("fired-{uuid}");
        assert_eq!(words(&[&*fired; 3].join(".")), [&*fired]);
        assert_eq!(words(&[uuid; 3].join(".")), Vec::<String>::new());
        assert_eq!(words(&[uuid; 3].join("-")), Vec::<String>::new());
        let long = "x".repeat(101);
        for (run, want) in [
            ("kiln.rs:ash-glaze:", vec!["kiln.rs", "ash-glaze"]),
            ("kiln-shelf.ash-glaze.", vec!["kiln-shelf", "ash-glaze"]),
            ("ash-glaze-", vec!["ash", "glaze"]),
        ] {
            assert_eq!(words(&format!("{run}{long}")), want, "{run}");
        }
    }

    #[test]
    fn a_run_is_too_long_when_it_is_no_number_or_hash() {
        let (k, uuid) = ("k".repeat(110), "1b9d6bcd-bbfd-4b2d-9b5d-ab8dfbbd4bed");
        for long in [&*k, &format!("{k}.json"), &format!("see {k}20310502-kiln")] {
            assert!(has_long_run(long), "{long}");
        }
        for not in [
            &k[..100],
            &format!("{}'s", &k[..100]),
            &"7".repeat(101),
            &"0f92".repeat(32),
            &[uuid; 3].join("-"),
        ] {
            assert!(!has_long_run(not), "{not}");
        }
    }

    #[test]
    fn a_word_in_capitals_is_told_by_its_own_letters() {
        for (text, capitals) in [
            ("SAT", true),
            ("SAT's", true),
            ("LED-7", true),
            ("ΛΌΓΟΣ", true),
            ("Sat", false),
            ("sat", false),
            ("LEDs", false),
            ("V2", false),
            ("كتاب", false),
        ] {
            each_word(text, |w, c| assert_eq!(c, capitals, "{w}"));
        }
    }

    /// The characters of [`TOKEN`], and others.
    const ODD: &[char] = &[
        'a', 'b', 's', 'S', 'É', 'ß', 'İ', 'Σ', 'ي', 'ِ', '1', '2', '0', '\'', '’', '.', '-', '_',
        ':', '/', ' ', '\n', '+', '*', '(',
    ];

    /// A listed word can be asked for in turn: it splits to itself. And `grep -i` finds it.
    #[test]
    fn a_word_is_the_word_of_itself_and_is_found_where_it_was_read() {
        let mut seed = 7u64;
        let mut rand = |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as usize % n
        };
        let mut seen = 0;
        for _ in 0..20_000 {
            let text: String = (0..rand(16)).map(|_| ODD[rand(ODD.len())]).collect();
            for w in words(&text) {
                assert_eq!(words(&w), std::slice::from_ref(&w), "{text:?}");
                let grep = RegexBuilder::new(&w)
                    .case_insensitive(true)
                    .build()
                    .unwrap();
                assert!(grep.is_match(&text), "{w:?} in {text:?}");
                assert!(lowered(&text).contains(&lowered(&w)), "{w:?} in {text:?}");
                seen += 1;
            }
        }
        assert!(seen > 10_000, "{seen}");
    }

    #[test]
    fn grep_sees_a_character_and_its_lower_case_as_one() {
        // A character newer than the regex crate's tables is in no word.
        let known = |c: &char| TOKEN.is_match(&c.to_string());
        for c in (char::MIN..=char::MAX).filter(|c| lower(*c) != *c && known(c)) {
            let l = lower(c);
            let re = RegexBuilder::new(&regex::escape(&l.to_string()))
                .case_insensitive(true)
                .build()
                .unwrap();
            assert!(re.is_match(&c.to_string()), "{c} {l}");
        }
    }
}
