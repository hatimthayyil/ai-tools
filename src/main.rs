use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::LazyLock,
};

use anyhow::Context;
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;

// Declared by the binary alone, so the `ai_tools` library never holds the converter.
#[path = "../tools/convert/mod.rs"]
mod convert;
mod signal;

/// The version `ai --version` prints: the package's version, then the commit it was built from
/// and that commit's date, which the Nix build sets in `AI_COMMIT` and `AI_COMMIT_DATE`. A cargo
/// build sets neither and prints the package's version alone, as `ai -V` always does.
fn long_version() -> &'static str {
    static LONG: LazyLock<String> = LazyLock::new(|| {
        let version = env!("CARGO_PKG_VERSION");
        match (option_env!("AI_COMMIT"), option_env!("AI_COMMIT_DATE")) {
            (Some(commit), Some(date)) => format!("{version} ({commit} {date})"),
            (Some(commit), None) => format!("{version} ({commit})"),
            (None, _) => version.to_owned(),
        }
    });
    &LONG
}

#[derive(Parser)]
#[command(
    name = "ai",
    version,
    long_version = long_version(),
    about = "Memory, threads and transcript backup for AI coding agents."
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Permanent memory for AI agents.")]
    Memory(ai_tools::memory::Cli),
    #[command(about = "A global knowledge store for AI agents.")]
    Notes(ai_tools::notes::Cli),
    #[command(about = "Named threads that span harness sessions, kept in this project.")]
    Thread(ai_tools::thread::Cli),
    #[command(about = "Continue a thread's newest session, else start one: ai thread resume.")]
    Resume(ai_tools::thread::Resume),
    #[command(
        about = "Your whole memory, the project's threads, then a thread's view: one read to wake on.",
        after_help = ai_tools::thread::VIEW_HELP
    )]
    View(ai_tools::view::Cli),
    #[command(
        about = "Print a part of a long output, as the part before it names it: ai page 17:2."
    )]
    Page(ai_tools::page::Cli),
    #[command(
        about = "Quote an answer to one of your messages, each line after '> ', to reply inline."
    )]
    Reply(ai_tools::thread::Reply),
    #[command(about = "Make this directory a project: mint its id into its ai.toml, once.")]
    Init(ai_tools::project::Init),
    #[command(
        about = "Commit what waits to be committed to ~/ai, after any commit under way.",
        after_help = "Claude Code's hooks and memory writes commit in the background: each asks for a commit, and a committer of its own makes it. When one fails, every ai thread command tells why until a commit succeeds; once the cause is fixed, the next event commits what waits, or this does now."
    )]
    Commit(ai_tools::thread::Commit),
    #[command(
        about = "Back up every harness's transcripts with restic: a local repository, and a remote one if set."
    )]
    Backup(ai_tools::backup::Cli),
    #[command(
        about = "Convert what an earlier ai kept elsewhere to ~/ai: your memory, and a project's threads and settings."
    )]
    Convert(convert::Cli),
    #[command(about = "Print a completion script for a shell: ai completions bash.")]
    Completions {
        #[arg(help = "the shell to complete for")]
        shell: Shell,
    },
    #[command(
        hide = true,
        about = "Write a man page for each command into a directory."
    )]
    Man {
        #[arg(help = "the directory to write them into")]
        dir: PathBuf,
    },
}

fn main() -> ExitCode {
    if let Err(e) = signal::clean_up_on_termination() {
        eprintln!(
            "Cannot handle termination, so ai may leave a git lock or a program it started \
             behind: {e}"
        );
    }
    let result = match Cli::parse().command {
        Command::Memory(cli) => cli.exec(),
        Command::Notes(cli) => cli.exec(),
        Command::Thread(cli) => cli.exec(),
        Command::Resume(cli) => cli.exec(),
        Command::View(cli) => cli.exec(),
        Command::Page(cli) => cli.exec(),
        Command::Reply(cli) => cli.exec(),
        Command::Init(cli) => cli.exec(),
        Command::Commit(cli) => cli.exec(),
        Command::Backup(cli) => cli.exec(),
        Command::Convert(cli) => cli.exec(),
        Command::Completions { shell } => completions(shell),
        Command::Man { dir } => man(&dir),
    };
    match result {
        Ok(code) => code,
        Err(e) if ai_tools::error::broken_pipe(&e) => ExitCode::SUCCESS,
        Err(e) => {
            let code = ai_tools::grep::status(&e);
            report(e);
            code
        }
    }
}

/// `cmd` without its hidden commands and arguments, rebuilt from the parts the completion
/// generators read.
fn visible(cmd: &clap::Command) -> clap::Command {
    // clap_complete completes what `hide` hides.
    let mut out = clap::Command::new(cmd.get_name().to_owned())
        .args(cmd.get_arguments().filter(|a| !a.is_hide_set()).cloned())
        .subcommands(
            cmd.get_subcommands()
                .filter(|c| !c.is_hide_set())
                .map(visible),
        );
    if let Some(about) = cmd.get_about() {
        out = out.about(about.clone());
    }
    if let Some(version) = cmd.get_version() {
        out = out.version(version.to_owned());
    }
    out
}

/// Prints the completion script for `shell`. It reads no settings and no store, so a package
/// build can run it.
fn completions(shell: Shell) -> anyhow::Result<ExitCode> {
    let mut script = Vec::new();
    clap_complete::generate(shell, &mut visible(&Cli::command()), "ai", &mut script);
    io::stdout().write_all(&script)?;
    Ok(ExitCode::SUCCESS)
}

/// Writes a man page for `ai` and for each of its commands into `dir`, as `ai.1`,
/// `ai-thread.1`, `ai-thread-new.1` and so on. Like [`completions`], it reads no settings.
fn man(dir: &Path) -> anyhow::Result<ExitCode> {
    let mut cmd = Cli::command().disable_help_subcommand(true);
    cmd.build();
    let version = cmd.get_version().unwrap_or_default().to_owned();
    pages(&cmd, &version, dir)
        .with_context(|| format!("Cannot write the man pages into {}.", dir.display()))?;
    Ok(ExitCode::SUCCESS)
}

/// Writes the man page of `cmd` and of each visible command below it, each headed by its full
/// name and `version`.
fn pages(cmd: &clap::Command, version: &str, dir: &Path) -> io::Result<()> {
    for sub in cmd.get_subcommands().filter(|c| !c.is_hide_set()) {
        pages(sub, version, dir)?;
    }
    let name = cmd.get_display_name().unwrap_or_else(|| cmd.get_name());
    clap_mangen::Man::new(cmd.clone())
        .source(format!("{name} {version}"))
        .generate_to(dir)?;
    Ok(())
}

/// Writes `e` on stderr as [`ai_tools::error::render`] gives it. On a terminal, miette takes
/// colour and Unicode where the terminal shows them and `NO_COLOR` is unset, and wraps at the
/// terminal's width; elsewhere `e` is plain text.
fn report(e: anyhow::Error) {
    let terminal = io::stderr()
        .is_terminal()
        .then(miette::MietteHandlerOpts::new);
    eprint!("{}", ai_tools::error::render(e, terminal));
}
