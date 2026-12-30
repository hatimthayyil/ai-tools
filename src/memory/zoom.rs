use std::{io::Write, path::Path, process::ExitCode};

use anyhow::{Result, bail};

use crate::{
    memory::{
        cli::line_id,
        meta::{Meta, dated},
        record::Message,
        served::Memory,
        store::{ME, Snapshot},
        view::HIDDEN,
    },
    page,
    tree::Coord,
};

/// Line `id+n` opened two levels down: the four lines of `n/4` under it, its messages' lines
/// for `n` of 2 or 4, or for `n = 1` the message whole; each with the head `meta` gives it, under
/// their date headers. `None` when `id+n` is not a built line.
pub fn zoom(s: &Snapshot, id: u64, n: u64, meta: &Meta) -> Result<Option<String>> {
    let Some(c) = Coord::at(id, n, s.log_len()?) else {
        return Ok(None);
    };
    if c.l == 0 {
        let m = s.message(id)?;
        let label = m.label();
        let line = meta.line(c, std::slice::from_ref(&m), &label);
        return Ok(Some(dated(&[line]).join("\n")));
    }
    if s.node(c)?.is_none() {
        return Ok(None);
    }
    let l = c.l.saturating_sub(2);
    let mut lines = Vec::new();
    for k in (c.id() >> l..c.end() >> l).map(|i| Coord::new(l, i)) {
        let Some(node) = s.node(k)? else {
            return Ok(None);
        };
        let text = if node.text.is_empty() {
            HIDDEN
        } else {
            &node.text
        };
        lines.push(meta.line_at(s, k, text)?);
    }
    Ok(Some(dated(&lines).join("\n")))
}

impl Memory<'_> {
    /// `ai memory zoom <id>`: what line `id` opens into, as [`zoom`] tells it, in tree `tree` or in the
    /// current one; whole when `whole`, else in parts, saved in `views` and read on with `ai page`.
    pub fn zoom(
        &self,
        out: &mut dyn Write,
        id: &str,
        tree: Option<u64>,
        meta: &Meta,
        whole: bool,
        views: &Path,
    ) -> Result<ExitCode> {
        let c = line_id(id, u64::MAX)?;
        let lines = match c.l {
            0 => {
                let note = self.messages_of(c)?;
                let line = |m: &Message| meta.line(c, std::slice::from_ref(m), &m.label());
                note.iter().map(line).collect()
            }
            _ => {
                let l = c.l.saturating_sub(2);
                let under = (c.id() >> l..c.end() >> l).map(|i| Coord::new(l, i));
                let coords: Vec<Coord> = [c].into_iter().chain(under).collect();
                let lines = self.lines(tree, &coords)?.into_iter();
                // A line without a text is not built, and neither is one over it.
                let built = lines.map(|line| line.filter(|line| line.text.is_some()));
                let lines: Option<Vec<_>> = built.collect();
                let lines: Vec<_> = coords.into_iter().zip(lines.unwrap_or_default()).collect();
                self.printed(lines.get(1..).unwrap_or_default(), meta)?
            }
        };
        if lines.is_empty() {
            bail!("No line {id}.");
        }
        let command = format!("{ME} zoom {c}{}", meta.flags());
        page::print(out, views, &command, &dated(&lines).join("\n"), whole)?;
        Ok(ExitCode::SUCCESS)
    }
}
