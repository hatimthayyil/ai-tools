//! `ai init`: sets up what ai needs and does not have yet, each step skipped when it is done
//! already, in order: the user's memory, the harness a thread's first session starts in, the current
//! directory as a project, and the rules that let Codex run commands of ai outside its sandbox. Each step
//! says what it did on a line of its own.

mod codex;

use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use anyhow::{Context, Result, bail};
use clap_complete::ArgValueCandidates;

use crate::{
    error,
    file::{AtPath, pretty},
    harness::{Harness, only_claude},
    memory,
    project::Project,
    prompt, repo,
    settings::Settings,
    settings_file::{FILE, Homes, same},
    thread::{complete, user_harness, write_user_harness},
};

/// `ai init`.
#[derive(clap::Args)]
pub struct Cli {
    #[arg(
        long,
        help = "the harness a thread's first session starts in, claude only, written to ~/.ai/ai.toml in place of one it names",
        value_parser = only_claude,
        add = ArgValueCandidates::new(complete::claude)
    )]
    harness: Option<Harness>,
}

impl Cli {
    /// Sets up the user's homes from the current directory, printing a line per step. It asks
    /// only where stdin and stderr are a terminal.
    pub fn exec(self) -> Result<ExitCode> {
        let cwd = env::current_dir().context("Cannot read the current directory.")?;
        let homes = Homes::user()?;
        let terminal = io::stdin().is_terminal() && io::stderr().is_terminal();
        // On stderr like the question, so that a redirected stdout hides nothing that is agreed to.
        let agree = |text: &str, question: &str| {
            eprintln!("\n{text}");
            prompt::agree(question)
        };
        let agree: Option<codex::Agree> = terminal.then_some(&agree);
        let mut out = io::stdout().lock();
        run(&homes, &cwd, self.harness, agree, &on_path, &mut out)?;
        Ok(ExitCode::SUCCESS)
    }
}

/// The steps, in `cwd` on `homes`; `flag` is `--harness`, `agree` shows Codex's rules and asks for a yes
/// where there is a terminal, and `on_path` tells whether a harness's program is on `PATH`.
///
/// What can be refused without a write is refused before the first step: a `flag` that is not Claude
/// Code, settings that do not read, and what the project step would refuse. Each step's line
/// is written to `out` as the step ends, and the memory's instructions straight after the
/// memory's line, so a later step that fails, or a Ctrl-C at the question, loses neither. A
/// write to `out` that fails stops no step: once all have run, its error is returned.
fn run(
    homes: &Homes,
    cwd: &Path,
    flag: Option<Harness>,
    agree: Option<codex::Agree>,
    on_path: &dyn Fn(Harness) -> bool,
    out: &mut dyn Write,
) -> Result<()> {
    if let Some(h) = flag
        && h != Harness::Claude
    {
        bail!(
            "ai thread resume runs Claude Code sessions only, so a thread's first session cannot \
             start in {h}. Choose Claude Code: {CHOOSE}"
        );
    }
    let cfg = memory::Config::read(&Settings::find(homes, cwd))?;
    let skipped = project_skipped(homes, cwd)?;
    let mut out = Lines { out, failed: None };
    let (line, block) = memory_step(homes)?;
    out.put(&format!("{line}\n"));
    if block {
        out.put(&format!(
            "\nPaste this at the top of your agent's AGENTS.md (or CLAUDE.md):\n\n{}\n\n",
            memory::instructions(&cfg)
        ));
    }
    let (is_terminal, has_claude) = (agree.is_some(), on_path(Harness::Claude));
    let line = harness_step(homes, flag, is_terminal, has_claude)?;
    out.put(&format!("{line}\n"));
    let line = match skipped {
        Some(line) => line,
        None => project_step(homes, cwd)?,
    };
    out.put(&format!("{line}\n"));
    if on_path(Harness::Codex) {
        let line = codex::step(homes, cwd, agree)?;
        out.put(&format!("{line}\n"));
    }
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

/// Makes the user's repository, `~/ai`, and this machine's folder of the memory's logs, unless they are there:
/// its line, and whether to print the memory's instructions, as when one of the two was missing. The memory
/// itself is the server's, which makes it.
fn memory_step(homes: &Homes) -> Result<(String, bool)> {
    let dir = memory::dir(homes);
    let is_new = !dir.is_dir() || !repo::exists(&homes.repo);
    repo::ensure(&homes.repo)?;
    fs::create_dir_all(&dir).at(&dir)?;
    Ok(match is_new {
        true => ("Memory: set up.".to_owned(), true),
        false => ("Memory: set up already.".to_owned(), false),
    })
}

/// The command that writes the harness threads can start in, as a line offers it.
const CHOOSE: &str = "ai init --harness claude";

/// Writes `[thread] harness` into the user's `ai.toml`: `flag`, else, on a terminal and while the file
/// sets none, Claude Code if the machine `has_claude`. Without `flag` a harness the file sets is kept,
/// even one this ai does not know. Its line, which also tells of a write that failed: that is an error
/// only if `flag` asked for it.
fn harness_step(
    homes: &Homes,
    flag: Option<Harness>,
    is_terminal: bool,
    has_claude: bool,
) -> Result<String> {
    let file = pretty(&homes.settings());
    let set = user_harness(homes)?;
    let known = set.as_deref().and_then(|n| n.parse::<Harness>().ok());
    let chosen = match (flag, known, set.as_deref()) {
        (Some(h), Some(k), _) if h == k => return Ok(format!("Harness: {h}, as {file} sets.")),
        (Some(h), ..) => h,
        (None, Some(k), ..) if k != Harness::Claude => {
            return Ok(format!(
                "Harness: {k}, as {file} sets, but ai thread resume runs Claude Code sessions only, \
                 so a thread's first session needs --harness claude. Choose Claude Code with \
                 {CHOOSE}."
            ));
        }
        (None, Some(k), ..) => return Ok(format!("Harness: {k}, as {file} sets.")),
        (None, None, Some(name)) => {
            return Ok(format!(
                "Harness: {name}, as {file} sets, a harness this ai does not know; kept. Choose \
                 another with {CHOOSE}."
            ));
        }
        (None, None, None) if !is_terminal => {
            return Ok(format!(
                "Harness: not chosen, as there is no terminal to ask on; until one is chosen, a \
                 thread's first session needs --harness. Choose one with {CHOOSE}."
            ));
        }
        (None, None, None) if !has_claude => {
            return Ok(format!(
                "Harness: not chosen, as claude is not on PATH. Install Claude Code and run ai \
                 init again, or choose it with {CHOOSE}."
            ));
        }
        (None, None, None) => Harness::Claude,
    };
    match write_user_harness(homes, chosen) {
        Err(why) if flag.is_none() => {
            return Ok(format!(
                "Harness: {chosen} could not be written to {file}. {} Until the file names it, a \
                 thread's first session needs --harness {chosen}.",
                error::line(&why)
            ));
        }
        written => written?,
    }
    Ok(match set {
        Some(old) if old != chosen.name() => {
            format!("Harness: {chosen}, written to {file} in place of {old}.")
        }
        _ => format!("Harness: {chosen}, written to {file}."),
    })
}

/// Whether the program of `h`, named as the harness is, is a file on `PATH` that may run.
fn on_path(h: Harness) -> bool {
    programs(h.name()).next().is_some()
}

/// Each file `name` on `PATH` that may run, first to last.
fn programs(name: &str) -> impl Iterator<Item = PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let path = env::var_os("PATH").unwrap_or_default();
    let all: Vec<PathBuf> = env::split_paths(&path).map(|dir| dir.join(name)).collect();
    all.into_iter().filter(|p| {
        fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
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
    let (p, new) = Project::init(cwd, homes)?;
    Ok(match new {
        false => format!("Project: {}, {}, at {at}.", p.name, p.id),
        true => format!("Project: made {at} the project {}, {}.", p.name, p.id),
    })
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

    /// Claude Code, once on `PATH`, is written into `[thread]`, keeping what the file holds.
    #[test]
    fn claude_code_is_written_into_the_users_file_while_it_names_no_harness() {
        let (_tmp, homes) = home(Some("# mine\n[thread]\ndefault = \"dev\"\n"));
        let line = harness_step(&homes, None, true, true).unwrap();
        assert_eq!(
            line,
            format!("Harness: claude, written to {}.", pretty(&homes.settings()))
        );
        assert_eq!(
            settings(&homes),
            "# mine\n[thread]\ndefault = \"dev\"\nharness = \"claude\"\n"
        );
        let line = harness_step(&homes, None, true, true).unwrap();
        assert_eq!(
            line,
            format!("Harness: claude, as {} sets.", pretty(&homes.settings()))
        );
    }

    /// With Claude Code not on `PATH`, nothing is written, and the line says how to choose it.
    #[test]
    fn without_claude_code_no_harness_is_written() {
        let (_tmp, homes) = home(None);
        assert_eq!(
            harness_step(&homes, None, true, false).unwrap(),
            "Harness: not chosen, as claude is not on PATH. Install Claude Code and run ai init \
             again, or choose it with ai init --harness claude."
        );
        assert!(!homes.settings().exists());
    }

    /// Off a terminal none is written, even with Claude Code on `PATH`, unless `--harness` names it.
    #[test]
    fn off_a_terminal_only_the_flag_writes_a_harness() {
        let (_tmp, homes) = home(None);
        assert_eq!(
            harness_step(&homes, None, false, true).unwrap(),
            "Harness: not chosen, as there is no terminal to ask on; until one is chosen, a \
             thread's first session needs --harness. Choose one with ai init --harness claude."
        );
        assert!(!homes.settings().exists());
        harness_step(&homes, Some(Harness::Claude), false, true).unwrap();
        assert_eq!(settings(&homes), "[thread]\nharness = \"claude\"\n");
    }

    /// The user's `ai.toml` is a link to a file in a folder they cannot write: the harness's line says
    /// so, and the steps after it run. It is an error only where `--harness` asked for the write.
    #[test]
    fn a_harness_that_cannot_be_written_stops_no_step() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: geteuid only returns a number.
        if unsafe { libc::geteuid() } == 0 {
            return; // Root writes in any folder.
        }
        let (tmp, homes) = home(None);
        let (kept, work) = (tmp.path().join("kept"), tmp.path().join("work"));
        for dir in [&kept, &homes.machine, &work.join(".git")] {
            fs::create_dir_all(dir).unwrap();
        }
        fs::write(kept.join("ai.toml"), "# mine\n").unwrap();
        std::os::unix::fs::symlink(kept.join("ai.toml"), homes.settings()).unwrap();
        let may = |mode| fs::set_permissions(&kept, fs::Permissions::from_mode(mode)).unwrap();

        may(0o555);
        let mut out = Vec::new();
        let agree: codex::Agree = &|_, _| panic!("asked");
        let has_claude = |h| h == Harness::Claude;
        let ran = run(&homes, &work, None, Some(agree), &has_claude, &mut out);
        let asked = harness_step(&homes, Some(Harness::Claude), true, true);
        may(0o755);

        ran.unwrap();
        let out = String::from_utf8(out).unwrap();
        let (file, kept) = (pretty(&homes.settings()), pretty(&kept));
        let line = format!(
            "\nHarness: claude could not be written to {file}. {kept}: Permission denied. Until the \
             file names it, a thread's first session needs --harness claude.\nProject: made "
        );
        assert!(out.contains(&line), "{out}");
        assert!(asked.is_err());
        assert_eq!(settings(&homes), "# mine\n");
    }

    /// `--harness` writes over a name the file already sets, whether or not it is on `PATH`.
    #[test]
    fn the_flag_replaces_the_harness_the_file_sets() {
        let (_tmp, homes) = home(Some("[thread]\nharness = \"pi\"\n"));
        let line = harness_step(&homes, None, true, true).unwrap();
        assert!(line.starts_with("Harness: pi, as "), "{line}");
        let line = harness_step(&homes, Some(Harness::Claude), false, false).unwrap();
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
        harness_step(&homes, Some(Harness::Claude), false, true).unwrap();
        assert_eq!(
            settings(&homes),
            "# mine\n[thread]\nharness = \"claude\"   # my pick\ndefault = \"dev\"\n"
        );
        assert_eq!(mode(), 0o644);
    }

    /// A harness the file sets that is not Claude Code is kept, and the line says what a thread's
    /// first session needs while it is.
    #[test]
    fn another_harness_than_claude_code_that_the_file_sets_is_kept_and_told_of() {
        let (_tmp, homes) = home(Some("[thread]\nharness = \"codex\"\n"));
        let line = harness_step(&homes, None, true, true).unwrap();
        assert_eq!(
            line,
            format!(
                "Harness: codex, as {} sets, but ai thread resume runs Claude Code sessions only, \
                 so a thread's first session needs --harness claude. Choose Claude Code with ai init \
                 --harness claude.",
                pretty(&homes.settings())
            )
        );
        assert_eq!(settings(&homes), "[thread]\nharness = \"codex\"\n");
    }
}
