use std::{
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::LazyLock,
};

use anstyle::{AnsiColor, Style};
use anyhow::Context;
use clap::builder::{PossibleValuesParser, Styles};
use clap::{CommandFactory, Parser, Subcommand};
use clap_complete::{CompleteEnv, env::Shells};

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

/// Help's colours on a terminal, from the 16 ANSI colours so they follow the terminal's theme:
/// headers and usage bold, commands and flags bold cyan, placeholders green. Help written to a
/// pipe or a file is plain.
fn styles() -> Styles {
    let bold = Style::new().bold();
    Styles::styled()
        .header(bold)
        .usage(bold)
        .literal(AnsiColor::Cyan.on_default().bold())
        .placeholder(AnsiColor::Green.on_default())
        .error(AnsiColor::Red.on_default().bold())
        .valid(AnsiColor::Green.on_default().bold())
        .invalid(AnsiColor::Yellow.on_default().bold())
}

#[derive(Parser)]
#[command(
    name = "ai",
    version,
    long_version = long_version(),
    about = "Memory, threads and transcript backup for AI coding agents.",
    styles = styles()
)]
#[command(arg_required_else_help = true)]
struct Cli {
    #[arg(
        long,
        help = "print the notices of what is built into ai of the work of others"
    )]
    notices: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Permanent memory for AI agents.")]
    Memory(ai_tools::memory::Cli),
    #[command(about = "A global knowledge store for AI agents.")]
    Notes(ai_tools::notes::Cli),
    #[command(about = "The rule book that you and your agents keep.")]
    Rule(ai_tools::rule::Cli),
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
        about = "The threads of ai's server in a browser, from a web server only this machine reaches.",
        after_help = "It lists the threads in the store of ai's server, under their projects, prints an address, and answers there until Ctrl-C ends it. The threads of ai thread are not in that store yet, so for now the list is empty, and the field described below cannot be reached. A click on a thread opens it at its end, and scrolling up brings what was earlier. What changes in the list and in an open thread shows as it comes. It writes nothing to ~/ai. When it starts, it can install or start the service of ai's server, or stop an older server.\n\nThe field under a thread writes to Claude Code or Codex. ai's server runs it, and adds each turn to the thread once the turn has ended. A turn that could not be added stays under the thread until ai app ends, and says why. What runs ends with ai app.\n\nA message goes on in the session that is open on the branch that is shown, if that is one of the same harness, also where it began in a terminal. Otherwise the message begins a new session, in the folder where the thread's latest one began: on the branch that is shown, where it takes the place of a session of the other harness if one is open there. From the trunk or a deleted branch it is on a new branch, which the page then shows. The browser's way back leads to what it showed before. A thread has one conversation at a time: a message on another branch ends the one before it, and is refused while a turn of that one runs.\n\nThe address holds a secret, new at each start, which lets in the browser that opens it. Copy it into the address bar: a link to it on a web page is refused. The browser stays let in until it is closed or the server ends."
    )]
    App(ai_tools::app::Cli),
    #[command(about = "The server that is to own ai's store: run it here, or ask it which it is.")]
    Server(ai_tools::server::Cli),
    #[command(
        about = "Write every record of ai's store to its export, compressed, and print where.",
        after_help = "The folder is ~/.ai/export, or folder under [snapshots] in ~/.ai/ai.toml. Only what is new is added. The files are of text compressed by gzip, so that a search of the disk does not come across what they say. The README.md beside them says how to read them, and how to rebuild the store from them without ai. The server does the same by itself once a day, or as often as every under [snapshots] says."
    )]
    Export(ai_tools::export::Cli),
    #[command(
        about = "Print a part of a long output, as the part before it names it: ai page 17:2."
    )]
    Page(ai_tools::page::Cli),
    #[command(
        about = "Set up your memory, the harness threads start in, and this directory as a project.",
        after_help = "Each step is skipped when it is done already, and says what it did on a line of its own as it ends. What it can refuse without writing, such as a project name with a dot, it refuses before the first step.\n\n1. Memory: makes ~/ai, the git repository of your threads and private settings, and then prints the memory's instructions, to paste into your agent's AGENTS.md or CLAUDE.md. The memory itself is kept by ai's server, in ~/.ai. On a machine that is set up already it prints none.\n\n2. Harness: writes [thread] harness into ~/.ai/ai.toml, the harness a thread's first session starts in when no ai.toml names one, and ai thread resume names none: claude, if --harness names it, or if the file names none, claude is on PATH and ai init runs on a terminal; else the step is skipped. A harness the file names already is kept, unless --harness names another.\n\n3. Project: makes this directory a project, minting its id into its ai.toml, and links its private settings in ~/ai. It adds that link and .ai/, the folder for files that come out of working on the project with agents, to .gitignore, but not .ai/ where git tracks files in it. It does so only in the top directory of a git checkout, or one holding an ai.toml, and never in your home directory, ~/ai or ~/.ai; elsewhere the step is skipped.\n\n4. Codex: its sandbox blocks the connection to ai's server. Where codex is on PATH, it shows rules that let Codex run ai view, ai page, ai memory view, grep, zoom and note, and ai thread view, grep and zoom outside that sandbox without asking, where a command line names the installed ai by its full path, with every link in it followed. Before it asks, it says what Codex's sandbox must not be able to write while the rules are there. It writes them to rules/ai.rules in Codex's home (CODEX_HOME, else ~/.codex) once you answer yes. It asks again when its rules have changed, as after an update of ai that changes its path, and changes no other file there. Off a terminal and in a session of a harness it writes nothing, and where it cannot offer them it says why."
    )]
    Init(ai_tools::init::Cli),
    #[command(
        about = "Commit what waits to be committed to ~/ai, after any commit under way.",
        after_help = "Claude Code's hooks, memory writes and changes to the rule book commit in the background: each asks for a commit, and a committer of its own makes it. When one fails, every ai thread command tells why until a commit succeeds; once the cause is fixed, the next event commits what waits, or this does now."
    )]
    Commit(ai_tools::thread::Commit),
    #[command(
        about = "Back up every harness's transcripts and ai's store with restic: a local repository, and a remote one if set."
    )]
    Backup(ai_tools::backup::Cli),
    #[command(about = "Git through GitButler's but, in plain text for agents: ai git status.")]
    Git(ai_tools::vcs::Cli),
    #[command(
        about = "Convert what ai 0.21 kept as files to the store of ai's server: your memory."
    )]
    Convert(convert::Cli),
    #[command(about = "Print a completion script for a shell: ai completions bash.")]
    Completions {
        #[arg(
            help = "the shell to complete for",
            value_parser = PossibleValuesParser::new(Shells::builtins().names())
        )]
        shell: String,
    },
    #[command(
        hide = true,
        about = "A harness driven through the Agent Client Protocol."
    )]
    Acp(ai_tools::acp::Cli),
    #[command(
        hide = true,
        about = "Conversations with harnesses that ai's server holds.",
        after_help = "It does not run inside a session of a harness."
    )]
    Conversation(ai_tools::conversation::Cli),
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
    ai_tools::harness::start(&|name| std::env::var(name).ok());
    // With COMPLETE set, the shell asks for the candidates of a Tab press: print them and exit.
    // Nothing may write to stdout before this.
    CompleteEnv::with_factory(Cli::command).complete();
    let cli = Cli::parse();
    // The server first finishes its requests: these handlers would end it before that.
    let stops_itself =
        matches!(&cli.command, Some(Command::Server(server)) if server.handles_termination());
    if !stops_itself && let Err(e) = signal::clean_up_on_termination() {
        eprintln!(
            "Cannot handle termination, so ai may leave a git lock or a program it started \
             behind: {e}"
        );
    }
    // Without `--notices`, clap gives a command: `arg_required_else_help` answers a bare `ai`.
    // With it, a command is left unrun, as `--version` leaves one.
    let result = match cli.command {
        Some(command) if !cli.notices => match command {
            Command::Memory(cli) => cli.exec(),
            Command::Notes(cli) => cli.exec(),
            Command::Rule(cli) => cli.exec(),
            Command::Thread(cli) => cli.exec(),
            Command::Resume(cli) => cli.exec(),
            Command::View(cli) => cli.exec(),
            Command::App(cli) => cli.exec(),
            Command::Server(cli) => cli.exec(),
            Command::Export(cli) => cli.exec(),
            Command::Page(cli) => cli.exec(),
            Command::Init(cli) => cli.exec(),
            Command::Commit(cli) => cli.exec(),
            Command::Backup(cli) => cli.exec(),
            Command::Git(cli) => cli.exec(),
            Command::Convert(cli) => cli.exec(),
            Command::Completions { shell } => completions(&shell),
            Command::Acp(cli) => cli.exec(),
            Command::Conversation(cli) => cli.exec(),
            Command::Man { dir } => man(&dir),
        },
        _ => notices(),
    };
    match result {
        Ok(code) => code,
        Err(e) if ai_tools::error::broken_pipe(&e) => ExitCode::SUCCESS,
        Err(e) => {
            let code = match e.is::<ai_tools::thread::NoPair>() {
                true => ExitCode::from(ai_tools::thread::NO_PAIR),
                false => ai_tools::grep::status(&e),
            };
            report(e);
            code
        }
    }
}

/// Prints THIRD-PARTY-NOTICES.txt as the file is. It is built into `ai`, so that a copy of the
/// program alone carries the notices.
fn notices() -> anyhow::Result<ExitCode> {
    io::stdout().write_all(include_str!("../THIRD-PARTY-NOTICES.txt").as_bytes())?;
    Ok(ExitCode::SUCCESS)
}

/// Prints the script that registers `ai`'s completion with `shell`: on each Tab it runs the `ai`
/// on `PATH` with `COMPLETE` set, which [`CompleteEnv`] answers. It reads no settings and no
/// store, so a package build can run it.
fn completions(shell: &str) -> anyhow::Result<ExitCode> {
    let shells = Shells::builtins();
    let shell = shells
        .completer(shell)
        .with_context(|| format!("Cannot complete for {shell}."))?;
    let mut script = Vec::new();
    // It calls the `ai` on PATH, not this binary's own path, which `COMPLETE=<shell> ai` would
    // write in: a package build runs this from wherever its output is at the time.
    shell.write_registration("COMPLETE", "ai", "ai", "ai", &mut script)?;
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
