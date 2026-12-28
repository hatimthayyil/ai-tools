//! Which patterns match a Bash text. `spec/rule/` leaves this open: there a call is no more than
//! the patterns that match it.

use std::{iter::Peekable, mem, str::Chars};

use crate::rule::logic::{ToolCall, WordList};

/// The words that may stand before a command's own first word.
const OPENERS: [&str; 10] = [
    "if", "then", "elif", "else", "while", "until", "do", "!", "{", "time",
];

/// The patterns of `list` that match `script`, a Bash text: those whose words are the first words
/// of a command in it.
///
/// The text is split into words, not parsed. Its limits:
///
/// - Missed is a command in a double-quoted `$(...)`, in `bash -c '...'` or in the body of
///   `bash <<EOF`; behind `sudo`, `timeout`, `>f` or `function f {`; or with options between its
///   words, such as `git -C dir commit`.
/// - Missed are commands on the lines after `$((1 << 2))`, which is read as a heredoc, and after
///   `$'it\'s'`.
/// - Matched, though no command, are the words in `A=(but commit)` and in
///   `[[ $x =~ (but commit) ]]`, and those after an unquoted `$(...)`.
/// - A double quote in a double-quoted `$(...)` is taken for the end of the outer one. So one in
///   the text of `"$(cat <<'EOF' ...)"` can hide what follows, or match a mention.
pub fn matched(list: &WordList, script: &str) -> ToolCall {
    let commands = commands(script);
    list.values()
        .flatten()
        .filter(|pattern| {
            let words: Vec<String> = pattern.split_whitespace().map(String::from).collect();
            !words.is_empty() && commands.iter().any(|command| command.starts_with(&words))
        })
        .cloned()
        .collect()
}

/// The words of each simple command in `script`, without their quotes.
fn commands(script: &str) -> Vec<Vec<String>> {
    let mut rest = script.chars().peekable();
    let mut read = Read::default();
    while let Some(c) = rest.next() {
        match c {
            ' ' | '\t' => read.end_word(),
            '\n' => {
                read.end_command();
                for heredoc in mem::take(&mut read.heredocs) {
                    heredoc.skip(&mut rest);
                }
            }
            ';' | '&' | '|' | '(' | ')' | '`' => read.end_command(),
            '#' if read.word.is_none() => while rest.next_if(|&c| c != '\n').is_some() {},
            '<' | '>' => {
                read.end_word();
                if c == '>' || rest.next_if_eq(&'<').is_none() {
                    read.words.push(c.into());
                } else if rest.next_if_eq(&'<').is_some() {
                    read.words.push("<<<".into());
                } else {
                    read.opened = Some(rest.next_if_eq(&'-').is_some());
                }
            }
            '\'' => {
                let quoted = rest.by_ref().take_while(|&c| c != '\'');
                read.word().extend(quoted);
            }
            '"' => {
                let word = read.word();
                while let Some(c) = rest.next_if(|&c| c != '"') {
                    match c {
                        '\\' => word.extend(rest.next().filter(|&c| c != '\n')),
                        c => word.push(c),
                    }
                }
                rest.next();
            }
            '\\' => {
                if let Some(c) = rest.next().filter(|&c| c != '\n') {
                    read.word().push(c);
                }
            }
            c => read.word().push(c),
        }
    }
    read.end_command();
    read.commands
}

/// What [`commands`] has read so far.
#[derive(Default)]
struct Read {
    commands: Vec<Vec<String>>,
    /// The words of the command being read, and the one being read, if any.
    words: Vec<String>,
    word: Option<String>,
    /// After `<<`, until the word that ends the heredoc is read: whether it was `<<-`.
    opened: Option<bool>,
    /// The heredocs whose lines start after this one.
    heredocs: Vec<Heredoc>,
}

impl Read {
    /// The word being read, begun unless it is.
    fn word(&mut self) -> &mut String {
        self.word.get_or_insert_default()
    }

    fn end_word(&mut self) {
        let Some(word) = self.word.take() else {
            return;
        };
        match self.opened.take() {
            Some(tabs) => self.heredocs.push(Heredoc { end: word, tabs }),
            None => self.words.push(word),
        }
    }

    fn end_command(&mut self) {
        self.end_word();
        self.opened = None;
        let words = mem::take(&mut self.words).into_iter();
        let command: Vec<String> = words.skip_while(|word| is_before(word)).collect();
        if !command.is_empty() {
            self.commands.push(command);
        }
    }
}

/// Whether `word`, at a command's start, stands before its own first word: one of [`OPENERS`], or
/// `VAR=value`.
fn is_before(word: &str) -> bool {
    OPENERS.contains(&word)
        || word.split_once('=').is_some_and(|(name, _)| {
            name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// A heredoc, whose lines go up to the line `end`; with `tabs`, tabs may stand before that.
struct Heredoc {
    end: String,
    tabs: bool,
}

impl Heredoc {
    /// Takes its lines from `rest`: all of them when none is its end, as Bash does.
    fn skip(&self, rest: &mut Peekable<Chars>) {
        while rest.peek().is_some() {
            let line: String = rest.by_ref().take_while(|&c| c != '\n').collect();
            let line = match self.tabs {
                true => line.trim_start_matches('\t'),
                false => &line,
            };
            if line == self.end {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn list(acts: &[(&str, &str)]) -> WordList {
        acts.iter()
            .map(|&(act, pattern)| (act.into(), BTreeSet::from([pattern.into()])))
            .collect()
    }

    #[test]
    fn a_pattern_is_the_first_words_of_a_command() {
        // Spaced as a hand-edited book may have it.
        let list = list(&[("commit", "but  commit")]);
        for (script, is_match) in [
            (r#"but commit -m "x""#, true),
            ("but   commit", true),
            (r#"cd X && but commit -m "a; b""#, true),
            ("cd X\n\nbut commit -m x\n", true),
            ("but diff | cat; (but commit)", true),
            ("for f in a b; do but commit $f; done", true),
            (r#"A=1 B="x y" but commit"#, true),
            ("but \\\n commit", true),
            ("echo $(but commit)", true),
            ("# don't stop here\nbut commit", true),
            ("cat > f <<'EOF'\nit's text\nEOF\nbut commit", true),
            ("cat <<EOF>f\nit's text\nEOF\nbut commit", true),
            ("cat <<<EOF\nbut commit", true),
            (r#"grep "but commit" file"#, false),
            ("echo but commit", false),
            ("git log -m \"x\nbut commit\"", false),
            ("cat > f <<'EOF'\nbut commit\nEOF", false),
            ("cat <<-EOF\n\tbut commit\n\tEOF", false),
            ("# but commit", false),
            ("ls # x; but commit", false),
            ("but committed", false),
            ("but", false),
            ("", false),
            ("'", false),
            ("\"", false),
            ("\\", false),
            ("<<", false),
            ("$(", false),
        ] {
            let matched = matched(&list, script);
            assert_eq!(matched.contains("but  commit"), is_match, "{script:?}");
        }
    }

    #[test]
    fn each_pattern_is_looked_for() {
        let list = list(&[
            ("commit", "but commit"),
            ("push", "git push"),
            ("undo", "but undo"),
        ]);
        assert_eq!(
            matched(&list, "git push && but commit"),
            ToolCall::from(["but commit".into(), "git push".into()])
        );
    }
}
