//! The binary tree of summaries that the memory and each thread build over a sequence of leaves,
//! the memory's messages or a thread's turns: the coordinate of a node, and the nodes over a
//! range of leaves.

use std::fmt;

/// Levels a tree can hold: a count of leaves fits in 64 bits.
pub const LEVELS: u32 = 64;

/// Node `(l, i)`: leaves `[i·2^l, (i+1)·2^l)`, printed `id+n`, a leaf as a bare `id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Coord {
    pub l: u32,
    pub i: u64,
}

impl Coord {
    /// The node at level `l`, index `i`.
    pub fn new(l: u32, i: u64) -> Coord {
        Coord { l, i }
    }

    /// Leaf `i`.
    pub fn leaf(i: u64) -> Coord {
        Coord { l: 0, i }
    }

    /// Its first leaf.
    pub fn id(self) -> u64 {
        self.i << self.l
    }

    /// How many leaves it spans.
    pub fn n(self) -> u64 {
        1 << self.l
    }

    /// The leaf just past its span.
    pub fn end(self) -> u64 {
        self.id() + self.n()
    }

    /// The node one level up whose span holds it.
    pub fn parent(self) -> Coord {
        Coord::new(self.l + 1, self.i / 2)
    }

    /// Its two halves, one level down; not for a leaf.
    pub fn children(self) -> [Coord; 2] {
        let l = self.l - 1;
        [Coord::new(l, 2 * self.i), Coord::new(l, 2 * self.i + 1)]
    }

    /// The node `id+n` names, if it is one within `t` leaves.
    pub fn at(id: u64, n: u64, t: u64) -> Option<Coord> {
        let ok = n.is_power_of_two() && id.is_multiple_of(n) && id.checked_add(n)? <= t;
        ok.then(|| Coord::new(n.trailing_zeros(), id / n))
    }

    /// `id+n`, or a bare `id` for `id+1`.
    pub fn parse(s: &str) -> Option<(u64, u64)> {
        let (id, n) = s.split_once('+').unwrap_or((s, "1"));
        let num = |p: &str| {
            p.bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| p.parse().ok())
                .flatten()
        };
        Some((num(id)?, num(n)?))
    }
}

impl fmt::Display for Coord {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self.l {
            0 => write!(f, "{}", self.i),
            _ => write!(f, "{}+{}", self.id(), self.n()),
        }
    }
}

/// Every node whose span overlaps leaves `[a, b)` of a tree over `t` leaves: the leaves, then
/// the summaries above them.
pub fn overlapping(a: u64, b: u64, t: u64) -> Vec<Coord> {
    let mut out = Vec::new();
    for l in 0..LEVELS {
        if 1u64 << l > t {
            break;
        }
        for i in (a >> l)..=((b - 1) >> l) {
            out.push(Coord::new(l, i));
        }
    }
    out
}

/// The summaries that cover `c` in a tree over `t` leaves, lowest first.
pub fn ancestors(c: Coord, t: u64) -> Vec<Coord> {
    let mut out = Vec::new();
    let mut p = c.parent();
    while p.end() <= t {
        out.push(p);
        p = p.parent();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addressing() {
        let c = Coord::new(3, 273);
        assert_eq!((c.id(), c.n(), c.end()), (2184, 8, 2192));
        assert_eq!(c.to_string(), "2184+8");
        assert_eq!(Coord::at(2184, 8, 2192), Some(c));
        assert_eq!(Coord::at(2184, 8, 2191), None);
        assert_eq!(Coord::at(2180, 8, 9999), None);
        assert_eq!(Coord::at(6, 3, 9999), None);
        assert_eq!(Coord::at(6, 0, 9999), None);
        assert_eq!(Coord::at(7, 1, 8), Some(Coord::leaf(7)));
        assert_eq!(Coord::leaf(7).to_string(), "7");
        assert_eq!(c.children(), [Coord::new(2, 546), Coord::new(2, 547)]);
        assert_eq!(c.parent(), Coord::new(4, 136));
        assert_eq!(Coord::parse("2184+8"), Some((2184, 8)));
        assert_eq!(Coord::parse("7"), Some((7, 1)));
        for bad in ["", "+1", "1+", "-1+2", "a+b", "1+2+3"] {
            assert_eq!(Coord::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn ranges_mark_the_notes_and_the_summaries_above_them() {
        assert_eq!(
            overlapping(5, 10, 16),
            [
                Coord::leaf(5),
                Coord::leaf(6),
                Coord::leaf(7),
                Coord::leaf(8),
                Coord::leaf(9),
                Coord::new(1, 2),
                Coord::new(1, 3),
                Coord::new(1, 4),
                Coord::new(2, 1),
                Coord::new(2, 2),
                Coord::new(3, 0),
                Coord::new(3, 1),
                Coord::new(4, 0),
            ]
        );
        assert_eq!(
            overlapping(5, 6, 6),
            [Coord::leaf(5), Coord::new(1, 2), Coord::new(2, 1)]
        );
        assert_eq!(
            ancestors(Coord::leaf(5), 16),
            [
                Coord::new(1, 2),
                Coord::new(2, 1),
                Coord::new(3, 0),
                Coord::new(4, 0)
            ]
        );
        assert_eq!(ancestors(Coord::leaf(5), 6), [Coord::new(1, 2)]);
    }
}
