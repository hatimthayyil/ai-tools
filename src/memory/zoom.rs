use std::{io::Write, path::Path, process::ExitCode};

use anyhow::{Result, bail};

use crate::{
    memory::{
        cli::{ME, line_id},
        meta::{Meta, dated},
        record::Message,
        served::Memory,
    },
    page,
    tree::Coord,
};

impl Memory<'_> {
    /// `ai memory zoom <id>`: line `id` of tree `tree`, or of the current one, opened two levels
    /// down: the four lines under it, or for a note the note whole. It prints all of that when `whole`, else
    /// in parts, saved in `views` and read on with `ai page`.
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
