//! `ai init`: sets up what ai needs and does not have yet, each step skipped when it is done
//! already, in order: the user's memory, the harness a thread's first session starts in, and the
//! current directory as a project. Each step says what it did on a line of its own.

use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    path::Path,
    process::ExitCode,
};

use anyhow::{Context, Result, bail};
use clap_complete::ArgValueCandidates;

use crate::{
    file::pretty,
    harness::Harness,
    memory::{self, Init, Site, Store},
    project::Project,
    prompt,
    settings::Settings,
    settings_file::{FILE, Homes},
    text::plural,
    thread::{complete, user_harness, write_user_harness},
};

/// `ai init`.
#[derive(clap::Args)]
pub struct Cli {
    #[arg(
        long,
        help = "the harness a thread's first session starts in, written to ~/.ai/ai.toml without asking",
        add = ArgValueCandidates::new(complete::harnesses)
    )]
    harness: Option<Harness>,
}

/// Asks which of the harnesses it is given a thread's first session starts in; `None` when the
/// user chooses none.
type Ask<'a> = &'a dyn Fn(&[Harness]) -> Result<Option<Harness>>;

impl Cli {
    /// Sets up the user's homes from the current directory, printing a line per step. It asks
    /// for the harness only where stdin and stderr are a terminal.
    pub fn exec(self) -> Result<ExitCode> {
        let cwd = env::current_dir().context("Cannot read the current directory.")?;
        let homes = Homes::user()?;
        let file = pretty(&homes.settings());
        let ask = move |found: &[Harness]| -> Result<Option<Harness>> {
            let names: Vec<&str> = found.iter().map(|h| h.name()).collect();
            let picked = prompt::select(
                &format!(
                    "Which harness does a thread's first session start in? It is written to {file}"
                ),
                &names,
            )?;
            Ok(picked.map(|i| found[i]))
        };
        let terminal = io::stdin().is_terminal() && io::stderr().is_terminal();
        let ask: Option<Ask> = terminal.then_some(&ask);
        let mut out = io::stdout().lock();
        run(&homes, &cwd, self.harness, ask, &on_path, &mut out)?;
        Ok(ExitCode::SUCCESS)
    }
}

/// The steps, in `cwd` on `homes`; `flag` is `--harness`, `ask` asks for a harness where there
/// is a terminal, and `on_path` tells whether a harness's program is on `PATH`.
///
/// What can be refused without a write is refused before the first step: a `flag` ai cannot
/// start, settings that do not read, and what the project step would refuse. Each step's line
/// is written to `out` as the step ends, and the memory's instructions straight after the
/// memory's line, so a later step that fails, or a Ctrl-C at the question, loses neither. A
/// write to `out` that fails stops no step: once all have run, its error is returned.
fn run(
    homes: &Homes,
    cwd: &Path,
    flag: Option<Harness>,
    ask: Option<Ask>,
    on_path: &dyn Fn(Harness) -> bool,
    out: &mut dyn Write,
) -> Result<()> {
    if let Some(h) = flag
        && h.adapter().launcher().is_none()
    {
        bail!(
            "ai cannot start {h} sessions yet, so a thread's first session cannot start in it. \
             Choose one it can start: {}",
            choices()
        );
    }
    let cfg = memory::Config::read(&Settings::find(homes, cwd))?;
    let skipped = project_skipped(homes, cwd)?;
    let mut out = Lines { out, failed: None };
    let (line, block) = memory_step(homes, &|site| Init.apply(site))?;
    out.put(&format!("{line}\n"));
    if block {
        out.put(&format!(
            "\nPaste this at the top of your agent's AGENTS.md (or CLAUDE.md):\n\n{}\n\n",
            memory::instructions(&cfg)
        ));
    }
    out.put(&format!("{}\n", harness_step(homes, flag, ask, on_path)?));
    let line = match skipped {
        Some(line) => line,
        None => project_step(homes, cwd)?,
    };
    out.put(&format!("{line}\n"));
    match out.failed {
        Some(e) => Err(e.into()),
        None => Ok(()),
    }
}

/// Where [`run`] writes its lines, holding the first error a write gave.
struct Lines<'a> {
    out: &'a mut dyn Write,
    failed: Option<io::Error>,
}

impl Lines<'_> {
    /// Writes `text` and flushes it, unless a write has failed already.
    fn put(&mut self, text: &str) {
        if self.failed.is_none()
            && let Err(e) = self
                .out
                .write_all(text.as_bytes())
                .and_then(|()| self.out.flush())
        {
            self.failed = Some(e);
        }
    }
}

/// Sets up the memory unless this machine has it, with `init`, which is [`Init`] but in a test:
/// its line, and whether to print the memory's instructions, as when the memory is new here,
/// created or cloned with `~/ai`.
///
/// A memory not new to this init is set up on this machine only where its record was here
/// before this init and this machine's files were not. One whose record was not here was made
/// by another init on this machine beside this one, which made it new and printed the
/// instructions: this init found it. The record is looked at first, as an init makes it before
/// this machine's files.
fn memory_step(
    homes: &Homes,
    init: &dyn Fn(&Site) -> Result<(Store, bool)>,
) -> Result<(String, bool)> {
    let site = Site(homes.clone());
    let cloned = site.holds_record()? && !site.dir().is_dir();
    let (s, fresh) = init(&site)?;
    if fresh {
        return Ok((format!("Memory: created {site}."), true));
    }
    let n = plural(s.snapshot()?.log_len()?, "message");
    Ok(match cloned {
        false => (format!("Memory: {site}, {n}."), false),
        true => (
            format!("Memory: {site}, {n}, set up on this machine."),
            true,
        ),
    })
}

/// The harnesses ai can start a session in.
fn runnable() -> Vec<Harness> {
    Harness::ALL
        .into_iter()
        .filter(|h| h.adapter().launcher().is_some())
        .collect()
}

/// `ai init --harness <name>` for each harness ai can start, as a line offers them.
fn choices() -> String {
    runnable()
        .iter()
        .map(|h| format!("ai init --harness {h}"))
        .collect::<Vec<_>>()
        .join(" or ")
}

/// Writes `[thread] harness` into the user's `ai.toml`: `flag`, else, while the file sets none,
/// the one `ask` gets of those on `PATH`. Without `flag` a harness the file sets is kept, even
/// one this ai does not know; without a terminal to ask on, the step is skipped. Its line.
fn harness_step(
    homes: &Homes,
    flag: Option<Harness>,
    ask: Option<Ask>,
    on_path: &dyn Fn(Harness) -> bool,
) -> Result<String> {
    let file = pretty(&homes.settings());
    let set = user_harness(homes)?;
    let known = set.as_deref().and_then(|n| n.parse::<Harness>().ok());
    let chosen = match (flag, known, set.as_deref(), ask) {
        (Some(h), Some(k), _, _) if h == k => return Ok(format!("Harness: {h}, as {file} sets.")),
        (Some(h), ..) => h,
        (None, Some(k), ..) if k.adapter().launcher().is_none() => {
            return Ok(format!(
                "Harness: {k}, as {file} sets, but ai cannot start {k} sessions yet, so a \
                 thread's first session needs --harness. Choose one it can start with {}.",
                choices()
            ));
        }
        (None, Some(k), ..) => return Ok(format!("Harness: {k}, as {file} sets.")),
        (None, None, Some(name), _) => {
            return Ok(format!(
                "Harness: {name}, as {file} sets, a harness this ai does not know; kept. Choose \
                 another with {}.",
                choices()
            ));
        }
        (None, None, None, None) => {
            return Ok(format!(
                "Harness: not chosen, as there is no terminal to ask on; until one is \
                 chosen, a thread's first session needs --harness. Choose one with {}.",
                choices()
            ));
        }
        (None, None, None, Some(ask)) => {
            let found: Vec<Harness> = runnable().into_iter().filter(|h| on_path(*h)).collect();
            if found.is_empty() {
                return Ok(format!(
                    "Harness: not chosen, as no harness ai can start is on PATH ({}). Install \
                     one and run ai init again, or choose one with {}.",
                    runnable()
                        .iter()
                        .map(|h| h.name())
                        .collect::<Vec<_>>()
                        .join(" or "),
                    choices()
                ));
            }
            match ask(&found)? {
                Some(h) => h,
                None => {
                    return Ok(format!(
                        "Harness: not chosen. Choose one with {}.",
                        choices()
                    ));
                }
            }
        }
    };
    write_user_harness(homes, chosen)?;
    Ok(match set {
        Some(old) if old != chosen.name() => {
            format!("Harness: {chosen}, written to {file} in place of {old}.")
        }
        _ => format!("Harness: {chosen}, written to {file}."),
    })
}

/// Whether the program of `h`, named as the harness is, is a file on `PATH` that may run.
fn on_path(h: Harness) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Some(path) = env::var_os("PATH") else {
        return false;
    };
    env::split_paths(&path).any(|d| {
        fs::metadata(d.join(h.name()))
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
}

/// The line of the project step when it is skipped in `cwd`: in the user's home, in `~/ai` or
/// `~/.ai`, and anywhere but the top directory of a git checkout or one holding an `ai.toml`.
/// `None` when the step will make `cwd` a project, or make sure it is one, after refusing what
/// that would refuse ([`Project::check_init`]). Nothing is written.
fn project_skipped(homes: &Homes, cwd: &Path) -> Result<Option<String>> {
    let at = pretty(cwd);
    if same(cwd, &homes.home) {
        return Ok(Some(
            "Project: skipped, as this is your home directory.".into(),
        ));
    }
    if within(cwd, &homes.repo) || within(cwd, &homes.machine) {
        return Ok(Some(format!(
            "Project: skipped, as {at} holds ai's own files."
        )));
    }
    if !cwd.join(FILE).is_file() && !cwd.join(".git").exists() {
        return Ok(Some(match Project::find(homes, cwd)? {
            Some(p) => format!(
                "Project: skipped, as {at} is in the project {}, at {}.",
                p.name,
                pretty(&p.dir)
            ),
            None => format!(
                "Project: skipped, as {at} is not the top directory of a git checkout and holds \
                 no {FILE}. To make it a project, run git init or create an empty {FILE} in it, \
                 then ai init again."
            ),
        }));
    }
    Project::check_init(cwd, homes)?;
    Ok(None)
}

/// Makes `cwd` a project, or makes sure it is one, where [`project_skipped`] skips nothing. Its
/// line.
fn project_step(homes: &Homes, cwd: &Path) -> Result<String> {
    let at = pretty(cwd);
    let toml = cwd.join(FILE);
    let had = Project::at(&toml)?.is_some();
    let p = Project::init_in(cwd, homes)?;
    Ok(match had {
        true => format!("Project: {}, {}, at {at}.", p.name, p.id),
        false => format!("Project: made {at} the project {}, {}.", p.name, p.id),
    })
}

/// Whether `a` and `b` are the same directory.
fn same(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (fs::canonicalize(a), fs::canonicalize(b)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// Whether `dir` is `top` or inside it.
fn within(dir: &Path, top: &Path) -> bool {
    let canon = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    dir.starts_with(top) || canon(dir).starts_with(canon(top))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::testing::waiting_for;

    /// A home of its own, its user's `ai.toml` holding `toml` when given.
    fn home(toml: Option<&str>) -> (tempfile::TempDir, Homes) {
        let tmp = tempfile::TempDir::new().unwrap();
        let homes = Homes::at(tmp.path());
        if let Some(t) = toml {
            fs::create_dir_all(&homes.machine).unwrap();
            fs::write(homes.settings(), t).unwrap();
        }
        (tmp, homes)
    }

    fn settings(homes: &Homes) -> String {
        fs::read_to_string(homes.settings()).unwrap()
    }

    /// An init that finds no memory, and loses the race to make it to another init on this
    /// machine, says it found the memory and prints no instructions: the memory is not one
    /// taken up from another machine. The other init runs between this one's looks and its
    /// [`Init`], writing what an init writes first: `~/ai` and the format file.
    #[test]
    fn an_init_another_beats_to_the_memory_says_it_found_it() {
        let (_tmp, homes) = home(None);
        let site = Site(homes.clone());
        let (line, block) = memory_step(&homes, &|site| {
            crate::repo::ensure(&homes.repo)?;
            fs::create_dir_all(site.root())?;
            fs::write(site.root().join("format"), "4\n")?;
            Init.apply(site)
        })
        .unwrap();
        assert_eq!(
            (line, block),
            (format!("Memory: {site}, 0 messages."), false)
        );
    }

    /// Of two inits at once in a new project, the one that makes it says so, and the other says it
    /// found it. The lock an init claims the project's folder under is held until both wait for it.
    #[test]
    fn of_two_inits_at_once_one_says_it_made_the_project() {
        let (tmp, homes) = home(None);
        let work = tmp.path().join("work");
        fs::create_dir(&work).unwrap();
        crate::repo::ensure(&homes.repo).unwrap();
        let commits = crate::repo::git_dir(&homes.repo).join("ai-commit.lock");
        let turn = crate::repo::lock(&homes.repo).unwrap();
        let (minted, said) = std::thread::scope(|s| {
            let step = || project_step(&homes, &work);
            let steps = [s.spawn(step), s.spawn(step)];
            waiting_for(&commits, 2);
            let minted = work.join(FILE).exists();
            drop(turn);
            (minted, steps.map(|s| s.join().unwrap()))
        });
        assert!(!minted, "an init minted an id before its turn");
        let mut said = said.map(|line| line.unwrap());
        said.sort();
        let id = Project::find(&homes, &work).unwrap().unwrap().id;
        let at = pretty(&work);
        assert_eq!(
            said,
            [
                format!("Project: made {at} the project work, {id}."),
                format!("Project: work, {id}, at {at}."),
            ]
        );
    }

    /// On a terminal it offers the harnesses ai can start that are on `PATH`, and writes the
    /// one chosen into `[thread]`, keeping what the file holds.
    #[test]
    fn the_harness_asked_for_is_written_into_the_users_file() {
        let (_tmp, homes) = home(Some("# mine\n[thread]\ndefault = \"dev\"\n"));
        let offered = std::cell::RefCell::new(Vec::new());
        let ask = |found: &[Harness]| {
            offered.replace(found.to_vec());
            Ok(Some(found[0]))
        };
        let line = harness_step(&homes, None, Some(&ask), &|_| true).unwrap();
        assert_eq!(
            line,
            format!("Harness: claude, written to {}.", pretty(&homes.settings()))
        );
        assert_eq!(
            *offered.borrow(),
            [Harness::Claude],
            "Codex: ai cannot start it"
        );
        assert_eq!(
            settings(&homes),
            "# mine\n[thread]\ndefault = \"dev\"\nharness = \"claude\"\n"
        );

        let asked = |_: &[Harness]| -> Result<Option<Harness>> { panic!("asked again") };
        let line = harness_step(&homes, None, Some(&asked), &|_| true).unwrap();
        assert_eq!(
            line,
            format!("Harness: claude, as {} sets.", pretty(&homes.settings()))
        );
    }

    /// With none on `PATH`, or none chosen, nothing is written, and the line says how to choose.
    #[test]
    fn no_harness_found_or_chosen_writes_nothing() {
        let (_tmp, homes) = home(None);
        let never = |_: &[Harness]| -> Result<Option<Harness>> { panic!("asked") };
        let line = harness_step(&homes, None, Some(&never), &|_| false).unwrap();
        assert!(
            line.contains("no harness ai can start is on PATH (claude)"),
            "{line}"
        );
        let none = |_: &[Harness]| Ok(None);
        let line = harness_step(&homes, None, Some(&none), &|_| true).unwrap();
        assert_eq!(
            line,
            "Harness: not chosen. Choose one with ai init --harness claude."
        );
        assert!(!homes.settings().exists());
    }

    /// `--harness` writes without asking, over a name the file already sets.
    #[test]
    fn the_flag_replaces_the_harness_the_file_sets() {
        let (_tmp, homes) = home(Some("[thread]\nharness = \"pi\"\n"));
        let line = harness_step(&homes, None, None, &|_| true).unwrap();
        assert!(line.starts_with("Harness: pi, as "), "{line}");
        let line = harness_step(&homes, Some(Harness::Claude), None, &|_| false).unwrap();
        assert!(line.ends_with(" in place of pi."), "{line}");
        assert_eq!(settings(&homes), "[thread]\nharness = \"claude\"\n");
    }

    /// A harness written in place of another keeps the comment beside the old one, and the file
    /// keeps its permissions.
    #[test]
    fn the_harness_written_keeps_the_files_comments_and_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let text = "# mine\n[thread]\nharness = \"pi\"   # my pick\ndefault = \"dev\"\n";
        let (_tmp, homes) = home(Some(text));
        let mode = || fs::metadata(homes.settings()).unwrap().permissions().mode() & 0o7777;
        fs::set_permissions(homes.settings(), fs::Permissions::from_mode(0o644)).unwrap();
        harness_step(&homes, Some(Harness::Claude), None, &|_| true).unwrap();
        assert_eq!(
            settings(&homes),
            "# mine\n[thread]\nharness = \"claude\"   # my pick\ndefault = \"dev\"\n"
        );
        assert_eq!(mode(), 0o644);
    }

    /// A harness the file sets that ai cannot start is kept, and the line says a thread's first
    /// session needs `--harness` until one it can start is chosen.
    #[test]
    fn a_harness_the_file_sets_that_ai_cannot_start_is_kept_and_told_of() {
        let (_tmp, homes) = home(Some("[thread]\nharness = \"codex\"\n"));
        let asked = |_: &[Harness]| -> Result<Option<Harness>> { panic!("asked") };
        let line = harness_step(&homes, None, Some(&asked), &|_| true).unwrap();
        assert_eq!(
            line,
            format!(
                "Harness: codex, as {} sets, but ai cannot start codex sessions yet, so a \
                 thread's first session needs --harness. Choose one it can start with ai init \
                 --harness claude.",
                pretty(&homes.settings())
            )
        );
        assert_eq!(settings(&homes), "[thread]\nharness = \"codex\"\n");
    }
}
