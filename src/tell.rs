//! Lines for the user beside what a command prints, such as a warning that an earlier commit of
//! `~/ai` failed. They go to stderr, unless the command [gathers](gather) them to answer with, as
//! `ai thread hook` does: a harness shows what a hook answers, and not always what it says on
//! stderr.

use std::cell::RefCell;

thread_local! {
    /// What the [`gather`] that runs on this thread has gathered; `None` while none runs.
    static GATHERED: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

/// Tells the user `line`: on stderr, or, while a [`gather`] runs on this thread, into what it
/// gathers.
pub fn tell(line: impl Into<String>) {
    let line = line.into();
    let printed = GATHERED.with_borrow_mut(|gathered| match gathered {
        Some(lines) => {
            lines.push(line);
            None
        }
        None => Some(line),
    });
    if let Some(line) = printed {
        eprintln!("{line}");
    }
}

/// Runs `f`, and returns what it returned with the lines it told on this thread instead of
/// printing them: in the order told, each once. A gather that runs around this one gets none of
/// them. If `f` panics, the lines gathered so far go to stderr as the panic unwinds, as they
/// would have without the gather, and the gather around this one is collecting again.
pub fn gather<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    let mut guard = Restore {
        outer: Some(GATHERED.replace(Some(Vec::new()))),
    };
    let r = f();
    (r, once(guard.finish()))
}

/// Puts back the collector a [`gather`] replaced, when it ends: by [`Restore::finish`] on the
/// way out, or, on a panic, by dropping, which also prints what the gather had gathered.
struct Restore {
    /// The collector to put back; `None` once it is.
    outer: Option<Option<Vec<String>>>,
}

impl Restore {
    /// Puts the collector back, and returns what this gather gathered.
    fn finish(&mut self) -> Vec<String> {
        let outer = self.outer.take().unwrap_or_default();
        GATHERED.replace(outer).unwrap_or_default()
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        if self.outer.is_some() {
            let told = once(self.finish());
            write_lines(&mut std::io::stderr(), &told);
        }
    }
}

/// `lines` without a line already in them.
fn once(lines: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    for line in lines {
        if !kept.contains(&line) {
            kept.push(line);
        }
    }
    kept
}

/// Writes `lines` to `out`, one on each line. A failure to write is passed over: this runs while
/// a panic unwinds, where a second panic would abort the process.
fn write_lines(out: &mut impl std::io::Write, lines: &[String]) {
    for line in lines {
        if writeln!(out, "{line}").is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gather_keeps_what_is_told_inside_it_once_in_order() {
        let ((), told) = gather(|| {
            tell("one");
            tell("two");
            tell("one");
        });
        assert_eq!(told, ["one", "two"]);
        let ((), told) = gather(|| {});
        assert_eq!(told, Vec::<String>::new());
    }

    #[test]
    fn a_gather_inside_another_keeps_its_own_lines() {
        let (inner, outer) = gather(|| {
            tell("before");
            let ((), inner) = gather(|| tell("inside"));
            tell("after");
            inner
        });
        assert_eq!(inner, ["inside"]);
        assert_eq!(outer, ["before", "after"]);
    }

    #[test]
    fn a_gather_that_panics_leaves_the_gather_around_it_collecting() {
        let (collected, outer) = gather(|| {
            tell("before");
            let panicked = std::panic::catch_unwind(|| {
                gather(|| {
                    tell("inside");
                    panic!("the hook panicked");
                })
            });
            tell("after");
            panicked.is_err()
        });
        assert!(collected);
        assert_eq!(outer, ["before", "after"]);
        let ((), told) = gather(|| {});
        assert_eq!(told, Vec::<String>::new());
    }

    #[test]
    fn a_gather_that_panics_leaves_no_collector_on_the_thread() {
        let panicked = std::panic::catch_unwind(|| gather(|| panic!("the hook panicked")));
        assert!(panicked.is_err());
        assert!(GATHERED.with_borrow(Option::is_none));
    }

    #[test]
    fn lines_are_written_one_on_each_line() {
        let mut out = Vec::new();
        write_lines(&mut out, &["one".to_string(), "two".to_string()]);
        assert_eq!(String::from_utf8(out).unwrap(), "one\ntwo\n");
    }
}
