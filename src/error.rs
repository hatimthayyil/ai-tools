//! Errors as `ai` reports them: one message that names every cause, and under it, for a mistake
//! at a place in a file, the lines around that place.

use std::{
    fmt,
    ops::Range,
    path::{Path, PathBuf},
};

use miette::{
    Diagnostic, LabeledSpan, MietteHandler, MietteHandlerOpts, ReportHandler, SourceCode,
    SourceSpan,
};

use crate::{file::pretty, harness::codex::rules};

/// A mistake at a place in a file, such as a bad key in a settings file: the file, its text, the
/// span of the text at fault, and what is wrong there. Its message names the file and the line;
/// on a terminal, [`render`] draws the lines around the span under it.
///
/// In a session of Codex it holds nothing of the text, nor a message that can quote it, whoever shows or
/// records it: rules may have let the command out of Codex's sandbox, and the file may be a link to one that
/// the sandbox keeps from Codex.
#[derive(Debug)]
pub struct Located {
    path: PathBuf,
    /// The line of the span.
    line: Option<usize>,
    text: String,
    span: Option<SourceSpan>,
    message: String,
}

impl Located {
    /// `message` about the bytes `span` of `text`, the text of the file at `path`; without a
    /// span, about the file as a whole.
    pub fn new(path: &Path, text: &str, span: Option<Range<usize>>, message: &str) -> Located {
        let line = span
            .as_ref()
            .map(|s| text[..s.start].matches('\n').count() + 1);
        if rules::is_in_session() {
            let kind = match text.parse::<toml::Table>() {
                Ok(_) => "ai does not take a key or value here",
                Err(_) => "this is not TOML",
            };
            return Located {
                path: path.to_path_buf(),
                line,
                text: String::new(),
                span: None,
                message: format!(
                    "{kind}. In a session of Codex ai does not show what the file holds."
                ),
            };
        }
        Located {
            path: path.to_path_buf(),
            line,
            text: text.to_string(),
            span: span.map(SourceSpan::from),
            message: message.to_string(),
        }
    }
}

impl fmt::Display for Located {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", pretty(&self.path))?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
        }
        write!(f, ": {}", self.message)
    }
}

impl std::error::Error for Located {}

impl Diagnostic for Located {
    fn source_code(&self) -> Option<&dyn SourceCode> {
        Some(&self.text)
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        let span = self.span?;
        Some(Box::new(std::iter::once(LabeledSpan::underline(span))))
    }
}

/// An error as `ai` prints it, for miette to draw: [`line()`] as its message, and under it the
/// lines of the first [`Located`] among its causes.
struct Shown(anyhow::Error);

impl Shown {
    fn located(&self) -> Option<&Located> {
        self.0.chain().find_map(|c| c.downcast_ref::<Located>())
    }
}

impl From<anyhow::Error> for Shown {
    fn from(e: anyhow::Error) -> Shown {
        Shown(e)
    }
}

impl fmt::Debug for Shown {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&line(&self.0))
    }
}

impl std::error::Error for Shown {}

impl Diagnostic for Shown {
    fn source_code(&self) -> Option<&dyn SourceCode> {
        self.located()?.source_code()
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        self.located()?.labels()
    }
}

/// `e` as `ai` writes it on stderr, ending in a newline. On a terminal, which `terminal` gives
/// miette's options for, miette draws [`Shown`]: `  × ` before [`line()`], and under it the lines
/// around a [`Located`] cause's span. Elsewhere, as where a program reads it, it is [`line()`]
/// alone.
pub fn render(e: anyhow::Error, terminal: Option<MietteHandlerOpts>) -> String {
    let shown = Shown::from(e);
    match terminal {
        Some(opts) => format!("{:?}", Drawn(opts.build(), &shown)),
        None => format!("{shown}\n"),
    }
}

/// An error as a handler draws it, for `{:?}`.
struct Drawn<'a>(MietteHandler, &'a Shown);

impl fmt::Debug for Drawn<'_> {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.debug(self.1, f)
    }
}

/// `e` followed by every cause under it, outermost first. A cause comes after a space when the
/// message before it ends a sentence, else after `: `; one whose text is already in the message
/// adds nothing and is left out. Each part is written in its alternate form, which for gix's
/// errors leaves out the source location every frame carries. A gix error holding a tree of
/// causes, whose alternate form draws that tree over many lines, gives each error of the tree as
/// a part of its own, in the order gix visits them.
pub fn line(e: &anyhow::Error) -> String {
    let mut out = String::new();
    for cause in e.chain() {
        match cause.downcast_ref::<gix::Error>() {
            Some(tree) => {
                for part in tree.iter_errors().filter(|e| !e.is::<gix::Error>()) {
                    push(&mut out, &format!("{part:#}"));
                }
            }
            None => push(&mut out, &format!("{cause:#}")),
        }
    }
    out
}

/// Adds `part` to the message `out` as [`line()`] does.
fn push(out: &mut String, part: &str) {
    let part = part.trim();
    if part.is_empty() || out.contains(part) {
        return;
    }
    if !out.is_empty() {
        out.push_str(match out.ends_with(['.', '!', '?', ':']) {
            true => " ",
            false => ": ",
        });
    }
    out.push_str(part);
}

/// Whether `e` comes from writing to a closed pipe, as when a pager quits before the output
/// ends.
pub fn broken_pipe(e: &anyhow::Error) -> bool {
    e.chain()
        .filter_map(|c| c.downcast_ref::<std::io::Error>())
        .any(|e| e.kind() == std::io::ErrorKind::BrokenPipe)
}

#[cfg(test)]
mod tests {
    use std::{fs, io};

    use anyhow::{Context, anyhow};

    use super::*;

    #[test]
    fn every_cause_follows_the_message_above_it() {
        let e = Err::<(), _>(io::Error::other("disk full"))
            .context("Cannot write the index")
            .context("Cannot commit ~/ai")
            .unwrap_err();
        assert_eq!(
            line(&e),
            "Cannot commit ~/ai: Cannot write the index: disk full"
        );
    }

    #[test]
    fn a_cause_after_a_sentence_follows_a_space() {
        let e = Err::<(), _>(anyhow!("No such file."))
            .context("Not a hook input with a prompt.")
            .unwrap_err();
        assert_eq!(line(&e), "Not a hook input with a prompt. No such file.");
    }

    #[test]
    fn a_cause_the_message_already_holds_is_left_out() {
        let e = Err::<(), _>(io::Error::other("File exists"))
            .context("File exists")
            .context("The lock is held: File exists")
            .unwrap_err();
        assert_eq!(line(&e), "The lock is held: File exists");
    }

    #[test]
    fn a_stale_ref_lock_is_told_on_one_line_naming_it() {
        let tmp = tempfile::tempdir().unwrap();
        let mut repo = gix::init(tmp.path()).unwrap();
        repo.committer_or_set_fallback("ai", "ai@localhost")
            .unwrap();
        let lock = repo.git_dir().join("refs/heads/x.lock");
        fs::create_dir_all(lock.parent().unwrap()).unwrap();
        fs::write(&lock, "").unwrap();
        let tree = gix::ObjectId::empty_tree(repo.object_hash());
        let me = repo.committer().unwrap().unwrap();
        let e = repo
            .commit_as(me, me, "refs/heads/x", "one", tree, None::<gix::ObjectId>)
            .context("Cannot commit")
            .unwrap_err();
        let l = line(&e);
        assert_eq!(l.lines().count(), 1, "{l}");
        assert!(l.starts_with("Cannot commit: "), "{l}");
        assert!(
            l.contains(&format!("The lockfile at '{}'", lock.display())),
            "{l}"
        );
        assert!(!l.contains("Message {"), "no debug forms: {l}");
        assert!(!l.contains(".rs:"), "no source locations: {l}");
    }

    /// `e` as a terminal 80 columns wide without colour shows it.
    fn drawn(e: anyhow::Error) -> String {
        let opts = MietteHandlerOpts::new()
            .force_graphical(true)
            .color(false)
            .unicode(true)
            .terminal_links(false)
            .width(80);
        render(e, Some(opts))
    }

    fn two_lines() -> anyhow::Error {
        Err::<(), _>(io::Error::other("disk full"))
            .context("Cannot commit ~/ai.\nRun `ai commit` once there is room.")
            .unwrap_err()
    }

    fn mistake() -> anyhow::Error {
        let text = "[memory]\nnote-chars = 0\n";
        anyhow::Error::new(Located::new(
            Path::new("/x/ai.toml"),
            text,
            Some(23..24),
            "memory.note-chars: must be a positive whole number",
        ))
        .context("Cannot read the settings")
    }

    #[test]
    fn an_error_is_drawn_as_its_line() {
        assert_eq!(
            drawn(two_lines()),
            "  × Cannot commit ~/ai.\n  │ Run `ai commit` once there is room. disk full\n"
        );
    }

    #[test]
    fn a_mistake_in_a_file_is_drawn_with_its_lines_under_every_cause() {
        assert_eq!(
            drawn(mistake()),
            "  × Cannot read the settings: /x/ai.toml:2: memory.note-chars: must be a\n\
             \x20 │ positive whole number\n\
             \x20  ╭─[2:15]\n\
             \x201 │ [memory]\n\
             \x202 │ note-chars = 0\n\
             \x20  ·               ─\n\
             \x20  ╰────\n"
        );
    }

    #[test]
    fn off_a_terminal_an_error_is_its_lines_alone() {
        assert_eq!(
            render(two_lines(), None),
            "Cannot commit ~/ai.\nRun `ai commit` once there is room. disk full\n"
        );
        assert_eq!(
            render(mistake(), None),
            "Cannot read the settings: /x/ai.toml:2: memory.note-chars: must be a positive \
             whole number\n"
        );
    }

    #[test]
    fn an_error_without_causes_is_its_message() {
        assert_eq!(
            line(&anyhow!("Thread dev already exists.")),
            "Thread dev already exists."
        );
    }
}
