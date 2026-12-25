//! How a long note is cut into pieces of about the length of a memory's note, so that words far
//! apart in it do not count as found together.

/// About how many words a piece has, in the sense of `wc -w`.
pub const LENGTH: usize = 60;

/// `text` in pieces of about [`LENGTH`] words, each of whole lines, so one long line is a longer
/// piece.
pub fn pieces(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut length = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let words = line.split_whitespace().count();
        match out.last_mut() {
            Some(piece) if length + words <= LENGTH => {
                piece.push('\n');
                piece.push_str(line);
                length += words;
            }
            _ => {
                out.push(line.into());
                length = words;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_at_line_ends() {
        let line = |n: usize, w: &str| vec![w; n].join(" ");
        let (a, b, c) = (line(40, "a"), line(20, "b"), line(1, "c"));
        assert_eq!(
            pieces(&format!("{a}\n\n{b}\n{c}\n")),
            [format!("{a}\n{b}"), c.clone()]
        );
        let long = line(200, "d");
        assert_eq!(
            pieces(&format!("{c}\n{long}\n{c}")),
            [c.as_str(), &long, &c]
        );
        assert_eq!(pieces(" \n\n"), Vec::<String>::new());
    }

    #[test]
    fn every_line_is_counted() {
        for text in [
            "managed-by: helm",
            "Stand-by: the crane is ready",
            "see https://example.org/docs/claude-4/migration-guide.html",
        ] {
            assert_eq!(pieces(text), [text]);
        }
    }
}
