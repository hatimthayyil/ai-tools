//! What every `ai … grep` shares: a pattern and its flags, which matches it shows and with
//! what around them, all meaning what they mean in GNU grep, the help that says so, and grep's
//! exit status.

use std::{collections::VecDeque, fmt, io::Write, process::ExitCode};

use anyhow::{Result, anyhow, bail};
use clap::Args;
use regex::{Regex, RegexBuilder};

use crate::{page::PART, text::quote};

/// A search's patterns and how to read them, with GNU grep's flags.
#[derive(Args, Debug)]
pub struct Pattern {
    #[arg(
        allow_hyphen_values = true,
        required_unless_present = "regexp",
        conflicts_with = "regexp",
        help = "a basic regex, as grep reads one"
    )]
    pattern: Option<String>,
    #[arg(
        short = 'e',
        long = "regexp",
        value_name = "PATTERN",
        allow_hyphen_values = true,
        help = "match this pattern; repeat for more, any of which may match"
    )]
    regexp: Vec<String>,
    #[arg(
        short = 'G',
        long = "basic-regexp",
        help = "basic regexes (the default)"
    )]
    basic: bool,
    #[arg(
        short = 'E',
        long = "extended-regexp",
        conflicts_with = "basic",
        help = "extended regexes"
    )]
    extended: bool,
    #[arg(
        short = 'F',
        long = "fixed-strings",
        conflicts_with_all = ["basic", "extended"],
        help = "fixed strings, matched literally"
    )]
    fixed: bool,
    #[arg(
        short = 'P',
        long = "perl-regexp",
        help = "refused: no Perl regexes here"
    )]
    perl: bool,
    #[arg(short, long, help = "ignore case")]
    ignore_case: bool,
    #[arg(short, long = "word-regexp", help = "match whole words only")]
    word: bool,
    #[arg(
        short = 'n',
        long = "line-number",
        help = "accepted and ignored: every match shows its id"
    )]
    line_number: bool,
}

impl Pattern {
    /// The regex matching any of the patterns; a warning on stderr for each construct GNU grep
    /// warns of.
    pub fn regex(&self) -> Result<Regex> {
        if self.perl {
            bail!("There are no Perl regexes (-P) here: use -E for an extended regex.");
        }
        let mut alts = Vec::new();
        for p in self.pattern.iter().chain(&self.regexp) {
            alts.push(match self.fixed {
                true => regex::escape(p),
                false => {
                    let (src, warnings) = translate(p, self.extended)?;
                    for w in warnings {
                        eprintln!("warning: {w}");
                    }
                    src
                }
            });
        }
        let any: Vec<String> = alts.iter().map(|a| format!("(?:{a})")).collect();
        let mut src = any.join("|");
        if self.word {
            src = format!(r"\b{{start-half}}(?:{src})\b{{end-half}}");
        }
        RegexBuilder::new(&src)
            .case_insensitive(self.ignore_case)
            .multi_line(true)
            .build()
            .map_err(|e| anyhow!("Bad pattern: {e}"))
    }

    /// The arguments, as typed.
    pub fn args(&self) -> Vec<String> {
        self.words(Clone::clone)
    }

    /// The arguments as a shell reads them, each pattern quoted.
    pub fn shell(&self) -> String {
        self.words(|p| quote(p)).join(" ")
    }

    fn words(&self, pattern: impl Fn(&String) -> String) -> Vec<String> {
        let mut a: Vec<String> = self.pattern.iter().map(&pattern).collect();
        for p in &self.regexp {
            a.extend(["-e".into(), pattern(p)]);
        }
        let flags = [
            (self.basic, "-G"),
            (self.extended, "-E"),
            (self.fixed, "-F"),
            (self.perl, "-P"),
            (self.ignore_case, "-i"),
            (self.word, "-w"),
            (self.line_number, "-n"),
        ];
        a.extend(
            flags
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, f)| f.to_string()),
        );
        a
    }
}

/// Which matches a search shows, and what around each: GNU grep's `-m`, `-c`, `-A`, `-B` and
/// `-C`. A match's neighbours are the units next to it in its source that don't match; each
/// command's help says what its unit is. The default is every match, alone.
#[derive(Args, Debug, Default)]
pub struct Shown {
    #[arg(
        short = 'm',
        long = "max-count",
        value_name = "N",
        value_parser = clap::value_parser!(u64).range(1..),
        help = "show only N matches: the newest, else the first listed"
    )]
    max: Option<u64>,
    #[arg(
        short = 'A',
        long = "after-context",
        value_name = "N",
        help = "show N neighbours after each match"
    )]
    after: Option<u64>,
    #[arg(
        short = 'B',
        long = "before-context",
        value_name = "N",
        help = "show N neighbours before each match"
    )]
    before: Option<u64>,
    #[arg(
        short = 'C',
        long,
        value_name = "N",
        default_value_t = 0,
        help = "show N neighbours before and after each match"
    )]
    context: u64,
    #[arg(short, long, help = "print only the count")]
    pub count: bool,
}

impl Shown {
    /// The neighbours to show before and after each match: `-B` and `-A`, else `-C`.
    pub fn around(&self) -> (u64, u64) {
        (
            self.before.unwrap_or(self.context),
            self.after.unwrap_or(self.context),
        )
    }

    /// Whether any neighbours are shown.
    pub fn context(&self) -> bool {
        self.around() != (0, 0)
    }

    /// How many of `hits` matches are shown: all, or at most `-m`'s.
    pub fn kept(&self, hits: usize) -> usize {
        self.max.map_or(hits, |m| hits.min(m as usize))
    }

    /// The flags, as typed.
    pub fn args(&self) -> Vec<String> {
        let mut a: Vec<String> = self.count.then(|| "-c".into()).into_iter().collect();
        let opts = [
            ("-m", self.max),
            ("-A", self.after),
            ("-B", self.before),
            ("-C", (self.context > 0).then_some(self.context)),
        ];
        for (f, v) in opts {
            if let Some(v) = v {
                a.extend([f.to_string(), v.to_string()]);
            }
        }
        a
    }
}

/// Picks each match's neighbours as a source's units go past in order: up to `-B` units that
/// don't match before it and `-A` after it, never a unit twice.
pub struct Around<T> {
    before: u64,
    after: u64,
    ring: VecDeque<(u64, T)>,
    left: u64,
}

impl<T> Around<T> {
    pub fn new(s: &Shown) -> Around<T> {
        let (before, after) = s.around();
        Around {
            before,
            after,
            ring: VecDeque::new(),
            left: 0,
        }
    }

    /// Unit `i` matches: the index of the first unit shown before it, and those units.
    pub fn hit(&mut self, i: u64) -> (u64, Vec<T>) {
        self.left = self.after;
        let first = self.ring.front().map_or(i, |&(j, _)| j);
        (first, self.ring.drain(..).map(|(_, t)| t).collect())
    }

    /// Unit `i` doesn't match: what `show` makes of it when it is shown after the last match,
    /// for the caller to add there; else nothing, and it is kept in case a match follows.
    pub fn miss(&mut self, i: u64, show: impl FnOnce() -> T) -> Option<T> {
        if self.left > 0 {
            self.left -= 1;
            return Some(show());
        }
        if self.before > 0 {
            self.ring.push_back((i, show()));
            if self.ring.len() as u64 > self.before {
                self.ring.pop_front();
            }
        }
        None
    }
}

/// The [`Shown`] that `args` give, for tests.
#[cfg(test)]
pub fn shown(args: &[&str]) -> Shown {
    use clap::Parser;
    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        shown: Shown,
    }
    Cli::parse_from(std::iter::once("grep").chain(args.iter().copied())).shown
}

/// `units`, in their source's order, cut into passages: with neighbours shown, a unit `joins`
/// the one before it reads on in the same passage; without, each unit is one.
pub fn passages<T>(units: &[T], context: bool, joins: impl Fn(&T, &T) -> bool) -> Vec<&[T]> {
    let mut out = Vec::new();
    let mut start = 0;
    for k in 1..=units.len() {
        if !(context && k < units.len() && joins(&units[k - 1], &units[k])) {
            out.push(&units[start..k]);
            start = k;
        }
    }
    out
}

/// What a grep's `--help` says after its options: that its patterns are grep's, each match is
/// a `unit`, `-A`, `-B` and `-C` count the `neighbours` it names, and its output is bounded.
pub fn help(unit: &str, neighbours: &str) -> String {
    let part = format!("{},{:03}", PART / 1000, PART % 1000);
    format!(
        "Patterns and flags mean what they mean in GNU grep. A pattern is a basic regex: \\| \\( \\) \\{{m,n\\}} \\+ \\? are operators, and a bare | ( ) {{ }} + ? matches itself; -E reads extended regexes, -F fixed strings, and -e adds a pattern. Case matters unless -i. Each match is {unit}: -m and -c count matches, and -A, -B and -C count {neighbours}. ^ and $ match at the start and end of a match's lines. Exit status: 0 when something matched, 1 when nothing did, 2 on an error.\n\nOn a terminal it prints every match. Otherwise its output is bounded: parts of at most {part} bytes, each but the last ending with the command that prints the next. Don't pipe it through head, tail or grep."
    )
}

/// Says nothing matched, and returns grep's status for that, 1.
pub fn no_match(out: &mut dyn Write) -> Result<ExitCode> {
    writeln!(out, "No match.")?;
    Ok(ExitCode::from(1))
}

/// Marks the error a grep failed on, as context, so that `ai` exits with grep's status for an
/// error, 2 ([`status`]).
#[derive(Debug)]
pub struct Trouble;

impl fmt::Display for Trouble {
    /// Nothing: `error::line` leaves an empty part out of the message.
    fn fmt(&self, _: &mut fmt::Formatter) -> fmt::Result {
        Ok(())
    }
}

/// The status `ai` exits with on error `e`: 2 for a grep's ([`Trouble`]), else 1.
pub fn status(e: &anyhow::Error) -> ExitCode {
    match e.downcast_ref::<Trouble>() {
        Some(_) => ExitCode::from(2),
        None => ExitCode::FAILURE,
    }
}

/// Characters a backslash makes literal without a warning: special in a basic regex, or, when
/// `ere`, in an extended one.
fn special(c: char, ere: bool) -> bool {
    ".[]*^$\\".contains(c) || ere && "|(){}+?".contains(c)
}

/// The length of the interval at the start of `cs`, up to and with its closing `}`: `m`, `m,`,
/// `m,n` or `,n`, given how its close is spelled; its regex-crate form.
fn interval(cs: &[char], close: &str) -> Option<(usize, String)> {
    let text: String = cs.iter().collect();
    let end = text.find(close)?;
    let body = &text[..end];
    let (lo, hi) = body.split_once(',').unwrap_or((body, body));
    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
    if body.is_empty() || !digits(lo) || !digits(hi) || lo.is_empty() && hi.is_empty() {
        return None;
    }
    let lo = if lo.is_empty() { "0" } else { lo };
    let form = match body.split_once(',') {
        None => format!("{{{lo}}}"),
        Some(_) => format!("{{{lo},{hi}}}"),
    };
    Some((body.chars().count() + close.chars().count(), form))
}

/// The bracket expression at the start of `cs`, just past its `[`, in the regex crate's syntax:
/// a backslash in it is literal, as POSIX has it, and a negated one never matches a line's end.
/// How many characters it took.
fn bracket(cs: &[char]) -> Result<(usize, String)> {
    let unmatched = "Unmatched [, [^, [:, [., or [=";
    let mut out = String::from("[");
    let mut i = 0;
    if cs.first() == Some(&'^') {
        out.push('^');
        i += 1;
    }
    let negated = i == 1;
    if cs.get(i) == Some(&']') {
        out.push_str(r"\]");
        i += 1;
    }
    loop {
        let Some(&c) = cs.get(i) else {
            bail!(unmatched)
        };
        match (c, cs.get(i + 1)) {
            (']', _) => break,
            ('[', Some(':')) => {
                let rest: String = cs[i..].iter().collect();
                let end = rest.find(":]").ok_or_else(|| anyhow!(unmatched))?;
                out.push_str(&rest[..end + 2]);
                i += rest[..end + 2].chars().count() - 1;
            }
            ('[', Some('=' | '.')) => {
                bail!("Equivalence classes and collating symbols ([= =], [. .]) aren't supported.")
            }
            ('\\' | '[' | '&' | '~', _) => out.extend(['\\', c]),
            ('-', _) if out.ends_with('-') => out.push_str(r"\-"),
            _ => out.push(c),
        }
        i += 1;
    }
    if negated {
        out.push_str(r"\n");
    }
    out.push(']');
    Ok((i + 1, out))
}

/// A pattern's token: an operator, spelled with a backslash in a basic regex and bare in an
/// extended one; a literal character; or an escape the regex crate reads as GNU grep does.
enum Token {
    Op(char),
    Lit(char),
    Raw(String),
}

/// `p`, a basic regex, or an extended one when `ere`, as GNU grep reads it, in the regex
/// crate's syntax; with what GNU grep would warn of.
fn translate(p: &str, ere: bool) -> Result<(String, Vec<String>)> {
    use Token::*;
    let cs: Vec<char> = p.chars().collect();
    let (mut out, mut warnings) = (String::new(), Vec::new());
    // Where each open group starts in `out`, and the last atom: a repetition right after a
    // repetition wraps both in a group, as the regex crate needs.
    let (mut opens, mut atom) = (Vec::new(), 0);
    // At an expression's start nothing precedes to repeat: the pattern's start, or just after
    // an opening group, an alternation, or an anchor there.
    let (mut start, mut repeated) = (true, false);
    let mut i = 0;
    while i < cs.len() {
        let (c, at_start, after_repeat) = (cs[i], start, repeated);
        (start, repeated) = (false, false);
        let token = match c {
            '\\' => {
                let Some(&e) = cs.get(i + 1) else {
                    bail!("Trailing backslash.")
                };
                i += 1;
                match e {
                    '|' | '(' | ')' | '{' | '}' | '+' | '?' if !ere => Op(e),
                    '1'..='9' => bail!("Back-references (\\{e}) aren't supported."),
                    '<' | '>' | 'b' | 'B' | 'w' | 'W' | 's' | 'S' => Raw(format!("\\{e}")),
                    '`' => Raw(r"\A".into()),
                    '\'' => Raw(r"\z".into()),
                    e => {
                        if !special(e, ere) {
                            warnings.push(format!("stray \\ before {e}"));
                        }
                        Lit(e)
                    }
                }
            }
            '|' | '(' | ')' | '{' | '}' | '+' | '?' if ere => Op(c),
            '*' | '^' | '$' | '.' | '[' => Op(c),
            c => Lit(c),
        };
        let close = if ere { "}" } else { r"\}" };
        let ends = || {
            let rest: String = cs[i + 1..].iter().collect();
            rest.is_empty() || !ere && (rest.starts_with(r"\)") || rest.starts_with(r"\|"))
        };
        let literal = |out: &mut String, c: char| out.push_str(&regex::escape(&c.to_string()));
        match token {
            Lit(l) => {
                atom = out.len();
                literal(&mut out, l);
            }
            Raw(r) => {
                atom = out.len();
                out.push_str(&r);
            }
            Op('|') => {
                out.push('|');
                start = true;
            }
            Op('(') => {
                opens.push(out.len());
                out.push('(');
                start = true;
            }
            Op(')') => match opens.pop() {
                Some(o) => {
                    atom = o;
                    out.push(')');
                }
                None if ere => {
                    atom = out.len();
                    out.push_str(r"\)");
                }
                None => bail!("Unmatched ) or \\)"),
            },
            Op('^') if ere || at_start => {
                out.push('^');
                start = true;
            }
            Op('$') if ere || ends() => out.push('$'),
            Op('.') => {
                atom = out.len();
                out.push('.');
            }
            Op('[') => {
                let (n, b) = bracket(&cs[i + 1..])?;
                atom = out.len();
                out.push_str(&b);
                i += n;
            }
            Op(r @ ('*' | '+' | '?' | '{')) if at_start => match (ere, r) {
                (true, '{') | (false, '*') => {
                    atom = out.len();
                    literal(&mut out, r);
                }
                (true, _) => warnings.push(format!("{r} at start of expression")),
                (false, _) => {
                    warnings.push(format!("stray \\ before {r}"));
                    atom = out.len();
                    literal(&mut out, r);
                }
            },
            Op('{') if ere && interval(&cs[i + 1..], close).is_none() => {
                atom = out.len();
                literal(&mut out, '{');
            }
            Op(r @ ('*' | '+' | '?' | '{')) => {
                let form = match r {
                    '{' => {
                        let Some((n, form)) = interval(&cs[i + 1..], close) else {
                            bail!("Unmatched \\{{ or invalid content of \\{{\\}}")
                        };
                        i += n;
                        form
                    }
                    r => r.to_string(),
                };
                if after_repeat {
                    out.insert_str(atom, "(?:");
                    out.push(')');
                }
                out.push_str(&form);
                repeated = true;
            }
            // A `^`, `$` or `}` where it is no operator.
            Op(o) => {
                atom = out.len();
                literal(&mut out, o);
            }
        }
        i += 1;
    }
    if !opens.is_empty() {
        bail!("Unmatched ( or \\(");
    }
    Ok((out, warnings))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Whether basic regex `p`, or extended when `ere`, matches `text`, as GNU grep 3.12 does.
    fn m(p: &str, ere: bool, text: &str) -> bool {
        let (src, _) = translate(p, ere).unwrap();
        Regex::new(&format!("(?m){src}")).unwrap().is_match(text)
    }

    fn err(p: &str, ere: bool) -> String {
        translate(p, ere).unwrap_err().to_string()
    }

    #[test]
    fn basic_regexes_match_as_gnu_grep() {
        assert!(m(r"a\|b", false, "b") && !m("a|b", false, "b") && m("a|b", false, "a|b"));
        assert!(m(r"\(ab\)\{2\}", false, "abab") && !m(r"\(ab\)\{2\}", false, "ab"));
        assert!(m("a+", false, "a+") && !m("a+", false, "aa") && m(r"a\+", false, "aa"));
        assert!(m("a?", false, "a?") && m(r"a\{,2\}", false, "a") && m(r"x\{1,\}", false, "xx"));
        assert!(m("*a", false, "*a") && !m("*a", false, "a") && m(r"\(*a\)", false, "*a"));
        assert!(m("^*a", false, "*a") && m(r"a\|*b", false, "*b") && m("a**", false, "a"));
        assert!(m("x^y", false, "x^y") && m("x$y", false, "x$y"));
        assert!(m(r"\(^a\)", false, "a") && !m(r"\(^a\)", false, "^a"));
        assert!(m(r"a\|^b", false, "b") && m(r"a$\|b", false, "a"));
        assert!(m("{", false, "{") && m("a{1", false, "a{1") && m(r"\{", false, "{"));
        assert!(m(r"\.", false, ".") && !m(r"\.", false, "x") && m(r"\*", false, "*"));
        assert!(m(r"\]", false, "]") && m(r"\/", false, "/") && m(r"\x", false, "x"));
        assert!(m(r"\d", false, "d") && !m(r"\d", false, "5"));
        assert!(m(r"\<ab\>", false, "x ab y") && !m(r"\<ab\>", false, "xaby"));
        assert!(m(r"\w\+", false, "ab") && m(r"\sa", false, " a") && m(r"\Ba", false, "ba"));
        assert!(!m(r"a\bc", false, "ac") && m("a.c", false, "abc") && !m("a.c", false, "a\nc"));
        assert!(m("^b", false, "a\nb") && m("a$", false, "a\nb"));
    }

    #[test]
    fn brackets_match_as_gnu_grep() {
        assert!(m(r"[\]", false, "\\") && m(r"[\d]", false, "d") && m(r"[\d]", false, "\\"));
        assert!(m("[]a]", false, "]") && m("[^]a]", false, "b") && !m("[^]a]", false, "]"));
        assert!(m("[[:digit:]]", false, "5") && m("[a[]", false, "[") && m("[a-c]", false, "b"));
        assert!(m("[[:alpha:]-]", false, "-") && m("[&~]", false, "~"));
        assert!(
            !m("a[^x]b", false, "a\nb"),
            "a line's end is no character of a line"
        );
    }

    #[test]
    fn extended_regexes_match_as_gnu_grep() {
        assert!(m("a|b", true, "b") && m("a+", true, "aa") && m("(ab){2}", true, "abab"));
        assert!(m(r"\(", true, "(") && m(r"\|", true, "|") && m(r"\{", true, "{"));
        assert!(m("a{1", true, "a{1") && m("a{x}", true, "a{x}") && m("a{", true, "a{"));
        assert!(m("a{1,2}", true, "aa") && m("a{,2}", true, "a") && m("{", true, "{"));
        assert!(!m("x^y", true, "x^y") && !m("x$y", true, "x$y"));
        assert!(m(")", true, ")") && m("*a", true, "a") && m("a|*b", true, "b"));
        assert!(m("a**", true, "a") && m("a+?", true, "a"));
    }

    #[test]
    fn errors_and_warnings_are_gnu_greps() {
        assert_eq!(err(r"\(a", false), r"Unmatched ( or \(");
        assert_eq!(err("(", true), r"Unmatched ( or \(");
        assert_eq!(err(r"a\)", false), r"Unmatched ) or \)");
        assert_eq!(
            err(r"a\{1", false),
            r"Unmatched \{ or invalid content of \{\}"
        );
        assert_eq!(
            err(r"a\{x\}", false),
            r"Unmatched \{ or invalid content of \{\}"
        );
        assert_eq!(err("a\\", false), "Trailing backslash.");
        assert_eq!(
            err(r"\(a\)\1", false),
            r"Back-references (\1) aren't supported."
        );
        assert_eq!(err("[a", false), "Unmatched [, [^, [:, [., or [=");
        assert!(err("[[=a=]]", false).starts_with("Equivalence classes"));
        assert_eq!(translate(r"\d", false).unwrap().1, [r"stray \ before d"]);
        assert_eq!(
            translate("*a", true).unwrap().1,
            ["* at start of expression"]
        );
        assert!(translate(r"a\|b", false).unwrap().1.is_empty());
    }
}
