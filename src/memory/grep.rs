use std::{io::Write, ops::Range, path::Path, process::ExitCode};

use anyhow::Result;
use clap::Args;
use regex::Regex;

use crate::{
    grep::{self, Around, Pattern, Shown, passages},
    memory::{
        meta::{Line, Meta},
        record::{Kind, Message, midnight, ts_of},
        served::{Memory, origin, who},
        store::{ME, Store},
    },
    page,
    summariser::Who,
    text::{excerpt, plural, word},
    tree::{Coord, LEVELS},
};

#[derive(Args, Debug)]
pub struct Grep {
    #[command(flatten)]
    pat: Pattern,
    #[arg(short, long, help = "also search the summaries")]
    tree: bool,
    #[arg(long, value_name = "YYYY-MM-DD", help = "only from this day on (UTC)")]
    since: Option<jiff::civil::Date>,
    #[arg(long, value_enum, help = "only messages of this kind")]
    kind: Option<Kind>,
    #[arg(long, help = "only from this store")]
    origin: Option<String>,
    #[arg(long, help = "only by this agent")]
    agent: Option<String>,
    #[arg(long, help = "only from this session")]
    session: Option<String>,
    #[arg(long, value_name = "OWNER/NAME", help = "only noted in this repo")]
    repo: Option<String>,
    #[command(flatten)]
    shown: Shown,
    #[command(flatten)]
    meta: Meta,
}

type Key = (u64, u64);

fn key(c: Coord) -> Key {
    (c.end() - 1, c.n())
}

fn detail(i: u64, m: &Message, meta: &Meta, pat: Option<&Regex>) -> Line {
    meta.line(
        Coord::leaf(i),
        std::slice::from_ref(m),
        &excerpt(&m.label(), pat),
    )
}

impl Grep {
    fn admits(&self, since: &str, ts: &str, origin: &str, who: &Who) -> bool {
        let is = |want: &Option<String>, have: &str| {
            want.as_deref().is_none_or(|w| have.eq_ignore_ascii_case(w))
        };
        ts >= since
            && is(&self.origin, origin)
            && is(&self.agent, &who.agent)
            && is(&self.session, &who.session)
    }

    fn admits_message(&self, since: &str, m: &Message) -> bool {
        let is_repo = self
            .repo
            .as_deref()
            .is_none_or(|r| m.place.repo.eq_ignore_ascii_case(r));
        self.admits(since, &m.ts, &m.origin, &m.who)
            && self.kind.is_none_or(|k| k == m.kind)
            && is_repo
    }

    fn message_only(&self) -> bool {
        self.kind.is_some() || self.repo.is_some()
    }

    /// Every argument, as typed.
    pub fn typed(&self) -> Vec<String> {
        let mut a = self.pat.args();
        a.extend(self.rest());
        a
    }

    /// The arguments but the patterns and their flags, as typed.
    fn rest(&self) -> Vec<String> {
        let mut a = Vec::new();
        let flags = [(self.tree, "-t")];
        a.extend(
            flags
                .iter()
                .filter(|(on, _)| *on)
                .map(|(_, f)| f.to_string()),
        );
        let opts = [
            ("--since", self.since.map(|d| d.to_string())),
            ("--kind", self.kind.map(|k| k.name().into())),
            ("--origin", self.origin.clone()),
            ("--agent", self.agent.clone()),
            ("--session", self.session.clone()),
            ("--repo", self.repo.clone()),
        ];
        for (f, v) in opts {
            if let Some(v) = v {
                a.extend([f.to_string(), v]);
            }
        }
        a.extend(self.shown.args());
        a.extend(self.meta.args());
        a
    }

    fn command(&self) -> String {
        let rest: String = self
            .rest()
            .iter()
            .map(|v| format!(" {}", word(v)))
            .collect();
        format!("{ME} grep {}{rest}", self.pat.shell())
    }
}

struct Unit {
    line: Coord,
    span: Option<(u64, u64)>,
    lines: Vec<Line>,
    size: u64,
}

/// Bytes `l` adds after `prev`, counting its date header when the day changes.
fn cost(prev: Option<&Line>, l: &Line) -> u64 {
    l.size(prev.is_none_or(|p| p.day != l.day))
}

impl Unit {
    /// `size` counts a header before the first line: at most one more than printed.
    fn new(line: Coord, span: Option<(u64, u64)>, lines: Vec<Line>) -> Unit {
        let size = lines
            .iter()
            .enumerate()
            .map(|(k, l)| cost(k.checked_sub(1).map(|p| &lines[p]), l))
            .sum();
        Unit {
            line,
            span,
            lines,
            size,
        }
    }

    fn key(&self) -> Key {
        key(self.line)
    }

    /// Adds `line`, message `i`, as context after the match.
    fn extend(&mut self, i: u64, line: Line) {
        self.span = self.span.map(|(lo, _)| (lo, i + 1));
        self.size += cost(self.lines.last(), &line);
        self.lines.push(line);
    }
}

/// The memory's matches, newest first: all of them when `whole`, else in parts newest first,
/// saved in `views` and read on with `ai page`.
pub fn grep(
    store: &Store,
    out: &mut dyn Write,
    g: &Grep,
    whole: bool,
    views: &Path,
) -> Result<ExitCode> {
    let s = &store.snapshot()?;
    let pat = g.pat.regex()?;
    let end = s.log_len()?;
    let since = g.since.map(midnight).unwrap_or_default();
    let mut units: Vec<Unit> = Vec::new();

    let mut around = Around::new(&g.shown);
    s.scan(end, |i, m| {
        if g.admits_message(&since, &m) && pat.is_match(&m.text) {
            let (first, mut lines) = around.hit(i);
            lines.push(detail(i, &m, &g.meta, Some(&pat)));
            units.push(Unit::new(Coord::leaf(i), Some((first, i + 1)), lines));
        } else if let Some(l) = around.miss(i, || detail(i, &m, &g.meta, None))
            && let Some(u) = units.last_mut()
        {
            u.extend(i, l);
        }
        Ok(())
    })?;

    let mut l = 1;
    while g.tree && !g.message_only() && 1u64 << l <= end {
        for (i, n) in s.level(l)?.into_iter().enumerate() {
            let c = Coord::new(l, i as u64);
            let Some(n) = n.filter(|_| c.end() <= end) else {
                continue;
            };
            if g.admits(&since, &n.ts, &n.origin, &n.who) && pat.is_match(&n.text) {
                let line = g.meta.line_at(s, c, &n.text)?;
                units.push(Unit::new(c, None, vec![line]));
            }
        }
        l += 1;
    }

    let hits = units.len() as u64;
    if hits == 0 {
        return grep::no_match(out);
    }
    let n = g.shown.kept(units.len());
    if g.shown.count {
        writeln!(out, "{}.", plural(n as u64, "match"))?;
        return Ok(ExitCode::SUCCESS);
    }
    units.sort_unstable_by_key(Unit::key);
    let kept = &units[units.len() - n..];
    let sizes: Vec<u64> = kept.iter().map(|u| u.size).collect();
    let context = g.shown.context();
    let render = |shown: Range<usize>| {
        // With context, matches whose messages adjoin form one passage, read in order; the
        // passages run newest first.
        let adjoin = |a: &Unit, b: &Unit| a.span.zip(b.span).is_some_and(|((_, e), (s, _))| s == e);
        let passages = passages(&kept[shown], context, adjoin);
        let (mut text, mut last) = (String::new(), None);
        for (k, run) in passages.iter().rev().enumerate() {
            if context && k > 0 {
                text += "--\n";
            }
            for l in run.iter().flat_map(|u| &u.lines) {
                if last.is_none_or(|p: &Line| p.day != l.day) {
                    text += &format!("{}\n", l.day);
                }
                text += &format!("{}\n", l.text);
                last = Some(l);
            }
        }
        text
    };
    page::search(out, views, &g.command(), &sizes, hits, whole, render)?;
    Ok(ExitCode::SUCCESS)
}

impl Memory<'_> {
    /// `ai memory grep`: the matches, newest first: all of them when `whole`, else in parts newest
    /// first, saved in `views` and read on with `ai page`.
    pub fn grep(
        &self,
        out: &mut dyn Write,
        g: &Grep,
        whole: bool,
        views: &Path,
    ) -> Result<ExitCode> {
        let pat = g.pat.regex()?;
        let since = g.since.map(midnight).unwrap_or_default();
        let messages = self.messages()?;
        let mut units: Vec<Unit> = Vec::new();

        let mut around = Around::new(&g.shown);
        for (i, m) in (0..).zip(&messages) {
            if g.admits_message(&since, m) && pat.is_match(&m.text) {
                let (first, mut lines) = around.hit(i);
                lines.push(detail(i, m, &g.meta, Some(&pat)));
                units.push(Unit::new(Coord::leaf(i), Some((first, i + 1)), lines));
            } else if let Some(l) = around.miss(i, || detail(i, m, &g.meta, None))
                && let Some(u) = units.last_mut()
            {
                u.extend(i, l);
            }
        }

        if g.tree && !g.message_only() {
            let end = messages.len() as u64;
            let levels = (1..LEVELS).take_while(|l| 1 << l <= end);
            let coords: Vec<Coord> = levels
                .flat_map(|l| (0..end >> l).map(move |i| Coord::new(l, i)))
                .collect();
            let lines = self.lines(None, &coords)?;
            for (c, line) in coords.into_iter().zip(lines) {
                let Some(line) = line else { continue };
                let Some(text) = line.text else { continue };
                let of = &messages[c.id() as usize..c.end() as usize];
                let (time, origin, writer) = match line.summary {
                    Some(summary) => {
                        let origin = origin(summary.origin, &summary.device);
                        (summary.time, origin, who(summary.writer))
                    }
                    // Two texts that fit on one line have no writer of their own.
                    None => (
                        line.last_time,
                        of[of.len() - 1].origin.clone(),
                        Who::default(),
                    ),
                };
                if g.admits(&since, &ts_of(time), &origin, &writer) && pat.is_match(&text) {
                    units.push(Unit::new(c, None, vec![g.meta.line(c, of, &text)]));
                }
            }
        }

        let hits = units.len() as u64;
        if hits == 0 {
            return grep::no_match(out);
        }
        let n = g.shown.kept(units.len());
        if g.shown.count {
            writeln!(out, "{}.", plural(n as u64, "match"))?;
            return Ok(ExitCode::SUCCESS);
        }
        units.sort_unstable_by_key(Unit::key);
        let kept = &units[units.len() - n..];
        let sizes: Vec<u64> = kept.iter().map(|u| u.size).collect();
        let context = g.shown.context();
        let render = |shown: Range<usize>| {
            // With context, matches whose messages adjoin form one passage, read in order; the
            // passages run newest first.
            let adjoin =
                |a: &Unit, b: &Unit| a.span.zip(b.span).is_some_and(|((_, e), (s, _))| s == e);
            let passages = passages(&kept[shown], context, adjoin);
            let (mut text, mut last) = (String::new(), None);
            for (k, run) in passages.iter().rev().enumerate() {
                if context && k > 0 {
                    text += "--\n";
                }
                for l in run.iter().flat_map(|u| &u.lines) {
                    if last.is_none_or(|p: &Line| p.day != l.day) {
                        text += &format!("{}\n", l.day);
                    }
                    text += &format!("{}\n", l.text);
                    last = Some(l);
                }
            }
            text
        };
        page::search(out, views, &g.command(), &sizes, hits, whole, render)?;
        Ok(ExitCode::SUCCESS)
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn keys_order_by_last_member_then_size() {
        let k = |l, i| key(Coord::new(l, i));
        assert!(k(1, 1) < k(2, 0) && k(0, 3) < k(1, 1));
    }
}
