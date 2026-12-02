use std::{
    io::{self, Write},
    process::ExitCode,
};

use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::Shell;

// Declared by the binary alone, so the `ai_tools` library never holds the converter.
#[path = "../tools/convert/mod.rs"]
mod convert;
mod signal;

#[derive(Parser)]
#[command(
    name = "ai",
    version,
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
        about = "Your whole memory, then a thread's view: one read to wake on.",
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
}

fn main() -> ExitCode {
    if let Err(e) = signal::clean_up_on_termination() {
        eprintln!("Cannot handle termination signals, so one may leave a git lock behind: {e}");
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
    };
    match result {
        Ok(code) => code,
        Err(e) if ai_tools::error::broken_pipe(&e) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", ai_tools::error::line(&e));
            ai_tools::grep::status(&e)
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
