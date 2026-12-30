//! Text shaping shared by every tool.

use regex::Regex;

/// The most bytes of a text [`excerpt`] shows.
const EXCERPT: usize = 400;

/// Newlines as single spaces: how every line shows a text.
pub fn flat(s: &str) -> String {
    s.replace("\r\n", " ").replace(['\r', '\n'], " ")
}

/// `n` and `word`, plural unless `n` is 1: "1 message", "2 memories", "5 matches".
pub fn plural(n: u64, word: &str) -> String {
    if n == 1 {
        return format!("1 {word}");
    }
    let word = match word.strip_suffix('y') {
        Some(stem) => format!("{stem}ie"),
        None if word.ends_with(['s', 'h', 'x']) => format!("{word}e"),
        None => word.to_string(),
    };
    format!("{n} {word}s")
}

/// `items`, each where it first comes.
pub(crate) fn once(items: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::new();
    for item in items {
        if !kept.contains(&item) {
            kept.push(item);
        }
    }
    kept
}

/// `s` in single quotes, for a shell.
pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `s` as one shell word: bare if it needs no quotes.
pub fn word(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "._/:@+=,-".contains(c);
    match !s.is_empty() && s.chars().all(safe) {
        true => s.into(),
        false => quote(s),
    }
}

/// `text` on one line; past `EXCERPT` bytes, a window around the first match.
pub fn excerpt(text: &str, pat: Option<&Regex>) -> String {
    let text = flat(text);
    if text.len() <= EXCERPT {
        return text;
    }
    let at = pat.and_then(|p| p.find(&text)).map_or(0, |m| m.start());
    let lo = text.floor_char_boundary(at.saturating_sub(EXCERPT / 4));
    let hi = text.floor_char_boundary(lo + EXCERPT);
    let (pre, post) = (
        if lo > 0 { "…" } else { "" },
        if hi < text.len() { "…" } else { "" },
    );
    format!("{pre}{}{post}", &text[lo..hi])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plurals() {
        assert_eq!(plural(1, "message"), "1 message");
        assert_eq!(plural(2, "memory"), "2 memories");
        assert_eq!(plural(5, "match"), "5 matches");
        assert_eq!(plural(0, "part"), "0 parts");
    }

    #[test]
    fn shell_words() {
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(
            (word("acme/w-1"), word("a b")),
            ("acme/w-1".into(), "'a b'".into())
        );
    }

    #[test]
    fn long_texts_show_a_window_around_the_match() {
        assert_eq!(excerpt("a\nb", None), "a b");
        let long = format!("{}needle{}", "x".repeat(1000), "y".repeat(1000));
        let re = Regex::new("needle").unwrap();
        let e = excerpt(&long, Some(&re));
        assert!(e.starts_with('…') && e.ends_with('…') && e.contains("needle"));
        assert!(e.len() <= EXCERPT + 2 * '…'.len_utf8());
        let head = excerpt(&long, None);
        assert!(head.starts_with("xxx") && head.ends_with('…'));
    }
}
// A comment.
