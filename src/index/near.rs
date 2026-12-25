//! Which words of a store are near a word that it does not hold: close to it in spelling, or longer
//! and with it inside.

use std::borrow::Cow;

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

/// How a word is near what was typed. The nearer is the lesser, and a word that is near in two ways
/// is so in the lesser. A change is a letter to add, drop or replace, or two neighbours to swap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Near {
    /// They have the same letters, as [`letters`] reads them.
    Same,
    /// One change turns one into the other.
    OneChange,
    /// It contains what was typed.
    Contains,
    /// Two changes turn one into the other.
    TwoChanges,
}

/// How `word` is near the word `typed`, if it is, by their [`letters`]. The shorter the typed word,
/// the fewer changes are allowed, since a few turn a short word into any other. Two words of the same
/// letters are the nearest, however short.
pub fn near(typed: &str, word: &str) -> Option<Near> {
    let (typed, word) = match letters(typed) {
        // What has marks alone is compared as it is.
        t if t.is_empty() => (typed.into(), word.into()),
        t => (t, letters(word)),
    };
    if typed == word {
        return Some(Near::Same);
    }
    let (n, m) = (typed.chars().count(), word.chars().count());
    let most = match n {
        0..=2 => 0,
        3..=5 => 1,
        _ => 2,
    };
    let changes = match n.abs_diff(m) <= most {
        true => {
            let (typed, word): (Vec<char>, Vec<char>) =
                (typed.chars().collect(), word.chars().collect());
            changes(&typed, &word, most)
        }
        false => None,
    };
    match changes {
        Some(1) => Some(Near::OneChange),
        _ if word.contains(&*typed) => Some(Near::Contains),
        Some(_) => Some(Near::TwoChanges),
        None => None,
    }
}

/// `w` as its spelling is compared: without what is often left out when it is typed. These are
/// accents; the vowel signs and other marks of Arabic, also a hamza or a madda on a letter, and its
/// tatweel; and the points of Hebrew. An alef wasla is an alef, and there is one sigma, at the end of
/// a word or not, as `grep -i` has it. The marks of other scripts stay, such as the vowel signs of
/// Devanagari and the voiced marks of Japanese. What is left is composed again, or a syllable of
/// Korean would be several letters.
fn letters(w: &str) -> Cow<'_, str> {
    if w.is_ascii() {
        return w.into();
    }
    // The blocks of accents, then the Hebrew block and the Arabic ones.
    let left_out = |c| {
        matches!(c, '\u{300}'..='\u{36F}' | '\u{1AB0}'..='\u{1AFF}' | '\u{1DC0}'..='\u{1DFF}'
            | '\u{590}'..='\u{6FF}' | '\u{750}'..='\u{77F}' | '\u{870}'..='\u{8FF}')
            && is_combining_mark(c)
            || c == '\u{640}'
    };
    (w.nfd().filter(|&c| !left_out(c)))
        .map(|c| match c {
            '\u{671}' => '\u{627}',
            'ς' => 'σ',
            c => c,
        })
        .nfc()
        .collect()
}

/// The fewest changes that turn `a` into `b`, if they are at most `most`, which is 2 or less. The
/// time it takes grows with the length alone, not with its square.
fn changes(a: &[char], b: &[char], most: usize) -> Option<usize> {
    let same = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a, b) = (&a[same..], &b[same..]);
    if a.is_empty() || b.is_empty() {
        return Some(a.len().max(b.len())).filter(|&n| n <= most);
    }
    // The letter dropped, added or replaced.
    let mut steps = vec![(1, &a[1..], b), (1, a, &b[1..]), (1, &a[1..], &b[1..])];
    // Two neighbours swapped, also with a letter dropped from between them or added there.
    for (cost, i, j) in [(1, 1, 1), (2, 2, 1), (2, 1, 2)] {
        if a.get(i) == Some(&b[0]) && b.get(j) == Some(&a[0]) {
            steps.push((cost, &a[i + 1..], &b[j + 1..]));
        }
    }
    (steps.into_iter())
        .filter(|(cost, ..)| *cost <= most)
        .filter_map(|(cost, a, b)| Some(cost + changes(a, b, most - cost)?))
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_words_are_close_or_contain_the_word() {
        for (typed, word, how) in [
            ("glase", "glaze", Some(Near::OneChange)),
            ("gleza", "glaze", None),
            ("galze", "glaze", Some(Near::OneChange)),
            ("glazign", "glazing", Some(Near::OneChange)),
            ("seperete", "separate", Some(Near::TwoChanges)),
            ("sepereta", "separate", None),
            ("ab", "abc", Some(Near::Contains)),
            ("ab", "ac", None),
            ("abc", "bc", Some(Near::OneChange)),
            ("kiln", "kiln-shelf", Some(Near::Contains)),
            ("kiln-shelf", "kiln", None),
            ("glazed", "unglazed", Some(Near::Contains)),
            ("كتب", "كتاب", Some(Near::OneChange)),
            ("كتاب", "والكِتَابُ", Some(Near::Contains)),
            ("كتاب", "كِتَابٌ", Some(Near::Same)),
            ("كتاب", "كتــاب", Some(Near::Same)),
            ("من", "مِن", Some(Near::Same)),
            ("שלום", "שָׁלוֹם", Some(Near::Same)),
            // A mark of a later Arabic block.
            ("كتاب", "كتاب\u{8f1}", Some(Near::Same)),
            ("اسلام", "الإسلام", Some(Near::Contains)),
            ("احمد", "وأحمد", Some(Near::OneChange)),
            ("اب", "أب", Some(Near::Same)),
            ("اسما", "أسماء", Some(Near::OneChange)),
            ("القرآن", "ٱلۡقُرۡءَانِ", Some(Near::OneChange)),
            ("الرحمن", "ٱلرَّحۡمَٰنِ", Some(Near::Same)),
            // Marks alone.
            ("\u{64e}\u{64f}", "kiln", None),
            ("학교가", "학교를", Some(Near::OneChange)),
            ("가자", "각자", None),
            ("की", "किताब", None),
            ("की", "कमल", None),
            ("की", "का", None),
            ("की", "नमक", None),
            ("が", "か", None),
            ("deja", "déjà", Some(Near::Same)),
            ("ete", "été", Some(Near::Same)),
            ("uber", "übermäßig", Some(Near::Contains)),
            ("cafe", "cafe\u{301}", Some(Near::Same)),
            ("προς", "προσφορά", Some(Near::Contains)),
            // A swap, with a letter dropped from between or added there.
            ("separate", "saerate", Some(Near::TwoChanges)),
            ("saerate", "separate", Some(Near::TwoChanges)),
        ] {
            assert_eq!(near(typed, word), how, "{typed} {word}");
        }
    }
}
