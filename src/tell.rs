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
/// them.
pub fn gather<T>(f: impl FnOnce() -> T) -> (T, Vec<String>) {
    let outer = GATHERED.replace(Some(Vec::new()));
    let r = f();
    let told = GATHERED.replace(outer).unwrap_or_default();
    let mut lines: Vec<String> = Vec::with_capacity(told.len());
    for line in told {
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    (r, lines)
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
}
