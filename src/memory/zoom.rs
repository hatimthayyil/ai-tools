use anyhow::Result;

use crate::{
    memory::{
        meta::{Meta, dated},
        store::Snapshot,
        view::HIDDEN,
    },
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
