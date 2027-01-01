//! The `ai thread` commands, and the commands of threads outside it: `ai resume`, and `ai commit`,
//! which packs `~/ai` as `[store] gc-threshold` says.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    env, fmt, fs,
    io::{self, IsTerminal, Read, Write},
    ops::Range,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{self, ExitCode},
    sync::Arc,
    time::{Duration, Instant},
};

use ai_server::{api::Ingested, client::Compared};
use anstream::{AutoStream, ColorChoice};
use anstyle::Style;
use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Parser, Subcommand};
use clap_complete::{ArgValueCandidates, ArgValueCompleter};
use jiff::Timestamp;
use regex::RegexBuilder;

use crate::{
    backup,
    converse::{IDLE, TURN, guard},
    error,
    file::{self, AtPath, pretty},
    grep::{self as pattern, Pattern, Shown, Trouble, passages},
    harness::{
        self, Harness, Launch, Launcher,
        hook::{Answer, Began, Event, Hook, Kind},
    },
    index::{self, Asked, Index, Names, Note, Turns, pieces, told},
    ingest, page,
    pid::Process,
    progress::{About, Mode, Past, Progress},
    project::Project,
    prompt, repo, server,
    settings::{self, Settings, header},
    settings_file::{FILE, Homes},
    summariser::{self, Backend, WAIT},
    tell::{gather, tell},
    text::{once, plural, word},
    thread::{
        complete,
        id::Id,
        record::{Binding, Key, pair, paired},
        rollup::Rollup,
        shape::{Words, shape},
        source::{self, Version},
        store::{Snapshot, Store, Thread, ThreadInfo, split_address},
        summarise::{Built, OnFail, build, plan, preview, rebuild, rewrite, summarise},
        sync::Way,
        table::{Counts, DEFAULT_THREAD, Table},
        view::{Branch, role},
        write::{self, Synced, When},
    },
};

/// The exit code of `ai thread pair-name` for a session attached to no thread; it prints nothing.
pub const NOT_ATTACHED: u8 = 3;

/// The exit code of `ai thread pair-name` for a thread with no other side ([`NoPair`]).
pub const NO_PAIR: u8 = 4;

/// The error of `ai thread pair-name` for a thread with no other side, holding why. `ai` exits
/// with [`NO_PAIR`] on it, so a caller tells this case without reading the message.
#[derive(Debug)]
pub struct NoPair(String);

impl fmt::Display for NoPair {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoPair {}

/// What the help of `ai thread hook` says of its input, output and exit code.
const HOOK_HELP: &str = "The harness's hook gives the event as one JSON object on stdin; ai answers in that harness's hook output format, warnings included, and prints nothing when it has nothing to say. It exits 0 whenever it could read the event, a failure inside it told in the answer, and 1 when it could not, the reason on stderr.

claude: the ai plugin's events, in Claude Code's names. Input: hook_event_name (SessionStart, Stop, SessionEnd, or Fold, the plugin's own, which /fold sends for the thread's view and the instructions for its handoff), session_id, transcript_path when known, source for SessionStart (startup, clear, resume, compact, fork), and previous_session_id for a session that goes on from another, as after a /clear, a fold's or the user's own, which the plugin tells. Answer: systemMessage, what failed; hookSpecificOutput.additionalContext, the thread's view; hookSpecificOutput.instructions, the instructions for the handoff: for Fold, and for Stop a request to fold now, which ai makes at no turn's end yet; hookSpecificOutput.thread, the thread the session is attached to after the event; hookSpecificOutput.told, lines for the user beside what failed, such as a warning that an earlier commit of ~/ai failed, which other commands print on stderr.";

#[derive(Parser, Debug)]
#[command(
    name = "thread",
    about = "Named threads that span harness sessions, kept in this project.",
    after_help = "Each thread lives in ~/ai/projects/<project>/threads/<thread>, which ai commits; its locks and log are this machine's, in ~/.ai/projects/<project id>/threads/<thread>."
)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    #[command(about = "create an empty thread that sessions attach to.")]
    New {
        #[arg(
            help = "the thread: letters, digits, '-' and '_'; <thread>.<child> for a child thread"
        )]
        name: String,
    },
    #[command(
        about = "rename a thread; its sessions stay attached.",
        after_help = "A session of it that runs keeps the name it has in Claude Code: it prints the /rename to run in each. ai.toml files stay as they are: it prints the file and line of each [threads.<OLD>] table."
    )]
    Rename {
        #[arg(help = "the thread", add = ArgValueCandidates::new(complete::threads))]
        old: String,
        #[arg(
            help = "its new name: letters, digits, '-' and '_'; <thread>.<child> for a child thread"
        )]
        new: String,
    },
    #[command(
        about = "move a thread to another project; its sessions stay attached.",
        after_help = "It runs in any directory: a project is named by its folder in ~/ai/projects. End the thread's sessions first, on every machine: it refuses while one runs on this machine, and one running on another would go on writing to the old project. Resumed in the new project with ai thread resume, a session of the thread goes on where it was; transcripts stay where they are. ai.toml files stay as they are: it prints the file and line of each [threads.<name>] table that no longer applies to the thread and of each that now does, and says when it was its project's default thread."
    )]
    Move {
        #[arg(help = "the thread: <project>.<thread>", add = ArgValueCompleter::new(complete::addresses))]
        thread: String,
        #[arg(
            help = "the project to move it to, <project>, where it keeps its name; or <project>.<new name>",
            add = ArgValueCompleter::new(complete::projects),
        )]
        to: String,
    },
    #[command(
        about = "remove a thread: it leaves the project, and ~/ai's history keeps it.",
        after_help = "It refuses while a session attached to the thread runs on this machine, and prints the command that restores the thread. ai.toml files stay as they are: it prints the file and line of each [threads.<NAME>] table. Transcripts stay as they are, in the harness's own folder and in the backup."
    )]
    Remove {
        #[arg(help = "the thread", add = ArgValueCandidates::new(complete::threads))]
        name: String,
    },
    #[command(
        about = "restore a removed thread as a commit of ~/ai holds it.",
        after_help = "It refuses while a thread has the name. A session the thread held attached that is attached to another thread now stays with that one."
    )]
    Restore {
        #[arg(help = "the thread")]
        name: String,
        #[arg(
            long,
            help = "the commit of ~/ai that holds the thread: the id ai thread remove printed"
        )]
        commit: String,
    },
    Resume(Resume),
    #[command(about = "list this project's threads and their sessions.")]
    List {
        #[command(flatten)]
        session: Session,
    },
    #[command(
        about = "print a thread's view, from the summaries written so far (the default).",
        after_help = VIEW_HELP
    )]
    View {
        #[arg(help = THREAD_HELP, add = ArgValueCandidates::new(complete::threads))]
        thread: Option<String>,
        #[command(flatten)]
        session: Session,
    },
    #[command(about = "attach this session to a thread.")]
    Attach {
        #[arg(help = "the thread", add = ArgValueCandidates::new(complete::threads))]
        name: String,
        #[command(flatten)]
        session: Session,
    },
    #[command(about = "detach this session from its thread.")]
    Detach {
        #[command(flatten)]
        session: Session,
    },
    #[command(
        about = "copy this session's new entries into its thread.",
        after_help = "The ai plugin for Claude Code also syncs a session at the end of each turn; ai syncs a Codex or Pi session by itself at no turn's end yet. Run it before a view that needs what the session wrote since its last sync: a view holds a session's entries once the session is synced."
    )]
    Sync {
        #[command(flatten)]
        session: Session,
    },
    #[command(about = "open a line of the view, or any turn, item or range.")]
    Zoom {
        #[command(flatten)]
        target: Target,
        #[arg(help = "an id: 12 (turn 12), 8+4 (turns 8 to 11), 12.3 (item 3 of turn 12)")]
        id: String,
        #[arg(long, help = "include tool output")]
        tool_output: bool,
    },
    #[command(
        about = "search a thread: messages, replies, tool calls and summary lines, newest first.",
        after_help = pattern::help(
            "an item or a summary line, not a line of text",
            "the items searched, around an item that matches; a summary line has none"
        )
    )]
    Grep {
        #[command(flatten)]
        targets: Targets,
        #[command(flatten)]
        pat: Pattern,
        #[command(flatten)]
        shown: Shown,
        #[arg(long, help = "also search tool output")]
        tool_output: bool,
    },
    #[command(
        about = "list the words found with a word, or that set a run of turns apart: what to search for.",
        after_help = INDEX_HELP
    )]
    Index {
        #[command(flatten)]
        targets: Targets,
        #[command(flatten)]
        asked: Asked,
    },
    #[command(
        about = "write a thread's summary lines that are ready, or one line, stopping at the first that fails."
    )]
    Build(Build),
    #[command(
        about = "where the bytes every thread in ~/ai read of harness files are: backed up, not yet, or lost.",
        after_help = "A file counts once for each thread that read it. Bytes a file still holds are read and compared in full; bytes it no longer holds are read back from the local repository, then the remote one. It fails if any are lost."
    )]
    Backup,
    #[command(
        hide = true,
        about = "plumbing: quote an answer to one of your messages, each line after '> ', to reply inline, as Claude Code's /reply does."
    )]
    Reply(Reply),
    #[command(
        hide = true,
        about = "plumbing: act on an event of a harness's session, read from its hook's JSON on stdin, and answer in its hook format.",
        after_help = HOOK_HELP
    )]
    Hook {
        #[arg(help = "the harness whose hook runs it", add = ArgValueCandidates::new(complete::harnesses))]
        harness: Harness,
    },
    #[command(
        hide = true,
        about = "plumbing: end a harness's process that ai app converses with, some time after stdin has closed, which is when ai app is gone."
    )]
    Guard {
        #[arg(help = "the process's id")]
        id: u32,
        #[arg(help = "its start, in the kernel's ticks")]
        started: u64,
        #[arg(help = "how many milliseconds it may go on")]
        turn: u64,
        #[arg(help = "how many more until it is killed")]
        stay: u64,
    },
    #[command(
        hide = true,
        about = "have ai's server read what a session wrote since it was last read, and its subagents, into its store.",
        after_help = "It reads the session that runs this command, or the one that --harness, --session and --transcript name. The sessions that it goes on from are read before it, if it has links to files of their subagents. Every file that Claude Code keeps in the folder of one of them, such as a long tool result, is archived as it is, other than the subagents' files that are read. It changes no thread. The server reads no session into the store of your own home yet, only into one that AI_HOME names."
    )]
    Ingest {
        #[command(flatten)]
        session: Session,
        #[arg(
            long,
            help = "compare all that was read before with the files, not only its end"
        )]
        whole: bool,
    },
    #[command(
        hide = true,
        about = "plumbing: print the name of the thread's Claude Code sessions, <project>.<thread>."
    )]
    SessionName {
        #[arg(help = "the thread", add = ArgValueCandidates::new(complete::threads))]
        name: String,
    },
    #[command(
        hide = true,
        about = "plumbing: print the name of the Claude Code sessions of the thread's other side: a thread's pair, <thread>.pair, or a pair's thread.",
        after_help = "With --running, one line of JSON: {\"thread\": <the other side>, \"name\": <its sessions' name>, \"running\": <whether one of its sessions runs on this machine>}. Exits 3, printing nothing, when no thread is named and the session is attached to none; exits 4, the reason on stderr, when the thread has no other side."
    )]
    PairName {
        #[arg(
            help = "the thread [default: the one this session is attached to]",
            add = ArgValueCandidates::new(complete::threads)
        )]
        name: Option<String>,
        #[arg(
            long,
            help = "print JSON that also says whether a session of the other side runs"
        )]
        running: bool,
        #[command(flatten)]
        session: Session,
    },
    #[command(
        hide = true,
        about = "plumbing: print a thread as ai-core's model has it, and what of it does not fit the model."
    )]
    Shape {
        #[arg(help = THREAD_HELP, add = ArgValueCandidates::new(complete::threads))]
        thread: Option<String>,
        #[command(flatten)]
        session: Session,
    },
}

/// What `build` writes, and how.
#[derive(Args, Debug)]
struct Build {
    #[command(flatten)]
    target: Target,
    #[arg(help = "one line: 12 (a turn), 8+4 (a node), 12.1+7 (a turn's work)")]
    id: Option<String>,
    #[arg(
        long,
        help = "rewrite lines already written, all or the one named, and drop the lines above them"
    )]
    rebuild: bool,
    #[arg(
        long,
        help = "the model for this run [default: summariser.model in ai.toml, else sonnet]"
    )]
    model: Option<String>,
    #[arg(long, help = "print the plan only; call no model and store nothing")]
    dry_run: bool,
    #[arg(
        long,
        conflicts_with = "dry_run",
        help = "write each line with the model and print it beside the line it replaces; store nothing"
    )]
    preview: bool,
    #[arg(
        long,
        hide = true,
        conflicts_with_all = ["id", "rebuild", "dry_run", "preview"],
        help = "run as the background summariser: build what it can past a failed line"
    )]
    background: bool,
}

/// A thread's newest session continued; a new one for a thread with none, when asked, or when
/// `--harness` names another harness than the newest session's.
#[derive(Args, Debug)]
#[command(
    about = "continue the thread's newest session, in its harness; start one if it has none.",
    after_help = "A session resumes where it ran; one that ran outside this project, as a session of a thread moved from another project did, resumes where a new one would start. When it can't be resumed, as when its transcript is gone or holds less than the thread read, it refuses and says why: --restore puts the files back from the backup, and --new starts a new session instead. A new one runs in the thread's worktree when ai.toml's [threads.<name>] names one, after writing the summary lines its view needs; if one fails, the harness does not start. Either way it gets the thread's instructions, and in Claude Code the thread's address as its name: <project>.<thread>, the name of the project's folder in ~/ai, a dot, then the thread's. Other sessions send it messages by that name. A --name of your own after -- wins. Claude Code keeps its temporary files in .ai/tmp of the project's main checkout, which git ignores and ai never empties, unless your own Claude Code settings set CLAUDE_CODE_TMPDIR.\n\nThe harness is the one --harness names, else that of the thread's newest session; a thread with no session starts in the one [thread] harness names in ai.toml, the project's over your own, and is refused while none names one: ai init sets it in yours. With --harness, a thread whose newest session is another harness's gets a new session in the harness named, which starts from the thread's view, and ai says so: an older session of that harness is not continued, as it holds none of the thread's turns since. --new starts a session in the harness the same order gives. ai cannot start or continue a Codex or Pi session yet, and says so when one is chosen."
)]
pub struct Resume {
    #[arg(help = format!("the thread [default: thread.default in ai.toml, else {DEFAULT_THREAD}]"), add = ArgValueCandidates::new(complete::threads))]
    name: Option<String>,
    #[arg(long, help = resume_harness_help(), add = ArgValueCandidates::new(complete::harnesses))]
    harness: Option<Harness>,
    #[arg(
        long,
        conflicts_with = "new",
        help = "first put back from the backup the session's files that no longer hold what the thread read, each one still there renamed aside"
    )]
    restore: bool,
    #[arg(long, help = "start a new session instead of continuing the newest")]
    new: bool,
    #[arg(
        long,
        hide = true,
        conflicts_with_all = ["new", "restore"],
        help = "continue the newest session or none: never start a new one, and refuse when ai cannot tell whether that session runs"
    )]
    continue_only: bool,
    #[arg(last = true, help = "arguments for the harness, after --")]
    args: Vec<String>,
}

/// What the help of `ai thread resume` says of `--harness`: the order [`resume`] chooses in.
fn resume_harness_help() -> String {
    format!(
        "the harness to continue or start in, {} [default: the thread's newest session's, else thread.harness in ai.toml, which ai init sets]",
        Harness::names()
    )
}

impl Resume {
    /// Runs in the current directory, on the user's homes.
    pub fn exec(self) -> Result<ExitCode> {
        let cwd = env::current_dir().context("Cannot read the current directory.")?;
        self.run(&Homes::user()?, &cwd)
    }

    /// Runs in `cwd` on `homes`, committing the store before the harness starts, or after a
    /// failure.
    fn run(&self, homes: &Homes, cwd: &Path) -> Result<ExitCode> {
        let name = match &self.name {
            Some(n) => n.clone(),
            None => Table::read(&Settings::find(homes, cwd))?
                .default_thread()
                .to_string(),
        };
        let commit = write::Commit {
            msg: format!("ai thread resume {name}"),
            when: When::Now,
        };
        committing(homes, cwd, commit, || {
            let how = match (self.restore, self.new, self.continue_only) {
                (true, _, _) => How::Restored,
                (_, true, _) => How::New,
                (_, _, true) => How::ContinueOnly,
                _ => How::Newest,
            };
            resume(homes, cwd, &name, self.harness, &self.args, how)
        })
    }
}

/// Which session [`resume`] runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum How {
    /// The newest, and a new one when there is none to continue.
    Newest,
    /// As `Newest`, its damaged files first put back from the backup: `--restore`.
    Restored,
    /// A new one: `--new`.
    New,
    /// The newest and no other, and only when its harness tells that it does not run:
    /// `--continue-only`, for a program that runs `ai` with nobody there to read a warning. The
    /// session is held by the process then ([`Store::hold`]).
    ContinueOnly,
}

/// `ai commit`.
#[derive(Args, Debug)]
pub struct Commit {}

impl Commit {
    /// Makes the commits `~/ai`'s queue holds ([`write::commit_asked`]), with what `ai.toml` sets in the
    /// current directory, and says what it did. A committer [`repo::commit_later`] started runs
    /// it, with no stdout.
    pub fn exec(self) -> Result<ExitCode> {
        let cwd = env::current_dir().context("Cannot read the current directory.")?;
        let homes = Homes::user()?;
        let n = write::commit_asked(&homes, &Settings::find(&homes, &cwd))?;
        let mut out = io::stdout().lock();
        match n {
            0 => writeln!(out, "Nothing waits to be committed to ~/ai.")?,
            1 => writeln!(out, "Committed 1 event's changes to ~/ai.")?,
            n => writeln!(out, "Committed {n} events' changes to ~/ai.")?,
        }
        Ok(ExitCode::SUCCESS)
    }
}

/// The harness session a command is for: its flags, else the one the environment names
/// ([`Session::current`]).
#[derive(Args, Debug, Default)]
pub struct Session {
    #[arg(long, help = harness_help(), add = ArgValueCandidates::new(complete::harnesses))]
    harness: Option<Harness>,
    #[arg(
        long,
        hide = true,
        requires = "harness",
        help = "the session's id, which needs --harness [default: the one the environment names]"
    )]
    session: Option<String>,
    #[arg(
        long,
        hide = true,
        help = "the session's transcript [default: found from its id]"
    )]
    transcript: Option<PathBuf>,
    /// The command that takes `--harness`, when this is of a form of it that takes no flags, as
    /// bare `ai thread` is of `ai thread view`: an error that asks for the flag names the command
    /// with it.
    #[arg(skip)]
    form: Option<&'static str>,
}

/// What the help says of `--harness`.
fn harness_help() -> String {
    format!(
        "the harness this session runs in, {} [default: the one whose session the environment names]",
        Harness::names()
    )
}

/// What a thread argument defaults to: [`pick`]'s order.
pub const THREAD_HELP: &str = "the thread [default: the one this session is attached to, else the project's only thread, else one you pick on a terminal]";

/// What the help of `ai view` and `ai thread view` says of the session's turn in progress.
pub const VIEW_HELP: &str = "A view only reads: a session's turn is in its thread once the turn ends, when the session is synced; ai thread sync syncs it sooner.";

/// The thread a command reads, by `-t`, as [`pick`] resolves it.
#[derive(Args, Debug)]
struct Target {
    #[arg(short = 't', long = "thread", value_name = "NAME", help = THREAD_HELP, add = ArgValueCandidates::new(complete::threads))]
    thread: Option<String>,
    #[command(flatten)]
    session: Session,
}

/// The threads a search reads: each `-t` once, in order, else [`pick`]'s one.
#[derive(Args, Debug)]
struct Targets {
    #[arg(
        short = 't',
        long = "thread",
        value_name = "NAME",
        help = "a thread to search; repeat it to search several [default: the one this session is attached to, else the project's only thread, else one you pick on a terminal]",
        add = ArgValueCandidates::new(complete::threads),
    )]
    threads: Vec<String>,
    #[command(flatten)]
    session: Session,
}

/// A thread of a store, with the session when it is attached to that thread.
type Picked = (Thread, Option<Current>);

impl Targets {
    /// The threads, as [`pick`] resolves each. `usage` shows how to name one.
    fn pick(
        self,
        homes: &Homes,
        cwd: &Path,
        usage: &str,
    ) -> Result<Vec<(Store, Thread, Option<Current>)>> {
        let names = once(self.threads);
        let c = self.session.current()?;
        match names.is_empty() {
            true => Ok(vec![pick(homes, cwd, None, c, usage)?]),
            false => names
                .into_iter()
                .map(|n| pick(homes, cwd, Some(n), c.clone(), usage))
                .collect(),
        }
    }

    /// The store and the threads, each by itself: one that is not there, or whose attachments
    /// cannot be read, is an error in its own place. Whether the session is attached to a thread
    /// that is named is asked of that thread, so another that cannot be read is in no way of it,
    /// where [`pick`] fails if any cannot be.
    fn each(self, homes: &Homes, cwd: &Path, usage: &str) -> Result<(Store, Vec<Result<Picked>>)> {
        let names = once(self.threads);
        let c = self.session.current()?;
        if names.is_empty() {
            let (store, t, c) = pick(homes, cwd, None, c, usage)?;
            return Ok((store, vec![Ok((t, c))]));
        }
        let store = Store::open_in(homes, cwd)?;
        let named = |name: String| {
            let t = store.existing(&name)?;
            let here = match &c {
                Some(c) => store.attached_to(&t, c.harness.name(), &c.session)?,
                None => false,
            };
            Ok((t, c.clone().filter(|_| here)))
        };
        let each = names.into_iter().map(named).collect();
        Ok((store, each))
    }
}

/// A session a command names.
#[derive(Clone)]
struct Current {
    harness: Harness,
    session: String,
    transcript: Option<PathBuf>,
}

/// A variable of this process's environment by its name, `None` when it is unset or not text:
/// how the thread commands let a harness read the environment ([`crate::harness::Env`]).
fn var(name: &str) -> Option<String> {
    env::var(name).ok()
}

impl Session {
    /// The session the command is for; `None` when it runs in none. With `--harness`, the
    /// session `--session` names, else the one the environment names of that harness. Without,
    /// the one session the environment names ([`harness::detect`]): when it names a session of
    /// more than one harness, an error that asks for `--harness`. The command line gives
    /// `--session` only with `--harness`: alone it is refused there, since an id does not tell
    /// its harness.
    fn current(self) -> Result<Option<Current>> {
        let found = match self.harness {
            Some(h) => self
                .session
                .or_else(|| h.adapter().session(&var))
                .map(|session| (h, session)),
            None => harness::detect(&var).map_err(|several| {
                let flags = flags(self.form, several.harnesses());
                anyhow!("{several} Say which: {flags}.")
            })?,
        };
        Ok(found.map(|(harness, session)| Current {
            harness,
            session,
            transcript: self.transcript,
        }))
    }
}

/// `--harness` with each of `harnesses`, as an error offers them: `--harness claude or --harness
/// codex`. Each follows `command` when one is given, the command that takes the flag.
fn flags(command: Option<&str>, harnesses: &[Harness]) -> String {
    let flag = |h: &Harness| match command {
        Some(command) => format!("{command} --harness {h}"),
        None => format!("--harness {h}"),
    };
    let flags: Vec<String> = harnesses.iter().map(flag).collect();
    flags.join(" or ")
}

impl Current {
    /// Its transcript: as given, else found by its harness's adapter.
    fn transcript(&self, cwd: &Path) -> Option<PathBuf> {
        self.transcript
            .clone()
            .or_else(|| self.harness.adapter().transcript(&var, &self.session, cwd))
    }

    fn is(&self, b: &Binding) -> bool {
        b.harness == self.harness.name() && b.session == self.session
    }
}

/// Runs `op`, then applies `commit` to the thread store in `homes` of the project at or above
/// `cwd`, whatever `op` returned, so what it wrote before failing is kept. `op`'s error comes
/// first, the commit's then told ([`tell`]). A store this ai cannot read fails before `op` runs.
/// A commit made [`When::Later`] fails unseen, so the command tells of an earlier commit's
/// failure instead.
fn committing<T>(
    homes: &Homes,
    cwd: &Path,
    commit: write::Commit,
    op: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let store = Store::find_in(homes, cwd)?;
    let r = op();
    let c = store.as_ref().map_or(Ok(()), |s| {
        let when = commit.when;
        commit.apply(s)?;
        if when == When::Later {
            repo::tell_failed(s.homes());
        }
        Ok(())
    });
    match (r, c) {
        (Ok(v), Ok(())) => Ok(v),
        (Ok(_), Err(e)) => Err(e),
        (Err(e), Ok(())) => Err(e),
        (Err(e), Err(c)) => {
            tell(error::line(&c));
            Err(e)
        }
    }
}

impl Cli {
    /// Runs in the current directory on the user's homes, printing to stdout.
    pub fn exec(self) -> Result<ExitCode> {
        let cwd = env::current_dir().context("Cannot read the current directory.")?;
        let terminal = io::stdout().is_terminal();
        let grep = matches!(self.command, Some(Command::Grep { .. }));
        let cli = match self.command {
            // A reply needs no homes: without them it reads the session's transcript alone.
            Some(Command::Reply(r)) => {
                let out = &mut io::stdout().lock();
                return reply(&Homes::user(), &cwd, out, &r.refs, r.session);
            }
            command => Cli { command },
        };
        match Homes::user().and_then(|h| cli.run(&h, &cwd, &mut io::stdout().lock(), terminal)) {
            Err(e) if grep => Err(e.context(Trouble)),
            r => r,
        }
    }

    /// Runs in `cwd` on `homes`, printing to `out`; views, zooms, searches and indexes print whole on a
    /// `terminal`.
    /// Events commit the store: creating, renaming, moving or removing a thread, attaching,
    /// detaching, resuming, a build but the background summariser's, and the hook events of
    /// [`hook`] that write more than a sync. A sync, at a turn's end or by `ai thread sync`,
    /// leaves what it wrote for the next event's commit. The hook events only ask for their commit
    /// ([`When::Later`]); every other command tells of a failed one.
    pub fn run(
        self,
        homes: &Homes,
        cwd: &Path,
        out: &mut dyn Write,
        terminal: bool,
    ) -> Result<ExitCode> {
        // The bare form is the view, and takes no flags.
        let command = self.command.unwrap_or(Command::View {
            thread: None,
            session: Session {
                form: Some("ai thread view"),
                ..Session::default()
            },
        });
        let (msg, when) = match &command {
            Command::New { name } => (format!("ai thread new {name}"), When::Now),
            Command::Rename { old, new } => (format!("ai thread rename {old} {new}"), When::Now),
            Command::Remove { name } => (format!("ai thread remove {name}"), When::Now),
            Command::Restore { name, .. } => (format!("ai thread restore {name}"), When::Now),
            Command::Attach { name, .. } => (format!("ai thread attach {name}"), When::Now),
            Command::Detach { .. } => ("ai thread detach".into(), When::Now),
            Command::Build(b) if !b.background => match &b.target.thread {
                Some(name) => (format!("ai thread build {name}"), When::Now),
                None => ("ai thread build".into(), When::Now),
            },
            Command::Resume(_)
            | Command::Backup
            | Command::Move { .. }
            | Command::Hook { .. }
            | Command::Guard { .. }
            | Command::Reply(_) => {
                return command.dispatch(homes, cwd, out, terminal);
            }
            Command::List { .. }
            | Command::View { .. }
            | Command::Shape { .. }
            | Command::Zoom { .. }
            | Command::Grep { .. }
            | Command::Index { .. }
            | Command::Build(_)
            | Command::Sync { .. }
            | Command::Ingest { .. }
            | Command::SessionName { .. }
            | Command::PairName { .. } => {
                repo::tell_failed(homes);
                return command.dispatch(homes, cwd, out, terminal);
            }
        };
        committing(homes, cwd, write::Commit { msg, when }, || {
            command.dispatch(homes, cwd, out, terminal)
        })
    }
}

impl Command {
    /// Runs in `cwd` on `homes`, printing to `out`.
    fn dispatch(
        self,
        homes: &Homes,
        cwd: &Path,
        out: &mut dyn Write,
        terminal: bool,
    ) -> Result<ExitCode> {
        match self {
            Command::New { name } => new(homes, cwd, out, &name),
            Command::Rename { old, new } => rename(homes, cwd, out, &old, &new),
            Command::Move { thread, to } => move_thread(homes, cwd, out, &thread, &to),
            Command::Remove { name } => remove(homes, cwd, out, &name),
            Command::Restore { name, commit } => restore(homes, cwd, out, &name, &commit),
            Command::Resume(r) => r.run(homes, cwd),
            Command::List { session } => {
                // In colour on a terminal unless NO_COLOR is set or TERM is dumb, as anstream
                // decides for stdout; off a terminal only when CLICOLOR_FORCE is set, as it
                // decides for a stream that is no terminal.
                let choice = match terminal {
                    true => AutoStream::choice(&io::stdout()),
                    false => AutoStream::<Vec<u8>>::choice(&Vec::new()),
                };
                list(homes, cwd, out, session, choice != ColorChoice::Never)
            }
            Command::View { thread, session } => view(homes, cwd, out, thread, session, terminal),
            Command::Attach { name, session } => attach(homes, cwd, out, &name, session),
            Command::Detach { session } => detach(homes, cwd, out, session),
            Command::Zoom {
                target,
                id,
                tool_output,
            } => zoom(homes, cwd, out, target, &id, terminal, tool_output),
            Command::Grep {
                targets,
                pat,
                shown,
                tool_output,
            } => grep(
                homes,
                cwd,
                out,
                targets,
                &pat,
                &shown,
                tool_output,
                terminal,
            ),
            Command::Index { targets, asked } => index(homes, cwd, out, targets, &asked, terminal),
            Command::Build(a) => build_cmd(homes, cwd, out, a),
            Command::Backup => super::backup::check(homes, out, &mut io::stderr()),
            Command::Sync { session } => sync(homes, cwd, out, session),
            Command::Ingest { session, whole } => ingest(homes, cwd, out, session, whole),
            Command::Hook { harness } => hook(homes, cwd, out, harness, &mut io::stdin().lock()),
            Command::Guard {
                id,
                started,
                turn,
                stay,
            } => {
                let [turn, stay] = [turn, stay].map(Duration::from_millis);
                guard(Process { id, started }, turn, stay, &mut io::stdin().lock());
                Ok(ExitCode::SUCCESS)
            }
            Command::Reply(r) => reply(&Ok(homes.clone()), cwd, out, &r.refs, r.session),
            Command::SessionName { name } => session_name(homes, cwd, out, &name),
            Command::Shape { thread, session } => shape_cmd(homes, cwd, out, thread, session),
            Command::PairName {
                name,
                running,
                session,
            } => pair_name(homes, cwd, out, name, running, session),
        }
    }
}

fn not_attached() -> Result<ExitCode> {
    Ok(ExitCode::from(NOT_ATTACHED))
}

/// The thread `name`, else the one session `c` is attached to, else [`choose`]'s, of the
/// project at or above `cwd` in `homes`; with the session when it is attached to that thread.
/// `usage` shows how to name a thread.
fn pick(
    homes: &Homes,
    cwd: &Path,
    name: Option<String>,
    c: Option<Current>,
    usage: &str,
) -> Result<(Store, Thread, Option<Current>)> {
    let (store, thread, c, _) = pick_beside_own(homes, cwd, name, c, usage)?;
    Ok((store, thread, c))
}

/// What [`pick`] picks, then the name of the thread session `c` is attached to, whichever it
/// picks.
fn pick_beside_own(
    homes: &Homes,
    cwd: &Path,
    name: Option<String>,
    c: Option<Current>,
    usage: &str,
) -> Result<(Store, Thread, Option<Current>, Option<String>)> {
    let store = Store::open_in(homes, cwd)?;
    let attached = match &c {
        Some(c) => store
            .attached(c.harness.name(), &c.session)?
            .map(|(a, _)| a),
        None => None,
    };
    let own = attached.as_ref().map(|a| a.name().to_string());
    match (name, attached) {
        (Some(name), _) => {
            let thread = store.existing(&name)?;
            let c = c.filter(|_| own.as_ref() == Some(&name));
            Ok((store, thread, c, own))
        }
        (None, Some(thread)) => Ok((store, thread, c, own)),
        (None, None) => {
            let thread = choose(&store, c.is_some(), usage)?;
            Ok((store, thread, None, None))
        }
    }
}

/// The project's only thread, else one picked on a terminal, newest first (Esc cancels);
/// else an error listing them, newest first. `session`: the caller is a session attached to
/// none.
fn choose(store: &Store, session: bool, usage: &str) -> Result<Thread> {
    let mut threads = store.threads()?;
    match threads.len() {
        0 if session => bail!(
            "This session is not attached to a thread, and this project has none. Create one, then attach this session: ai thread new <name>; ai thread attach <name>"
        ),
        0 => bail!("No threads in this project. Create one: ai thread new <name>"),
        1 => return Ok(threads.remove(0)),
        _ => {}
    }
    let infos = store.list()?;
    let rows = table(&rows(&infos, None), plain);
    if io::stdin().is_terminal() && io::stderr().is_terminal() {
        let Some(i) = prompt::select("Which thread?", &rows)? else {
            bail!("No thread chosen.");
        };
        return store.thread(&infos[i].name);
    }
    let mut msg = match session {
        true => format!(
            "This session is not attached to a thread. Attach it with `ai thread attach <name>`, or name one: {usage}."
        ),
        false => format!("Name a thread: {usage}."),
    };
    msg += " This project's threads, newest first:";
    for r in rows {
        msg += &format!("\n  {r}");
    }
    bail!(msg)
}

/// A minute of `ts`, in UTC.
fn when(ts: &Timestamp) -> String {
    ts.strftime("%Y-%m-%d %H:%M").to_string()
}

/// The fields of `threads` in `list` and [`choose`], for [`table`]: each thread's name, turns
/// with their counts right-aligned, newest item, branches when more than one, and its
/// description in `settings` when given.
fn rows(
    threads: &[ThreadInfo],
    settings: Option<&BTreeMap<String, settings::Thread>>,
) -> Vec<[String; 5]> {
    let digits = |t: &ThreadInfo| t.turns.to_string().len();
    let width = threads.iter().map(digits).max().unwrap_or(0);
    threads
        .iter()
        .map(|t| {
            let pad = " ".repeat(width - digits(t));
            [
                t.name.clone(),
                format!("{pad}{}", plural(t.turns as u64, "turn")),
                t.newest.as_ref().map_or("-".into(), |h| when(&h.ts)),
                match t.tips.len() {
                    0 | 1 => String::new(),
                    n => format!("{n} branches"),
                },
                settings
                    .and_then(|s| description(s, &t.name))
                    .unwrap_or_default(),
            ]
        })
        .collect()
}

/// `rows` in columns two spaces apart, each as wide as its widest field; a column empty in
/// every row is left out, and no line ends in a space. The field in row `i`, column `c` is
/// written in `style(i, c)`, the padding after it plain.
fn table<const N: usize>(
    rows: &[[String; N]],
    style: impl Fn(usize, usize) -> Style,
) -> Vec<String> {
    let mut widths = [0; N];
    for row in rows {
        for (w, field) in widths.iter_mut().zip(row) {
            *w = (*w).max(field.chars().count());
        }
    }
    rows.iter()
        .enumerate()
        .map(|(i, row)| {
            let fields: Vec<String> = row
                .iter()
                .zip(widths)
                .enumerate()
                .filter(|&(_, (_, w))| w > 0)
                .map(|(c, (field, w))| {
                    let pad = " ".repeat(w - field.chars().count());
                    match field.is_empty() {
                        true => pad,
                        false => {
                            let s = style(i, c);
                            format!("{s}{field}{s:#}{pad}")
                        }
                    }
                })
                .collect();
            fields.join("  ").trim_end().to_string()
        })
        .collect()
}

/// No style: for a [`table`] in plain text.
fn plain(_: usize, _: usize) -> Style {
    Style::new()
}

/// How many entries the view shows at each level where `store` was found: `[thread.view]`.
fn counts(store: &Store) -> Result<Counts> {
    Counts::read(&store.settings())
}

/// The branch a command reads in `s`: session `c`'s (to its newest item, else its graft), else
/// the thread's newest, its view by `counts`; `None` while it holds no item.
fn read_branch(s: &Snapshot, c: Option<&Current>, counts: Counts) -> Result<Option<Branch>> {
    match c {
        Some(c) => match s.binding(c.harness.name(), &c.session)? {
            Some(b) if b.tip.or(b.graft).is_some() => Ok(Some(Branch::session(s, &b, counts)?)),
            _ => Ok(None),
        },
        None => match s.tips()?.last() {
            Some(&tip) => Ok(Some(Branch::load(s, Some(tip), counts)?)),
            None => Ok(None),
        },
    }
}

/// The view of the branch `c` reads in snapshot `s` of thread `t` in `store`, by `counts`, as its
/// [`Branch::entries`], with what it says of the thread's part beside its pair ([`role`]) when
/// `c`, the session attached to `t`, is there to be told. `None` while that branch holds no
/// item, unless the view has a role to tell: a new pair, and a new thread whose pair is made,
/// have theirs from their first session.
fn view_in(
    store: &Store,
    t: &Thread,
    s: &Snapshot,
    c: Option<&Current>,
    counts: Counts,
) -> Result<Option<Vec<String>>> {
    let has_pair = match pair(t.name()) {
        Some(p) => store.thread(&p)?.exists()?,
        None => false,
    };
    let role = role(t.name(), has_pair);
    let branch = match (read_branch(s, c, counts)?, c, &role) {
        (Some(b), _, _) => b,
        (None, Some(_), Some(_)) => Branch::load(s, None, counts)?.attached(),
        _ => return Ok(None),
    };
    Ok(Some(branch.entries(t.name(), role.as_deref())))
}

/// What a reader is told in place of the view of thread `t`, which holds nothing.
fn nothing_yet(t: &Thread) -> String {
    format!("Thread {} holds nothing yet.\n", t.name())
}

/// The thread's latest snapshot, once the lines the view of `branch` (read in it) needs are
/// written: built, waiting first for a running summariser, however long either takes, again
/// while a build writes some and the branch still needs more. Else an error naming each line
/// that failed, or how many lines a build could not write.
fn ready(
    store: &Store,
    t: &Thread,
    branch: impl Fn(&Snapshot) -> Result<Option<Branch>>,
) -> Result<Snapshot> {
    let mut built: Option<Built> = None;
    loop {
        let snap = t.snapshot()?;
        let keys = branch(&snap)?.map_or_else(Vec::new, |b| b.needed());
        if keys.is_empty() {
            return Ok(snap);
        }
        if let Some(b) = &built
            && (b.lines == 0 || !b.failed.is_empty())
        {
            let name = t.name();
            let mut msg = match b.failed.len() {
                0 => format!(
                    "Cannot build the view of thread {name}: it still lacks {}.",
                    plural(keys.len() as u64, "line")
                ),
                n => format!(
                    "Cannot build the view of thread {name}: {} failed.",
                    plural(n as u64, "line")
                ),
            };
            for f in failures(&snap, &b.failed)? {
                msg += &format!("\n{f}");
            }
            bail!("{msg}\nWrite them, then try again: ai thread build -t {name}")
        }
        built = Some(build(
            store,
            t,
            &|| store.backend(t, None),
            &keys,
            &Progress::quiet(),
        )?);
    }
}

/// Each failed line as `Failed <id>: <error>`, by its id in `snap`.
fn failures(snap: &Snapshot, failed: &[(Key, String)]) -> Result<Vec<String>> {
    let roll = Rollup::new(&snap.tree()?);
    Ok(failed
        .iter()
        .map(|(k, e)| format!("Failed {}: {e}", roll.id(*k)))
        .collect())
}

/// Starts the thread's background summariser, unless `ai.toml` sets
/// `[thread] summarise-in-background` false.
fn start_summariser(homes: &Homes, cwd: &Path, thread: &str) -> Result<()> {
    let store = Store::open_in(homes, cwd)?;
    store.spawn_summariser(&store.thread(thread)?)?;
    Ok(())
}

/// Commits the store as resuming thread `name`, then runs `command`, a harness's, in place of
/// this process.
fn exec(store: &Store, name: &str, mut command: process::Command) -> Result<ExitCode> {
    write::Commit {
        msg: format!("ai thread resume {name}"),
        when: When::Now,
    }
    .apply(store)?;
    let e = command.exec();
    Err(e).with_context(|| format!("Cannot start {}.", command.get_program().display()))
}

/// Creates thread `name`, and says the command that starts it: with `--harness` unless an
/// `ai.toml` names a harness ai can start for its first session ([`Table::first_harness`]).
fn new(homes: &Homes, cwd: &Path, out: &mut dyn Write, name: &str) -> Result<ExitCode> {
    let store = Store::open_in(homes, cwd)?;
    nameable(&store, name)?;
    write::Create {
        thread: name.into(),
    }
    .apply(&store)?;
    let resume = format!("ai thread resume {name}");
    let start = match Table::first_harness(&store.settings()) {
        Ok(Some(h)) if h.adapter().launcher().is_some() => format!("Start it: {resume}"),
        Ok(None) => format!(
            "No ai.toml sets [thread] harness, the harness its first session starts in: choose \
             one with `ai init`, or start it now: {}",
            flags(Some(&resume), &Harness::runnable())
        ),
        _ => format!("Start it: {}", flags(Some(&resume), &Harness::runnable())),
    };
    writeln!(out, "Created thread {name}. {start}")?;
    Ok(ExitCode::SUCCESS)
}

/// Renames thread `old` to `new`, then tells on stderr what still goes by the old name, changing
/// none of it: each session of the thread that runs, with what the user types there to name it
/// again ([`crate::harness::Naming::renaming`]), and each place a settings file names `old`. A
/// session of a harness whose sessions ai gives no name goes by none, and its harness is not
/// asked. A check that fails stops only itself: a harness that cannot tell which of its sessions
/// run is told of beside what the others told.
fn rename(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    old: &str,
    new: &str,
) -> Result<ExitCode> {
    let store = Store::open_in(homes, cwd)?;
    nameable(&store, new)?;
    let rename = write::Rename {
        old: old.into(),
        new: new.into(),
    };
    let thread = rename.apply(&store, |t| {
        eprintln!("Waiting for thread {t}'s summariser to finish.")
    })?;
    writeln!(out, "Renamed thread {old} to {new}.")?;
    match store.address(new) {
        Ok(address) => {
            let named = |h: Harness| {
                let typed = h.adapter().naming()?.renaming(&address);
                Some(format!("Name it again there: {typed}"))
            };
            let cannot = |e: &anyhow::Error, named: &str| {
                eprintln!(
                    "Cannot tell whether thread {new}'s sessions are running: {}. One that \
                     runs keeps its old name. {named}",
                    error::line(e)
                )
            };
            let asked = attached(&thread)
                .and_then(|sessions| running(&thread, &sessions, |h| named(h).is_some()));
            match asked {
                Ok(asked) => {
                    for (harness, live) in asked {
                        let named = named(harness).unwrap_or_default();
                        match live {
                            Ok(live) => {
                                for Live { session, name } in live {
                                    match name {
                                        Some(t) if t == address => {}
                                        Some(t) => eprintln!(
                                            "Session {harness} {session} still runs as {t}. \
                                             {named}"
                                        ),
                                        None => eprintln!(
                                            "Session {harness} {session} runs without a name. \
                                             {named}"
                                        ),
                                    }
                                }
                            }
                            Err(e) => cannot(&e, &named),
                        }
                    }
                }
                Err(e) => {
                    let named: Vec<String> = Harness::ALL.into_iter().filter_map(named).collect();
                    cannot(&e, &named.join(" "));
                }
            }
        }
        Err(e) => eprintln!("{}", error::line(&e)),
    }
    mentions(
        &store,
        old,
        &format!(
            "{} no longer applies here: {new} reads {}.",
            header(old),
            header(new)
        ),
        true,
    );
    Ok(ExitCode::SUCCESS)
}

/// Removes thread `name` unless a session attached to it runs, prints how to restore it, then
/// names on stderr each place a settings file still names it, changing none.
fn remove(homes: &Homes, cwd: &Path, out: &mut dyn Write, name: &str) -> Result<ExitCode> {
    let store = Store::open_in(homes, cwd)?;
    let remove = write::Remove {
        thread: name.into(),
    };
    let removed = remove.apply(
        &store,
        |t| eprintln!("Waiting for thread {t}'s summariser to finish."),
        |sessions| refuse_running(&store, name, sessions),
    )?;
    match &removed.commit {
        Some(c) => writeln!(
            out,
            "Removed thread {name}. Restore it: ai thread restore {name} --commit {c}"
        )?,
        None => writeln!(
            out,
            "Removed thread {name}, which held nothing. Make it again: ai thread new {name}"
        )?,
    }
    mentions(
        &store,
        name,
        &format!("{} applies to no thread now.", header(name)),
        true,
    );
    removed.delete()?;
    Ok(ExitCode::SUCCESS)
}

/// Moves `thread`, `<project>.<thread>`, to the project `to` names, unless a session attached
/// to it runs; then tells on stderr what the settings say of it that changed, changing none:
/// each `[threads.<name>]` table that no longer applies to it, each that now does, and whether it
/// was its project's default thread. A project's own `ai.toml` is read only in a checkout of it,
/// and that it was not is told. Last it commits `~/ai`, both projects' folders in one commit.
fn move_thread(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    thread: &str,
    to: &str,
) -> Result<ExitCode> {
    let (folder, old) = split_address(thread)?;
    let from = project_store(homes, cwd, folder)?;
    let (target, new) = target(homes, cwd, to, old)?;
    nameable(&target, new)?;
    let moving = write::Move {
        old: old.into(),
        new: new.into(),
    };
    moving.apply(
        &from,
        &target,
        |t| eprintln!("Waiting for thread {t}'s summariser to finish."),
        |sessions| refuse_running(&from, old, sessions),
    )?;
    let is = target.address(new)?;
    writeln!(out, "Moved thread {thread} to {is}.")?;
    let renamed = old != new;
    mentions(
        &from,
        old,
        &format!("{} no longer applies to {is}.", header(old)),
        renamed,
    );
    mentions(
        &target,
        new,
        &format!("{} applies to {is} now.", header(new)),
        renamed,
    );
    let unread = [
        (
            &from,
            format!(
                "a {} table there no longer applies to {is}, and a [thread] default \
                 there may name {old}",
                header(old)
            ),
        ),
        (
            &target,
            format!("a {} table there applies to {is} now", header(new)),
        ),
    ];
    for (store, say) in unread {
        if store.project().is_err() {
            let folder = store
                .dir()
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            eprintln!(
                "Project {folder}'s own {FILE}, in its checkouts, was not read, as this ran \
                 outside them: {say}."
            );
        }
    }
    match Table::read(&from.settings()) {
        Ok(t) if t.default_thread() == old => eprintln!(
            "{old} was project {folder}'s default thread: ai thread resume there, given no \
             thread, finds none now."
        ),
        Ok(_) => {}
        Err(e) => eprintln!(
            "Cannot check project {folder}'s default thread: {}",
            error::line(&e)
        ),
    }
    write::commit_asked(homes, &Settings::find(homes, cwd))?;
    Ok(ExitCode::SUCCESS)
}

/// The store of the project whose folder of `~/ai/projects` is named `folder`: as its checkout
/// finds it when `cwd` is in one, so every settings file of the project is read; else by the
/// folder's name.
fn project_store(homes: &Homes, cwd: &Path, folder: &str) -> Result<Store> {
    let named = Store::named(homes, folder, cwd)?;
    match Project::find(homes, cwd)? {
        Some(p) if p.id == named.id() => Store::open_in(homes, cwd),
        _ => Ok(named),
    }
}

/// The store and the thread's name `to` names for thread `old`: `<project>`, where the thread
/// keeps its name, or `<project>.<new name>`, split at its first dot, since a project's name holds
/// none.
fn target<'a>(homes: &Homes, cwd: &Path, to: &'a str, old: &'a str) -> Result<(Store, &'a str)> {
    let (folder, name) = to.split_once('.').unwrap_or((to, old));
    Ok((project_store(homes, cwd, folder)?, name))
}

/// Restores thread `name` from `commit` of `~/ai`, then names on stderr each session it no longer
/// holds attached.
fn restore(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    name: &str,
    commit: &str,
) -> Result<ExitCode> {
    let restored = write::Restore {
        thread: name.into(),
        commit: commit.into(),
    }
    .apply(&Store::open_in(homes, cwd)?)?;
    writeln!(out, "Restored thread {name}.")?;
    for (harness, session, owner) in restored.detached {
        eprintln!(
            "Session {harness} {session} is attached to {owner} now, so {name} holds it detached."
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// The sessions attached to `thread`, by harness and session id.
fn attached(thread: &Thread) -> Result<Vec<(String, String)>> {
    Ok(thread
        .snapshot()?
        .bindings()?
        .into_iter()
        .filter(Binding::is_attached)
        .map(|b| (b.harness, b.session))
        .collect())
}

/// A session that runs on this machine: its id, and its name in its harness if the harness
/// tells one.
struct Live {
    session: String,
    name: Option<String>,
}

impl Live {
    /// How a message names it: its harness, its id, then its name in brackets if it has one.
    fn label(&self, harness: Harness) -> String {
        match &self.name {
            Some(name) => format!("{harness} {} ({name})", self.session),
            None => format!("{harness} {}", self.session),
        }
    }
}

/// What one harness told of a thread's sessions: those that run on this machine, or why it
/// cannot tell.
type Told = (Harness, Result<Vec<Live>>);

/// What each harness tells of `sessions` of `thread`: those that run on this machine, or why
/// it cannot tell. One harness's error keeps back none of what the others told. The harnesses
/// are those of [`Harness::ALL`] that `ask` picks and that have a session among `sessions`, in
/// that order, each with its sessions in the order given. A harness is asked
/// ([`crate::harness::Adapter::running`]) under ai's own environment and under each
/// configuration folder the thread's sessions of it were started under, which the thread's
/// bindings tell; they are read once, and not at all when no harness is asked. A session of a
/// harness ai does not know is taken as not running.
fn running(
    thread: &Thread,
    sessions: &[(String, String)],
    ask: impl Fn(Harness) -> bool,
) -> Result<Vec<Told>> {
    let of = |h: Harness| -> Vec<&str> {
        let ours = sessions.iter().filter(|(name, _)| name == h.name());
        ours.map(|(_, s)| s.as_str()).collect()
    };
    let asked: Vec<Harness> = Harness::ALL
        .into_iter()
        .filter(|h| !of(*h).is_empty() && ask(*h))
        .collect();
    if asked.is_empty() {
        return Ok(Vec::new());
    }
    let bindings = thread.snapshot()?.bindings()?;
    let told = asked.into_iter().map(|harness| {
        let ours = of(harness);
        let configs: Vec<PathBuf> = bindings
            .iter()
            .filter(|b| b.harness == harness.name() && ours.contains(&b.session.as_str()))
            .filter_map(|b| b.config.clone())
            .collect();
        let live = harness.adapter().running(&var, &configs).map(|mut live| {
            let named = |s: &str| {
                let name = live.remove(s)?;
                Some(Live {
                    session: s.to_string(),
                    name,
                })
            };
            ours.into_iter().filter_map(named).collect()
        });
        (harness, live)
    });
    Ok(told.collect())
}

/// Those of `sessions` of thread `name` in `store` that run on this machine, each with its
/// harness, as [`running`] finds them asking every harness; an error saying it cannot tell if
/// any harness cannot.
fn running_in(
    store: &Store,
    name: &str,
    sessions: &[(String, String)],
) -> Result<Vec<(Harness, Live)>> {
    let all = || -> Result<_> {
        let mut out = Vec::new();
        for (harness, live) in running(&store.thread(name)?, sessions, |_| true)? {
            out.extend(live?.into_iter().map(|live| (harness, live)));
        }
        Ok(out)
    };
    all().map_err(|e| {
        anyhow!(
            "Cannot tell whether thread {name}'s sessions are running: {}.",
            error::line(&e)
        )
    })
}

/// An error naming each of `sessions` of thread `name` that runs on this machine.
fn refuse_running(store: &Store, name: &str, sessions: &[(String, String)]) -> Result<()> {
    let running: Vec<String> = running_in(store, name, sessions)?
        .iter()
        .map(|(harness, live)| live.label(*harness))
        .collect();
    match running.as_slice() {
        [] => Ok(()),
        [one] => bail!("Thread {name}'s session {one} is running. End it, then try again."),
        many => bail!(
            "Thread {name}'s sessions {} are running. End them, then try again.",
            many.join(", ")
        ),
    }
}

/// Names on stderr each `[threads.<name>]` table a settings file holds: its file and line, then
/// `say`; the user's own file, whose tables apply in every project, is left out unless `user`. A
/// file it cannot read stops only this check.
fn mentions(store: &Store, name: &str, say: &str, user: bool) {
    match store.settings().mentions(name) {
        Ok(found) => {
            let own = store.homes().settings();
            for m in found.into_iter().filter(|m| user || m.path != own) {
                eprintln!("{}:{}: {say}", file::pretty(&m.path), m.line);
            }
        }
        Err(e) => eprintln!("Cannot check the settings for {name}: {}", error::line(&e)),
    }
}

/// Thread `name`'s `[threads.<name>]` instructions, read now and joined by blank lines in the
/// settings' order; `None` when they name none.
fn instructions(store: &Store, name: &str) -> Result<Option<String>> {
    let thread = store.settings().thread(name)?;
    let paths = thread.as_ref().map_or(&[][..], |t| &t.instructions);
    if paths.is_empty() {
        return Ok(None);
    }
    paths
        .iter()
        .map(|p| {
            fs::read_to_string(p).at(p).map_err(|e| {
                anyhow!(
                    "Cannot read thread {name}'s instructions: {}",
                    error::line(&e)
                )
            })
        })
        .collect::<Result<Vec<_>>>()
        .map(|texts| Some(texts.join("\n\n")))
}

/// Where thread `name` starts: its `[threads.<name>]` worktree, canonical as the harness sees it,
/// else `cwd`. A worktree must exist and be a git worktree of this checkout, so the session's
/// hooks find this store.
fn worktree(store: &Store, cwd: &Path, name: &str) -> Result<PathBuf> {
    let thread = store.settings().thread(name)?;
    let Some(dir) = thread.as_ref().and_then(|t| t.worktree.as_deref()) else {
        return Ok(cwd.to_path_buf());
    };
    if !dir.is_dir() {
        bail!(
            "Thread {name}'s worktree {} does not exist. Create it: git worktree add {}",
            file::pretty(dir),
            dir.display()
        );
    }
    let dir = fs::canonicalize(dir).at(dir)?;
    if !store.holds(&dir) {
        let project = store.project()?;
        bail!(
            "Thread {name}'s worktree {} does not share this project's threads: make it a checkout \
             of {}, holding an {FILE} with the id {}.",
            file::pretty(&dir),
            file::pretty(&project.home),
            project.id
        );
    }
    Ok(dir)
}

/// The folder a session that runs in `dir`, in a checkout of `store`'s project, keeps its
/// temporary files in ([`Project::tmp`]). `None` where it cannot be made, which is told: the
/// session starts all the same, and keeps them where its environment says.
fn tmp(store: &Store, dir: &Path) -> Option<PathBuf> {
    match Project::require(store.homes(), dir).and_then(|p| p.tmp()) {
        Ok(tmp) => Some(tmp),
        Err(e) => {
            tell(format!(
                "Cannot keep the session's temporary files in the project's .ai/tmp: {}",
                error::line(&e)
            ));
            None
        }
    }
}

/// The name of thread `name`'s sessions of `h`, its address: see [`Store::address`]. `None` for
/// a harness whose sessions ai gives no name ([`crate::harness::Adapter::naming`]).
fn title(store: &Store, h: Harness, name: &str) -> Result<Option<String>> {
    let Some(naming) = h.adapter().naming() else {
        return Ok(None);
    };
    Ok(Some(naming.name(&store.address(name)?)?.to_string()))
}

/// Refuses `name` for a thread of `store` when a harness that names its sessions would cut its
/// address, the name they go by ([`crate::harness::Naming::name`]), so `ai thread new`, `rename`
/// and `move` refuse it before they write anything. A name or a project's folder an address can't
/// hold is left to the error of what follows.
fn nameable(store: &Store, name: &str) -> Result<()> {
    let Ok(address) = store.address(name) else {
        return Ok(());
    };
    for h in Harness::ALL {
        if let Some(naming) = h.adapter().naming() {
            naming.name(&address)?;
        }
    }
    Ok(())
}

/// The name of thread `name`'s sessions of `h`, as [`title`] gives it, for a command that prints
/// it; an error for a harness whose sessions ai gives no name.
fn titled(store: &Store, h: Harness, name: &str) -> Result<String> {
    title(store, h, name)?.with_context(|| format!("ai gives {h} sessions no name."))
}

/// Prints the name of thread `name`'s Claude Code sessions. The harness is the caller's, not
/// one read from the thread: a thread holds sessions of any harness and has none of its own,
/// and the one caller is Claude Code's plugin, which names the session it runs in.
fn session_name(homes: &Homes, cwd: &Path, out: &mut dyn Write, name: &str) -> Result<ExitCode> {
    let store = Store::open_in(homes, cwd)?;
    store.existing(name)?;
    writeln!(out, "{}", titled(&store, Harness::Claude, name)?)?;
    Ok(ExitCode::SUCCESS)
}

/// Prints the name of the Claude Code sessions of the other side of thread `name`, else of the
/// one session `s` is attached to: its pair's, or, for a pair, its thread's. With `running`, one
/// line of JSON that also says whether one of that side's attached sessions runs on this
/// machine, as [`refuse_running`] tells. [`NOT_ATTACHED`] when no thread is named and the
/// session is attached to none, and the error [`NoPair`] when the thread has no other side. The
/// name is Claude Code's, as [`session_name`]'s is: its plugin sends the other side a message by
/// it, and only a Claude Code session goes by a name.
fn pair_name(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    name: Option<String>,
    running: bool,
    s: Session,
) -> Result<ExitCode> {
    let (store, name) = match name {
        Some(name) => (Store::open_in(homes, cwd)?, name),
        None => {
            let attached = match (s.current()?, Store::find_in(homes, cwd)?) {
                (Some(c), Some(store)) => store
                    .attached(c.harness.name(), &c.session)?
                    .map(|(t, _)| (store, t.name().to_string())),
                _ => None,
            };
            match attached {
                Some(found) => found,
                None => return not_attached(),
            }
        }
    };
    store.existing(&name)?;
    let other = match (paired(&name), pair(&name)) {
        (Some(thread), _) => thread.to_string(),
        (None, Some(p)) if store.thread(&p)?.exists()? => p,
        (None, Some(p)) => bail!(NoPair(format!(
            "Thread {name} has no pair. Create it: ai thread new {p}"
        ))),
        (None, None) => bail!(NoPair(format!(
            "Thread {name} has no pair: it is a child thread, and not a pair itself."
        ))),
    };
    let address = titled(&store, Harness::Claude, &other)?;
    if !running {
        writeln!(out, "{address}")?;
        return Ok(ExitCode::SUCCESS);
    }
    let t = store.existing(&other)?;
    let live = !running_in(&store, &other, &attached(&t)?)?.is_empty();
    let report = serde_json::json!({"thread": other, "name": address, "running": live});
    writeln!(out, "{report}")?;
    Ok(ExitCode::SUCCESS)
}

/// A new session of `h`, which `launcher` starts, attached to thread `name` and named by its
/// address in a harness whose sessions ai names, in its worktree with its instructions, bound
/// with its transcript when the harness names it before the session writes it, once the lines
/// its view needs are written. `notice`, if given, is said once the harness has made the session
/// known.
fn launch(
    homes: &Homes,
    cwd: &Path,
    h: Harness,
    launcher: &dyn Launcher,
    name: &str,
    args: &[String],
    notice: Option<&str>,
) -> Result<ExitCode> {
    let store = Store::open_in(homes, cwd)?;
    let t = store.existing(name)?;
    let dir = worktree(&store, cwd, name)?;
    let instructions = instructions(&store, name)?;
    let title = title(&store, h, name)?;
    let counts = counts(&store)?;
    let tmp = tmp(&store, &dir);
    let launch = Launch {
        dir: &dir,
        name: title.as_deref(),
        instructions: instructions.as_deref(),
        args,
        tmp: tmp.as_deref(),
    };
    // Asked before the view is built, which writes to the store: the harness only makes the
    // session known, so a build that then fails leaves nothing of it behind.
    let start = launcher.start(&var, &launch)?;
    if let Some(notice) = notice {
        eprintln!("{notice}");
    }
    ready(&store, &t, |s| {
        s.graft()?
            .map(|g| Branch::load(s, Some(g), counts))
            .transpose()
    })?;
    write::Attach {
        thread: name.into(),
        harness: h.name().into(),
        session: start.session.session,
        transcript: start.session.transcript,
    }
    .apply(&store)?;
    exec(&store, name, start.command)
}

/// The thread's newest session, resumed attached in the directory it ran in, with the thread's
/// instructions; one that ran outside this project, as a thread moved from another does,
/// resumes where a new one would start ([`worktree`]), which Claude Code finds it from by its
/// id. A new one when the thread has none, when [`How::New`] asks for one, or when `harness` names
/// another harness than the newest session's, which it says: an older session of `harness` is
/// not continued, as it lacks every turn since. A session that runs on this machine, by its
/// harness's list or as one that `ai app` holds ([`Store::hold`]), is refused before anything is
/// restored or attached, naming it and the folder its transcript records, or the process, and
/// saying `--new` starts another; one whose harness fails to tell whether it runs is resumed,
/// saying so. With [`How::ContinueOnly`] that one is refused too, and so is a thread
/// that would get a new session. A session that can't be resumed is refused, saying why and what
/// can be done: with [`How::Restored`], its files that no longer hold what the thread read are
/// first put back from the backup. Either way the session is named by the thread's address, in a
/// harness whose sessions ai names.
///
/// The harness is `harness`, else the newest session's, else, for a thread with none,
/// [`Table::first_harness`]'s; with none of them it is refused, naming `ai init`. A newest
/// session of a harness ai does not know is an error unless `harness` is given. So is a harness
/// whose sessions ai can neither start nor resume, before anything is restored, built or
/// attached: the error says where the harness came from, and the command that starts a session
/// in one ai can run.
///
/// The newest session is the one furthest along the thread, of any harness, by its newest
/// item, else by the item it goes on from, and of two as far, the one attached last: a session
/// `/fold` started comes before the one it took over from. A session with no item, and no
/// transcript or one that records no folder it ran in, as one Claude Code has only titled, holds
/// nothing to continue, and is passed over: a thread with only such sessions is as one with none.
/// One with such a transcript that runs is not: the user is told to go to it.
fn resume(
    homes: &Homes,
    cwd: &Path,
    name: &str,
    harness: Option<Harness>,
    args: &[String],
    how: How,
) -> Result<ExitCode> {
    let new = how == How::New;
    let store = Store::open_in(homes, cwd)?;
    let t = store.existing(name)?;
    let is_file = |b: &Binding| b.transcript.as_deref().is_some_and(Path::is_file);
    let far = |b: &Binding| (b.tip.or(b.graft), b.attached);
    let (held, empty): (Vec<Binding>, Vec<Binding>) = t
        .snapshot()?
        .bindings()?
        .into_iter()
        .filter(|b| b.tip.is_some() || is_file(b))
        .partition(|b| b.tip.is_some() || has_begun(b));
    let newest = held.into_iter().max_by_key(far);
    let later = empty
        .into_iter()
        .filter(|b| newest.as_ref().is_none_or(|n| far(b) > far(n)))
        .max_by_key(far);
    // One the harness cannot tell of is passed over, as one that does not run.
    let runs = |b: &Binding| {
        let live = running_in(&store, name, &[(b.harness.clone(), b.session.clone())]);
        live.is_ok_and(|live| !live.is_empty())
    };
    let newest = later.filter(|b| !new && runs(b)).or(newest);
    let h = match (harness, &newest) {
        (Some(h), _) => h,
        (None, Some(b)) => b.harness.parse().map_err(|_| {
            let command = format!("ai thread resume {name}");
            anyhow!(
                "Thread {name}'s newest session is a {} one, a harness this ai does not know. \
                 Start a new session in one it can run: {}",
                b.harness,
                flags(Some(&command), &Harness::runnable())
            )
        })?,
        (None, None) => match Table::first_harness(&store.settings())? {
            Some(h) => h,
            None => {
                let command = match new {
                    true => format!("ai thread resume {name} --new"),
                    false => format!("ai thread resume {name}"),
                };
                bail!(
                    "Thread {name} has no session to continue, and no ai.toml sets [thread] \
                     harness, the harness a thread's first session starts in. Choose one with \
                     `ai init`, or name one: {}",
                    flags(Some(&command), &Harness::runnable())
                )
            }
        },
    };
    let continued = newest.as_ref().filter(|b| !new && b.harness == h.name());
    // Refused before anything is restored, built or attached, saying where `h` came from.
    let Some(launcher) = h.adapter().launcher() else {
        let from = match (continued, harness, &newest) {
            (None, Some(_), _) => format!("--harness names {h}"),
            (_, _, Some(_)) => format!("Thread {name}'s newest session is a {h} one"),
            (_, _, None) => format!(
                "Thread {name} has no session to continue, and thread.harness in ai.toml \
                 names {h}"
            ),
        };
        let (verb, instead) = match continued {
            Some(_) => ("resume", "Start a new session from the thread's view"),
            None => ("start", "Start a session in another harness"),
        };
        let command = match new {
            true => format!("ai thread resume {name} --new"),
            false => format!("ai thread resume {name}"),
        };
        bail!(
            "{from}. ai thread cannot {verb} {h} sessions yet. {instead}: {}",
            flags(Some(&command), &Harness::runnable())
        )
    };
    let b = match (continued, &newest) {
        (Some(b), _) => b,
        _ if how == How::ContinueOnly => bail!(
            "Thread {name} has no {h} session to continue. Start one: ai thread resume {name}"
        ),
        (None, Some(b)) if !new => {
            let notice = format!(
                "Thread {name}'s newest session is a {} one; starting a new {h} session from the \
                 thread's view.",
                b.harness
            );
            return launch(homes, cwd, h, launcher, name, args, Some(&notice));
        }
        _ => return launch(homes, cwd, h, launcher, name, args, None),
    };
    // Refused before anything is restored or attached: a second process on one session. One that
    // is to hold the session does so from here on, with the id that the harness then has.
    let holder = match how {
        How::ContinueOnly => store.hold(&b.harness, &b.session, Process::this()?)?,
        _ => store.holder(&b.harness, &b.session)?,
    };
    if let Some(holder) = holder {
        eprintln!(
            "Cannot resume {name}: ai app has session {} {} open, through process {id}. That ends by \
             itself once the session has been idle for {} minutes, or within about {} minutes after \
             ai app was stopped. To end it now: kill {id}",
            b.harness,
            b.session,
            IDLE.as_secs() / 60,
            TURN.as_secs() / 60,
            id = holder.id
        );
        eprintln!("Or start a new session beside it: ai thread resume {name} --new");
        return Ok(ExitCode::FAILURE);
    }
    // A harness that cannot tell lets it go on, as it did before ai asked.
    match running_in(&store, name, &[(b.harness.clone(), b.session.clone())]) {
        Ok(live) => {
            if let Some((_, live)) = live.first() {
                let ran = (b.transcript.as_deref())
                    .filter(|p| p.is_file())
                    .and_then(|p| h.adapter().ran_in(p).ok().flatten())
                    .map(|d| format!(" in {}", file::pretty(&d)))
                    .unwrap_or_default();
                eprintln!(
                    "Cannot resume {name}: session {} is running{ran}. Go to it, or end it, \
                     then try again.",
                    live.label(h)
                );
                eprintln!("Start a new session instead: ai thread resume {name} --new");
                return Ok(ExitCode::FAILURE);
            }
        }
        Err(e) if how == How::ContinueOnly => return Err(e),
        Err(e) => eprintln!("{} Resuming session {} anyway.", error::line(&e), b.session),
    }
    let title = title(&store, h, name)?;
    let host = backup::host()?;
    let versions = t.snapshot()?.versions()?;
    let mine: Vec<&Version> = versions
        .iter()
        .filter(|v| v.harness == b.harness && v.session == b.session)
        .collect();
    let damaged = source::damaged(&mine, &host)?;
    if how == How::Restored && !damaged.is_empty() {
        let restored = source::restore(store.homes(), &host, &damaged)?;
        for p in &restored.passed {
            eprintln!("{p}");
        }
        for (from, to) in restored.aside {
            eprintln!(
                "Set {} aside as {}.",
                file::pretty(&from),
                file::pretty(&to)
            );
        }
        eprintln!(
            "Brought {} of session {} back from the backup.",
            plural(restored.files as u64, "file"),
            b.session
        );
        return resume(homes, cwd, name, harness, args, How::Newest);
    }
    let why = match (damaged.first(), &b.transcript) {
        (Some(v), _) => {
            let more = match damaged.len() {
                1 => String::new(),
                n => format!(", and {} more of it no longer hold what it read", n - 1),
            };
            format!("{}{more}", hurt(v, &b.session)?)
        }
        (None, None) => format!("session {} has no transcript", b.session),
        (None, Some(p)) if !p.is_file() => format!(
            "the transcript of session {} is gone, and the thread read nothing of it",
            b.session
        ),
        (None, Some(p)) => match h.adapter().ran_in(p)? {
            Some(ran) => {
                let dir = if store.holds(&ran) {
                    ran.clone()
                } else {
                    worktree(&store, cwd, name)?
                };
                let instructions = instructions(&store, name)?;
                let tmp = tmp(&store, &dir);
                let launch = Launch {
                    dir: &dir,
                    name: title.as_deref(),
                    instructions: instructions.as_deref(),
                    args,
                    tmp: tmp.as_deref(),
                };
                let command = launcher.resume(&b.session, &launch)?;
                write::Attach {
                    thread: name.into(),
                    harness: h.name().into(),
                    session: b.session.clone(),
                    transcript: Some(p.clone()),
                }
                .apply(&store)?;
                if dir != ran {
                    eprintln!(
                        "Session {} ran in {}; resuming it in {}.",
                        b.session,
                        file::pretty(&ran),
                        file::pretty(&dir)
                    );
                }
                return exec(&store, name, command);
            }
            None => format!("the transcript of session {} names no directory", b.session),
        },
    };
    eprintln!("Cannot resume {name}: {why}.");
    if !damaged.is_empty() {
        match source::fetch(store.homes(), &host, &damaged) {
            Ok(fetched) => {
                for p in &fetched.passed {
                    eprintln!("{p}");
                }
                eprintln!(
                    "The backup holds what the thread read. Put it back, then resume: \
                     ai thread resume {name} --restore"
                );
            }
            Err(e) => eprintln!("It can't be put back: {}.", error::line(&e)),
        }
    }
    eprintln!("Start a new session instead: ai thread resume {name} --new");
    Ok(ExitCode::FAILURE)
}

/// Whether the transcript of session `b` holds something said in it: its harness records the
/// folder the session ran in with the first. A transcript the harness cannot read, or of a
/// harness ai does not know, is taken to.
fn has_begun(b: &Binding) -> bool {
    match (b.harness.parse::<Harness>(), &b.transcript) {
        (Ok(h), Some(p)) => !matches!(h.adapter().ran_in(p), Ok(None)),
        _ => true,
    }
}

/// How file `v` of session `session` no longer holds what the thread read of it.
fn hurt(v: &Version, session: &str) -> Result<String> {
    let (path, read) = (file::pretty(&v.read.path), file::human(v.read.len));
    let what = format!("{path}, a file of session {session},");
    Ok(match fs::metadata(&v.read.path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            format!("{what} is gone; the thread read {read} of it")
        }
        Err(e) => return Err(e).at(&v.read.path),
        Ok(m) if m.len() == 0 => format!("{what} is empty; the thread read {read} of it"),
        Ok(m) if m.len() < v.read.len => format!(
            "{what} holds {} of the {read} the thread read",
            file::human(m.len())
        ),
        Ok(_) => format!("{what} no longer begins with the {read} the thread read"),
    })
}

/// Every thread: its turns, newest activity, branches and description; under it, its sessions,
/// each with how many of the files the thread read of it on this machine no longer hold what it
/// read, told by their size alone. A thread whose source records can't be read is said on stderr, and the
/// listing fails once the rest is printed. With `colour`, the current thread's name and this
/// session are bold, and times and session ids dimmed.
fn list(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    s: Session,
    colour: bool,
) -> Result<ExitCode> {
    let store = Store::open_in(homes, cwd)?;
    let threads = store.list()?;
    if threads.is_empty() {
        writeln!(
            out,
            "No threads in this project. Create one: ai thread new <name>"
        )?;
        return Ok(ExitCode::SUCCESS);
    }
    let settings = store.settings().threads()?;
    let host = backup::host()?;
    let current = s.current()?;
    let (mut any, mut broken) = (false, false);
    let (bold, dim) = match colour {
        true => (Style::new().bold(), Style::new().dimmed()),
        false => (Style::new(), Style::new()),
    };
    let here = |t: &ThreadInfo| {
        let c = current.as_ref();
        c.is_some_and(|c| t.sessions.iter().any(|(b, _)| c.is(b)))
    };
    let style = |i: usize, c: usize| match c {
        0 if here(&threads[i]) => bold,
        2 => dim,
        _ => Style::new(),
    };
    let rows = table(&rows(&threads, Some(&settings)), style);
    for (t, row) in threads.iter().zip(rows) {
        writeln!(out, "{row}")?;
        let sources = t.sources.as_deref().unwrap_or_else(|e| {
            eprintln!("{e}");
            broken = true;
            &[]
        });
        let wh = t.sessions.iter().map(|(b, _)| b.harness.len()).max();
        let ws = t.sessions.iter().map(|(b, _)| b.session.len()).max();
        let (wh, ws) = (wh.unwrap_or(0), ws.unwrap_or(0));
        for (b, at) in &t.sessions {
            let state = match b.is_attached() {
                true => "attached",
                false => "detached",
            };
            let here = match current.as_ref().is_some_and(|c| c.is(b)) {
                true => format!("  {bold}this session{bold:#}"),
                false => String::new(),
            };
            let unheld = unheld(sources, b, &host)?;
            any |= !unheld.is_empty();
            let pad = " ".repeat(ws.saturating_sub(b.session.chars().count()));
            writeln!(
                out,
                "  {:<wh$}  {dim}{}{dim:#}{pad}  {state}  {dim}{}{dim:#}{here}{unheld}",
                b.harness,
                b.session,
                when(at)
            )?;
        }
    }
    if any {
        writeln!(
            out,
            "Files changed or gone: `ai thread backup` tells whether the backup holds what \
             was read of them."
        )?;
    }
    Ok(match broken {
        true => ExitCode::FAILURE,
        false => ExitCode::SUCCESS,
    })
}

/// How many files of session `b` on the machine `host`, of the versions `sources` its thread
/// read, are gone or shorter than what it read of them, a file its harness rewrites
/// ([`source::rewritten`]) only when gone: `  2 files changed or gone`; empty when none is. A
/// file counts as its newest version.
fn unheld(sources: &[Version], b: &Binding, host: &str) -> Result<String> {
    let mut newest: BTreeMap<&Path, &Version> = BTreeMap::new();
    for v in sources
        .iter()
        .filter(|v| v.harness == b.harness && v.session == b.session && v.read.host == host)
    {
        newest.insert(&v.read.path, v);
    }
    let mut n = 0;
    for v in newest.values() {
        let held = match source::rewritten(v)? {
            true => v.read.path.try_exists().at(&v.read.path)?,
            false => v.read.stands()?,
        };
        n += u64::from(!held);
    }
    Ok(match n {
        0 => String::new(),
        n => format!("  {} changed or gone", plural(n, "file")),
    })
}

fn attach(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    name: &str,
    s: Session,
) -> Result<ExitCode> {
    let by_hand = s.session.is_some();
    let Some(c) = s.current()? else {
        bail!("No session: run this inside a session, or pass --harness and --session.");
    };
    let store = Store::open_in(homes, cwd)?;
    let transcript = c.transcript(cwd);
    // A session named by hand whose file is found nowhere would attach holding nothing, and
    // every sync would say it holds everything; unless the thread knows its file already. A
    // harness whose session is attached before it writes its file tells no reason to refuse.
    if by_hand && let Some(why) = c.harness.adapter().unfound(&var, &c.session, cwd) {
        if let Some(p) = c.transcript.as_deref().filter(|p| !p.is_file()) {
            bail!(
                "Found no file at {}, which --transcript names as the file of {} session {}.",
                p.display(),
                c.harness,
                c.session
            );
        }
        let known = || -> Result<bool> {
            Ok(store
                .existing(name)?
                .snapshot()?
                .track(c.harness.name(), &c.session)?
                .and_then(|t| t.transcript)
                .is_some_and(|p| p.is_file()))
        };
        if transcript.is_none() && !known()? {
            bail!("{why}");
        }
    }
    let a = write::Attach {
        thread: name.into(),
        transcript,
        harness: c.harness.name().into(),
        session: c.session,
    }
    .apply(&store)?;
    writeln!(out, "Attached to {}.", a.thread)?;
    if !a.added.is_empty() {
        start_summariser(homes, cwd, &a.thread)?;
    }
    Ok(ExitCode::SUCCESS)
}

fn detach(homes: &Homes, cwd: &Path, out: &mut dyn Write, s: Session) -> Result<ExitCode> {
    let Some(c) = s.current()? else {
        bail!("No session: run this inside a session, or pass --harness and --session.");
    };
    let store = Store::open_in(homes, cwd)?;
    let threads = write::Detach {
        harness: c.harness.name().into(),
        session: c.session,
    }
    .apply(&store)?;
    if threads.is_empty() {
        bail!("This session is not attached to a thread.");
    }
    writeln!(out, "Detached from {}.", threads.join(" and "))?;
    Ok(ExitCode::SUCCESS)
}

/// `ai thread sync`: copies session `s`'s new entries into its thread, as [`sync_into`] does, and
/// says how many it copied. An error outside a session, outside a project, and for a session
/// attached to no thread.
fn sync(homes: &Homes, cwd: &Path, out: &mut dyn Write, s: Session) -> Result<ExitCode> {
    let Some(c) = s.current()? else {
        bail!("No session: run this inside a session, or pass --harness and --session.");
    };
    Project::require(homes, cwd)?;
    match sync_into(homes, cwd, c)? {
        None => bail!("This session is not attached to a thread."),
        Some((thread, 0)) => writeln!(out, "Thread {thread} already holds all of this session.")?,
        Some((thread, n)) => writeln!(
            out,
            "Copied {} into thread {thread}.",
            plural(n, "new item")
        )?,
    }
    Ok(ExitCode::SUCCESS)
}

/// `ai thread ingest`.
fn ingest(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    s: Session,
    whole: bool,
) -> Result<ExitCode> {
    let Some(c) = s.current()? else {
        bail!("No session: run this inside a session, or pass --harness and --session.");
    };
    let path = c.transcript(cwd).with_context(|| {
        let (harness, session) = (c.harness, &c.session);
        format!("No file of {harness} session {session} is found: name it with --transcript.")
    })?;
    let client = server::client_of_running(homes)?;
    let compared = match whole {
        true => Compared::Whole,
        false => Compared::End,
    };
    let done = ingest::ingest(&client, homes, c.harness, &c.session, &path, compared)?;
    let mut tell = |of: String, its: Ingested| {
        writeln!(
            out,
            "{of}: read {}, {} silent and {} copied; recorded {}, {} aside, and {}.",
            plural(its.lines, "line"),
            its.silent,
            its.copies,
            plural(its.items, "item"),
            its.aside,
            plural(its.turns, "turn"),
        )
    };
    if let (sessions @ 1.., its) = done.earlier {
        tell(plural(sessions as u64, "earlier session"), its)?;
    }
    if let Some(its) = done.own {
        tell(pretty(&path), its)?;
    }
    if let (files @ 1.., its) = done.subagents {
        tell(plural(files as u64, "subagent file"), its)?;
    }
    if done.beside.files > 0 {
        writeln!(
            out,
            "{} beside: archived {} that were new or had changed.",
            plural(done.beside.files as u64, "file"),
            done.beside.archived
        )?;
    }
    let mut problems: Vec<String> = done.refused.iter().map(error::line).collect();
    if let Some(ingest::Stopped { why, left }) = done.stopped {
        problems.push(format!(
            "Reading stopped, with {} left after this one: {}",
            plural(left as u64, "file"),
            error::line(&why)
        ));
    }
    problems.extend(done.beside.problems.iter().map(error::line));
    if !problems.is_empty() {
        bail!("{}", problems.join("\n"));
    }
    Ok(ExitCode::SUCCESS)
}

/// Copies session `c`'s new entries into its thread in `homes`, then starts the thread's
/// background summariser if that added any: the thread and how many items it added. `None`
/// outside a project, and while the session is attached to no thread.
fn sync_into(homes: &Homes, cwd: &Path, c: Current) -> Result<Option<(String, u64)>> {
    let Some(store) = Store::find_in(homes, cwd)? else {
        return Ok(None);
    };
    let sync = write::Sync {
        harness: c.harness.name().into(),
        session: c.session,
        transcript: c.transcript,
    };
    match sync.apply(&store)? {
        Synced::NotAttached => Ok(None),
        Synced::Attached { thread, added } => {
            if !added.is_empty() {
                start_summariser(homes, cwd, &thread)?;
            }
            let n = added.items.end - added.items.start + added.agent_items;
            Ok(Some((thread, n)))
        }
    }
}

/// `ai thread hook <h>`: reads an event from `input` as harness `h`'s hook gives it, acts on it
/// ([`answer`]), and prints the answer in `h`'s hook format. An error, and so exit 1, only when
/// ai answers no hook of `h` or `input` is not an event it reads; a failure inside is told in the
/// answer.
fn hook(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    h: Harness,
    input: &mut dyn Read,
) -> Result<ExitCode> {
    let Some(format) = h.adapter().hook() else {
        bail!("ai answers no hook of {h} yet.");
    };
    let mut bytes = Vec::new();
    input
        .read_to_end(&mut bytes)
        .context("Cannot read the hook's input from stdin.")?;
    let event = format.event(&bytes)?;
    let answer = answer(homes, cwd, h, format, &event);
    write!(out, "{}", format.answer(&event, &answer)?)?;
    Ok(ExitCode::SUCCESS)
}

/// What ai does for `event` of a session of harness `h` in `homes`, whose hook `format` reads and
/// writes, and its answer, a failure told there in words for the event:
///
/// - a fork's start: attached where the session that went on in it is, if one did ([`way_to`]),
///   as one moved to the background does; else nothing, as a copy beside its original is attached
///   to no thread, which is told, after a failed commit as a sync tells it. A thread that could
///   not be looked in for that session is what failed;
/// - a start after another session of the same window: attached where that one is ([`carry`]);
/// - a new start: synced, and the thread's view, its lines built first ([`viewed`]);
/// - any other start, and a turn's end: synced ([`sync_into`]);
/// - the end: synced, then a backup run if the settings ask for one ([`ended`]);
/// - a fold: as a new start, and the instructions for its handoff
///   ([`harness::hook::instructions`]) whatever else the answer holds, attached or not, failed
///   or not.
///
/// Each but a sync asks for the store's commit ([`When::Later`]), as `ai thread hook <h> <what>`;
/// a sync tells of a failed one. A commit ai could not ask for is told in the answer beside what
/// the event did.
///
/// What ai tells the user meanwhile ([`tell`]), which another command prints on stderr, is the
/// answer's `told`: a harness shows what a hook answers, and not always its stderr.
fn answer(homes: &Homes, cwd: &Path, h: Harness, format: &dyn Hook, event: &Event) -> Answer {
    let (acted, told) = gather(|| act(homes, cwd, h, event));
    let instructions = (event.kind == Kind::Fold).then(|| harness::hook::instructions(format));
    Answer {
        told,
        instructions,
        ..acted
    }
}

/// What ai tells the user at the start of a fork it attaches to no thread.
const FORKED: &str = "This session is a fork, which ai attaches to no thread.";

/// What [`answer`] does for `event`, and its answer but for what was told.
fn act(homes: &Homes, cwd: &Path, h: Harness, event: &Event) -> Answer {
    let c = Current {
        harness: h,
        session: event.session.clone(),
        transcript: event.transcript.clone(),
    };
    let later = |what: &str, op: &dyn Fn(Current) -> Result<Answer>| -> Result<Answer> {
        let commit = write::Commit {
            msg: format!("ai thread hook {h} {what}"),
            when: When::Later,
        };
        let mut acted = None;
        let asked = committing(homes, cwd, commit, || {
            acted = Some(op(c.clone()));
            Ok(())
        });
        let Some(acted) = acted else {
            // `committing` runs `op` unless the store cannot be read first.
            return Err(asked.err().unwrap_or_else(|| anyhow!("ai did nothing.")));
        };
        match (acted, asked) {
            (acted, Ok(())) => acted,
            (Ok(done), Err(e)) => Ok(also(
                done,
                format!(
                    "ai could not ask for the commit of ~/ai, so what it wrote for this event \
                     waits for the next commit: {}",
                    error::line(&e)
                ),
            )),
            (Err(e), Err(c)) => {
                tell(error::line(&c));
                Err(e)
            }
        }
    };
    let after = |from: &str, op: &dyn Fn(Current) -> Result<Answer>| {
        (
            format!("ai could not attach this session where session {from} is"),
            later(&format!("start after {from}"), op),
        )
    };
    let mut unread = Vec::new();
    let (said, acted) = match &event.kind {
        Kind::Start {
            how: Began::Forked, ..
        } => match way_to(homes, cwd, &c) {
            Ok((way, not_read)) => {
                unread = not_read;
                match way.last() {
                    Some((from, _)) => after(from, &|c| carry_along(homes, cwd, c, &way)),
                    None => {
                        repo::tell_failed(homes);
                        tell(FORKED);
                        (String::new(), Ok(Answer::none()))
                    }
                }
            }
            Err(e) => (
                "ai could not tell whether another session went on in this one".into(),
                Err(e),
            ),
        },
        Kind::Start {
            after: Some(from), ..
        } => after(from, &|c| carry(homes, cwd, c, from)),
        Kind::Start {
            how: Began::New,
            after: None,
        } => (
            "ai could not build the thread's view, so this session starts without it".into(),
            later("start", &|c| viewed(homes, cwd, c)),
        ),
        Kind::Start { .. } | Kind::TurnEnd => {
            repo::tell_failed(homes);
            let synced = sync_into(homes, cwd, c.clone());
            (
                "ai could not copy this session's new entries into its thread".into(),
                synced.map(|s| s.map_or_else(Answer::none, |(t, _)| Answer::attached(t))),
            )
        }
        Kind::End => (
            "ai could not copy this session's last entries into its thread".into(),
            later("end", &|c| ended(homes, cwd, c)),
        ),
        Kind::Fold => (
            "ai could not build the thread's view".into(),
            later("fold", &|c| viewed(homes, cwd, c)),
        ),
    };
    let done = acted.unwrap_or_else(|e| Answer::failed(format!("{said}: {}", error::line(&e))));
    unread
        .into_iter()
        .map(|e| {
            format!("ai could not look in every thread for the session this one goes on from: {e}")
        })
        .fold(done, also)
}

/// The way the conversation came to session `c` from one attached to a thread of the project, and
/// why each thread that could not be read was not looked in ([`Store::way_to`]); none outside a
/// project.
fn way_to(homes: &Homes, cwd: &Path, c: &Current) -> Result<(Way, Vec<String>)> {
    match Store::find_in(homes, cwd)? {
        Some(store) => store.way_to(c.harness, &c.session),
        None => Ok((Way::new(), Vec::new())),
    }
}

/// Attaches each session of `way` after the first where the one before it is, then session `c`
/// where the last is, as [`carry`] does: a session no thread has met is so read to its end too.
/// One that could not be attached is passed over, and what failed is told beside the rest.
fn carry_along(homes: &Homes, cwd: &Path, c: Current, way: &Way) -> Result<Answer> {
    let Some(((first, _), between)) = way.split_first() else {
        return Ok(Answer::none());
    };
    let mut from = first;
    let mut failed = Vec::new();
    for (session, transcript) in between {
        let next = Current {
            harness: c.harness,
            session: session.clone(),
            transcript: Some(transcript.clone()),
        };
        match carry(homes, cwd, next.clone(), from) {
            Ok(_) => from = session,
            Err(e) => {
                failed.push(format!(
                    "ai could not attach session {session} where session {from} is: {}",
                    error::line(&e)
                ));
                // What failed may be the reading of the one before alone.
                if is_attached(homes, cwd, &next).unwrap_or(false) {
                    from = session;
                }
            }
        }
    }
    match carry(homes, cwd, c, from) {
        Ok(done) => Ok(failed.into_iter().fold(done, also)),
        Err(e) => {
            failed.insert(0, error::line(&e));
            Err(anyhow!(failed.join("\n")))
        }
    }
}

/// Whether session `c` is attached to a thread of the project.
fn is_attached(homes: &Homes, cwd: &Path, c: &Current) -> Result<bool> {
    Ok(match Store::find_in(homes, cwd)? {
        Some(store) => store.attached(c.harness.name(), &c.session)?.is_some(),
        None => false,
    })
}

/// `answer` with one more line of what failed, `line`.
fn also(mut answer: Answer, line: String) -> Answer {
    let before = answer.failed.take().map_or_else(String::new, |f| f + "\n");
    answer.failed = Some(before + &line);
    answer
}

/// Attaches session `c` to the thread session `from` is attached to, as [`write::Carry`] does,
/// then starts the thread's background summariser if that added anything. Attached to none
/// outside a project, or while `from` is attached to no thread.
fn carry(homes: &Homes, cwd: &Path, c: Current, from: &str) -> Result<Answer> {
    let Some(store) = Store::find_in(homes, cwd)? else {
        return Ok(Answer::none());
    };
    let carry = write::Carry {
        transcript: c.transcript(cwd),
        harness: c.harness.name().into(),
        from: from.into(),
        to: c.session,
    };
    let Some(a) = carry.apply(&store)? else {
        return Ok(Answer::none());
    };
    if !a.added.is_empty() {
        start_summariser(homes, cwd, &a.thread)?;
    }
    Ok(Answer::attached(a.thread))
}

/// Session `c` synced, the lines its thread's view needs built however long they take, then the
/// view; none for a session whose branch holds no item yet, unless the view has a role to tell
/// ([`view_in`]). An error, and no view, if a line it needs is not written.
fn viewed(homes: &Homes, cwd: &Path, c: Current) -> Result<Answer> {
    let Some((store, t, c)) = synced_session(homes, cwd, c)? else {
        return Ok(Answer::none());
    };
    let counts = counts(&store)?;
    let snap = ready(&store, &t, |s| read_branch(s, Some(&c), counts))?;
    let view = view_in(&store, &t, &snap, Some(&c), counts)?;
    Ok(Answer {
        context: view.map(|v| v.concat()),
        ..Answer::attached(t.name().into())
    })
}

/// Syncs session `c` a last time, then starts a backup run if the settings ask for one at a
/// session's end, attached or not; a run that can't start is told ([`tell`]), and the sync's
/// outcome stands.
fn ended(homes: &Homes, cwd: &Path, c: Current) -> Result<Answer> {
    let synced = sync_into(homes, cwd, c);
    if let Err(e) = backup::at_session_end(homes) {
        tell(format!(
            "The session's end started no backup run: {}",
            error::line(&e)
        ));
    }
    Ok(synced?.map_or_else(Answer::none, |(t, _)| Answer::attached(t)))
}

/// Session `c`, synced, with its threads in `homes` and the thread it is attached to; `None`
/// outside a project, or while it is attached to none.
fn synced_session(
    homes: &Homes,
    cwd: &Path,
    c: Current,
) -> Result<Option<(Store, Thread, Current)>> {
    let Some(store) = Store::find_in(homes, cwd)? else {
        return Ok(None);
    };
    let sync = write::Sync {
        harness: c.harness.name().into(),
        session: c.session.clone(),
        transcript: c.transcript.clone(),
    };
    if sync.apply(&store)? == Synced::NotAttached {
        return Ok(None);
    }
    Ok(store
        .attached(c.harness.name(), &c.session)?
        .map(|(t, _)| (store, t, c)))
}

/// What `ai view` prints after the memory: the project's threads, then one thread's view.
pub struct ThreadView {
    /// The thread the view is of.
    pub name: String,
    /// The project's threads, the one the session is attached to marked, as [`listing`] prints
    /// them; `None` when the project has none but the one viewed, and then its
    /// `[threads.<name>]` tables are not read.
    pub threads: Option<String>,
    /// The thread's view, as its [`Branch::entries`], or that it holds nothing yet.
    pub entries: Vec<String>,
}

/// The thread view `ai view` prints after the memory: [`pick`]'s thread in `homes`, of the
/// session's branch when it is attached there, else of the newest. Unnamed, a session reads only
/// the thread it is attached to, and outside a project with threads there is none. `None` too for
/// the session of a thread while its branch holds no item, unless the view has a role to tell
/// ([`view_in`]); any other reader is told that the thread holds nothing yet. It writes nothing
/// to the thread: a turn of the session not synced yet is not in it. Outside a project,
/// and in one with no thread, the session is not asked for: no thread is there for it to read,
/// so the memory's view prints wherever `ai view` runs.
pub fn thread_view(
    homes: &Homes,
    cwd: &Path,
    name: Option<String>,
    s: Session,
) -> Result<Option<ThreadView>> {
    let c = match name {
        Some(_) => s.current()?,
        None => {
            let Some(store) = Store::find_in(homes, cwd)? else {
                return Ok(None);
            };
            if store.threads()?.is_empty() {
                return Ok(None);
            }
            let c = s.current()?;
            if let Some(c) = &c
                && store.attached(c.harness.name(), &c.session)?.is_none()
            {
                return Ok(None);
            }
            c
        }
    };
    let (store, t, c, own) = pick_beside_own(homes, cwd, name, c, "ai view <name>")?;
    let entries = match view_in(&store, &t, &t.snapshot()?, c.as_ref(), counts(&store)?)? {
        Some(entries) => entries,
        None if c.is_some() => return Ok(None),
        None => vec![nothing_yet(&t)],
    };
    let all = store.list()?;
    let threads = match all.iter().any(|i| i.name != t.name()) {
        true => Some(listing(&all, own.as_deref(), &store.settings().threads()?)),
        false => None,
    };
    Ok(Some(ThreadView {
        name: t.name().to_string(),
        threads,
        entries,
    }))
}

/// The opening of [`listing`]; `{own}` is [`OWN`], or nothing for a reader in no thread.
const THREADS: &str = include_str!("prompts/threads.txt");

/// What [`THREADS`] says of the thread the session is attached to, `{name}`.
const OWN: &str = " You are in `{name}`,\nthe line marked `*`.";

/// The section of `ai view` that lists `threads` in their order, each with its description in
/// `settings`, the project's `[threads.<name>]` tables. It names and marks `own`, the thread the
/// session is attached to, if any.
fn listing(
    threads: &[ThreadInfo],
    own: Option<&str>,
    settings: &BTreeMap<String, settings::Thread>,
) -> String {
    let rows: Vec<[String; 4]> = threads
        .iter()
        .map(|t| {
            [
                t.name.clone(),
                t.newest.as_ref().map_or("-".into(), |h| when(&h.ts)),
                plural(t.turns as u64, "turn"),
                description(settings, &t.name).unwrap_or_default(),
            ]
        })
        .collect();
    let here = own.map_or_else(String::new, |own| OWN.replace("{name}", own));
    let mut text = format!("# Threads\n\n{}\n", THREADS.replace("{own}", &here));
    for (t, line) in threads.iter().zip(table(&rows, plain)) {
        let mark = match own == Some(t.name.as_str()) {
            true => '*',
            false => ' ',
        };
        text += &format!("{mark} {line}\n");
    }
    text
}

/// Thread `name`'s description in `settings`, the project's `[threads.<name>]` tables; a pair
/// with none of its own is `pair of <thread>`.
fn description(settings: &BTreeMap<String, settings::Thread>, name: &str) -> Option<String> {
    settings
        .get(name)
        .and_then(|t| t.description.clone())
        .or_else(|| paired(name).map(|t| format!("pair of {t}")))
}

/// The thread's view: of the session's branch when the session is attached to it, else of its
/// newest branch; whole on a `terminal`, else in parts read on with `ai page`. It writes
/// nothing to the thread: a turn of the session not synced yet is not in it, and a turn not
/// summarised yet shows its message.
fn view(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    name: Option<String>,
    s: Session,
    terminal: bool,
) -> Result<ExitCode> {
    let (store, t, session) = pick(homes, cwd, name, s.current()?, "ai thread view <name>")?;
    let Some(entries) = view_in(
        &store,
        &t,
        &t.snapshot()?,
        session.as_ref(),
        counts(&store)?,
    )?
    else {
        write!(out, "{}", nothing_yet(&t))?;
        return Ok(ExitCode::SUCCESS);
    };
    let command = format!("ai thread view {}", t.name());
    page::print_entries(out, &page::cache()?, &command, &entries, terminal)?;
    Ok(ExitCode::SUCCESS)
}

/// The picked thread as the model has it, and what of it does not fit.
fn shape_cmd(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    name: Option<String>,
    s: Session,
) -> Result<ExitCode> {
    let (store, t, _) = pick(homes, cwd, name, s.current()?, "ai thread shape <name>")?;
    let shape = shape(&t.snapshot()?, store.id(), t.name(), Words::All)?;
    write!(out, "Thread {}\n\n{shape}", t.name())?;
    Ok(ExitCode::SUCCESS)
}

/// What `id` holds on the picked thread's branch (the session's, else the newest): whole on a
/// `terminal`, else in parts read on with `ai page`.
fn zoom(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    target: Target,
    id: &str,
    terminal: bool,
    tool_output: bool,
) -> Result<ExitCode> {
    let usage = "ai thread zoom -t <name> <id>";
    let (store, t, session) = pick(homes, cwd, target.thread, target.session.current()?, usage)?;
    let Some(parsed) = Id::parse(id) else {
        bail!(
            "'{id}' is not an id. Ids look like 12 (a turn), 8+4 (turns 8 to 11) or 12.3 (an item)."
        );
    };
    let snap = t.snapshot()?;
    let branch = read_branch(&snap, session.as_ref(), counts(&store)?)?;
    let Some(text) = branch.and_then(|b| b.zoom(parsed, tool_output)) else {
        bail!("This branch has no {parsed}.");
    };
    let flag = if tool_output { " --tool-output" } else { "" };
    let command = format!("ai thread zoom -t {} {parsed}{flag}", t.name());
    page::print(out, &page::cache()?, &command, &text, terminal)?;
    Ok(ExitCode::SUCCESS)
}

/// The matches of `pat` on each picked thread's branch (the session's, else the newest), thread
/// by thread in the order named, newest first within each, with what `shown` asks for, and each
/// line led by its thread's name when there are several: all on a `terminal`, else in parts,
/// part 1 the first thread's newest, read on with `ai page`. A line built over items comes
/// before the newest of them; with context, a passage reads in order. `-m` and `-c` count each
/// thread's matches apart, as grep counts each file's.
#[allow(clippy::too_many_arguments)]
fn grep(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    targets: Targets,
    pat: &Pattern,
    shown: &Shown,
    tool_output: bool,
    terminal: bool,
) -> Result<ExitCode> {
    let usage = "ai thread grep -t <name> <pattern>";
    let picked = targets.pick(homes, cwd, usage)?;
    let re = pat.regex()?;
    let several = picked.len() > 1;
    // A match shown: the thread it is in, the items its lines span, and its lines.
    type Found = (usize, Option<(u64, u64)>, Vec<String>);
    let (mut each, mut named, mut tallies, mut found) =
        (Vec::<Vec<Found>>::new(), Vec::new(), Vec::new(), 0);
    for (k, (store, t, session)) in picked.iter().enumerate() {
        let mut all = Vec::new();
        if let Some(b) = read_branch(&t.snapshot()?, session.as_ref(), counts(store)?)? {
            all = b.grep(&re, tool_output, shown);
        }
        found += all.len();
        let kept = &all[all.len() - shown.kept(all.len())..];
        let lead = |l: &String| match several {
            true => format!("{} {l}", t.name()),
            false => l.clone(),
        };
        each.push(
            kept.iter()
                .map(|h| (k, h.span, h.lines.iter().map(lead).collect()))
                .collect(),
        );
        tallies.push(format!(
            "{}: {}.",
            t.name(),
            plural(kept.len() as u64, "match")
        ));
        named.push(format!("-t {}", t.name()));
    }
    // Printed in the reverse of this order, which `page::search` takes as oldest first: so part
    // 1 is the first thread's newest.
    let hits: Vec<Found> = each.into_iter().rev().flatten().collect();
    if hits.is_empty() {
        return pattern::no_match(out);
    }
    if shown.count {
        match several {
            true => writeln!(out, "{}", tallies.join("\n"))?,
            false => writeln!(out, "{}.", plural(hits.len() as u64, "match"))?,
        }
        return Ok(ExitCode::SUCCESS);
    }
    let mut cmd = format!("ai thread grep {} {}", named.join(" "), pat.shell());
    for a in shown.args() {
        cmd += &format!(" {a}");
    }
    if tool_output {
        cmd += " --tool-output";
    }
    let sizes: Vec<u64> = (hits.iter())
        .map(|h: &Found| h.2.iter().map(|l| l.len() as u64 + 1).sum())
        .collect();
    // With context, an item's match whose neighbours reach the next's reads on as one passage.
    let adjoin = |(a, x, _): &Found, (b, y, _): &Found| {
        a == b && x.zip(*y).is_some_and(|((_, e), (s, _))| e == s)
    };
    let gap = if shown.context() { "--\n" } else { "" };
    let render = |r: Range<usize>| {
        let runs = passages(&hits[r], shown.context(), adjoin);
        let runs: Vec<String> = (runs.iter().rev())
            .map(|run| {
                run.iter()
                    .flat_map(|u| &u.2)
                    .map(|l| format!("{l}\n"))
                    .collect()
            })
            .collect();
        runs.join(gap)
    };
    page::search(
        out,
        &page::cache()?,
        &cmd,
        &sizes,
        found as u64,
        terminal,
        render,
    )?;
    Ok(ExitCode::SUCCESS)
}

/// What `ai thread index --help` shows after its options.
const INDEX_HELP: &str = "\
For a word, the keywords are the words found near it more often than chance would have it. For an id, they are the words that its turns or items hold more often than the rest of the thread does: 8+4 is turns 8 to 11, and 12.3+7 is items 3 to 9 of turn 12. Common words are not left out.

  near-WORD  how many messages hold the keyword near the word asked about
  in-ID      how many messages of the id hold the keyword
  messages   how many messages of the thread hold it in all

A long message is read in pieces of about 60 words, and two words are near each other when one piece holds both. Messages, replies and agents' reports are counted. Tool calls and their output are not.

Strongest first: the less likely it is that chance put a keyword there, the earlier it comes. A word is too weak to list when its log-likelihood ratio is under 15, or when only one message holds it near the word asked about.

The forms of a word count as one word, in upper or lower case: license, licensed and licence are one, approve and approval are two. A table of English tells the forms. A word that it lacks joins its plain form only when a message holds that: without restack, restacked and restacking are two words. A word that is written in capitals alone, like SAT, is a form of no other. The forms shown for a keyword are those that find the messages of its first number.

For a word that is not written, there are suggestions. Nearest first: the words one change away, then those that contain what was typed, then those two changes away. A change is a letter added, dropped or replaced, or two neighbours swapped. For a short word, fewer changes are allowed. Words are compared without their accents, and Arabic and Hebrew ones without their vowel signs and other marks. One that differs in these alone comes first.

The index counts whole words. It leaves out numbers, hashes, dates, and unbroken runs of more than 100 letters. grep also matches inside longer words, and searches tool calls and summary lines, so it can find more than the index counts. Everything is counted from the thread on each run.

Exit status: 0 for an answer, also when the word is not written. 1 for what is not one word, and for a thread that is not there, cannot be read or lacks the id. Of several threads, the others still answer.";

/// What the index of each picked thread's branch (the session's, else the newest) says to `asked`,
/// thread by thread in the order named, an empty line between two: whole on a `terminal`, else in
/// parts read on with `ai page`. A thread that is not there, cannot be read or lacks the id asked
/// about is told on stderr, and makes the status 1.
fn index(
    homes: &Homes,
    cwd: &Path,
    out: &mut dyn Write,
    targets: Targets,
    asked: &Asked,
    terminal: bool,
) -> Result<ExitCode> {
    let (store, each) = targets.each(homes, cwd, "ai thread index -t <name> <word>")?;
    let (counts, asked_of) = (counts(&store)?, each.len());
    // The names of the projects: "quilts" is no form of "quilt".
    let projects: HashSet<String> = (complete::folders(homes).iter())
        .map(|p| p.to_lowercase())
        .collect();
    let id = Id::parse(&asked.what);
    let (mut answers, mut command) = (Vec::new(), String::from("ai thread index"));
    for picked in each {
        let read = picked.and_then(|(t, session)| {
            let branch = indexed(&t.snapshot()?, session.as_ref(), counts)?;
            Ok((t, branch))
        });
        let (t, branch) = match read {
            Ok(read) => read,
            Err(e) if asked_of == 1 => return Err(e),
            Err(e) => {
                eprintln!("{}", error::line(&e));
                continue;
            }
        };
        let made = |notes| Index::new(notes, projects.clone());
        command += &format!(" -t {}", t.name());
        let Some(answer) = index_says(&branch, asked, made) else {
            eprintln!("Thread {} has no {} on this branch.", t.name(), asked.what);
            continue;
        };
        let names = Names {
            ai: "ai thread",
            pick: format!(" -t {}", t.name()),
            store: format!("thread {}", t.name()),
            note: "message",
            beside: "near",
            turns: Some(Turns {
                store: branch.turns(),
                part: id.and_then(|id| branch.turns_of(id)),
            }),
            id: &|n| branch.items_id(&(n..n + 1)).to_string(),
            elsewhere: &|w| {
                let re = RegexBuilder::new(&regex::escape(w))
                    .case_insensitive(true)
                    .build();
                re.is_ok_and(|re| !branch.grep(&re, false, &Shown::default()).is_empty())
            },
        };
        answers.push(told(&answer, &asked.what, &names)?);
    }
    let status = match answers.len() == asked_of {
        true => ExitCode::SUCCESS,
        false => ExitCode::FAILURE,
    };
    if answers.is_empty() {
        return Ok(status);
    }
    for a in asked.args() {
        command += &format!(" {}", word(&a));
    }
    page::print(
        out,
        &page::cache()?,
        &command,
        &answers.join("\n"),
        terminal,
    )?;
    Ok(status)
}

/// The branch that `c` reads in `s`, with no items when the thread has none.
fn indexed(s: &Snapshot, c: Option<&Current>, counts: Counts) -> Result<Branch> {
    match read_branch(s, c, counts)? {
        Some(b) => Ok(b),
        None => Branch::load(s, None, counts),
    }
}

/// What the index of the items of `branch` says to `asked`. Each is a note, and what it says is cut
/// into pieces; `made` makes the index of the notes. None if `asked` is an id that the branch doesn't
/// have.
fn index_says<'a>(
    branch: &'a Branch,
    asked: &Asked,
    made: impl FnOnce(Vec<Note<'a>>) -> Index<'a>,
) -> Option<index::Answer> {
    // No branch has an id of no turns, `5+0`, which `Id` does not read.
    if let Some((first, n)) = asked.what.split_once('+')
        && !n.is_empty()
        && n.bytes().all(|b| b == b'0')
        && Id::parse(first).is_some()
    {
        return None;
    }
    let notes = (branch.said())
        .map(|text| Note {
            text: text.unwrap_or_default(),
            pieces: (text.map(pieces).unwrap_or_default().into_iter())
                .map(Cow::Owned)
                .collect(),
        })
        .collect();
    let index = made(notes);
    let Some(id) = Id::parse(&asked.what) else {
        return Some(index.word(&asked.what, asked.limit()));
    };
    let r = branch.positions(id)?;
    Some(index.span(r.start, r.len(), asked.limit()))
}

/// What `ai thread reply --help` shows after its options.
const REPLY_HELP: &str = "\
Examples:
  ai thread reply          the latest answer
  ai thread reply -2       the answer before it
  ai thread reply '#2'     the second reply in the latest answer
  ai thread reply 597      the answer to your message at turn 597
  ai thread reply 597#2    the second reply in that answer
  ai thread reply 595 -1   both, in that order
  ai thread reply 595,-1   the same

An answer is what the assistant replies to one of your messages, up to your next message, a fold or a compaction between turns, without what it writes between tool calls.

Turns count from 0. Each message to the assistant starts one, yours or a fork's report. An attached session numbers them as its thread's view does, and counts answers back through its thread, into the sessions before it: right after /fold, -1 is the last answer before the fold. Any other session counts its own. If the project's threads cannot be read, -N counts in the session's own transcript and a warning says so, while a turn's number fails.

Spaces or commas separate references, and quotes around one are dropped. Quote '#k' in a shell, where # starts a comment. If one reference fails, nothing prints.

In Claude Code, /reply puts the quote in the prompt box. With nothing after it, it quotes the text you selected with the mouse, if any, else the latest answer.";

/// `ai thread reply`: the assistant's answers in this session, quoted.
#[derive(Args, Debug)]
#[command(after_help = REPLY_HELP)]
struct Reply {
    #[arg(
        value_name = "REF",
        allow_hyphen_values = true,
        help = "-N, N, #k, -N#k or N#k, as the examples below show [default: -1]"
    )]
    refs: Vec<String>,
    #[command(flatten)]
    session: Session,
}

/// Prints the replies each of the references in `args` picks, in the order given, a blank line
/// between them; the latest answer for none. They read session `s`'s branch of the thread it
/// is attached to in `homes`, synced first, so `-N` counts back into the sessions before it; else
/// its transcript. When the branch cannot be read, as when `homes` is an error, answers counted
/// back are read from the transcript alone, with a warning on stderr; a turn's number is the
/// thread's, so it fails. A reference's error ends with how to quote part of an answer.
fn reply(
    homes: &Result<Homes>,
    cwd: &Path,
    out: &mut dyn Write,
    args: &[String],
    s: Session,
) -> Result<ExitCode> {
    use super::reply::{PART, Ref, Which, Whose, quote, split};
    let hint = |e: anyhow::Error| anyhow!("{} {PART}", error::line(&e));
    let refs = match split(args) {
        refs if refs.is_empty() => vec![""],
        refs => refs,
    };
    let refs: Vec<(&str, Ref)> = refs
        .into_iter()
        .map(|r| Ok((r, r.parse().map_err(hint)?)))
        .collect::<Result<_>>()?;
    let Some(c) = s.current()? else {
        bail!("No Claude Code session: run this inside one.");
    };
    if c.harness != Harness::Claude {
        bail!(
            "ai thread reply reads only Claude Code sessions, not {}.",
            c.harness
        );
    }
    let each = |path: &[&super::model::Item], whose: Whose| -> Result<Vec<String>> {
        refs.iter()
            .map(|&(at, r)| quote(path, at, r, whose).map_err(hint))
            .collect()
    };
    let numbered = refs.iter().any(|(_, r)| matches!(r.which, Which::Turn(_)));
    let branch = match homes
        .as_ref()
        .map_err(|e| anyhow!("{e:#}"))
        .and_then(|h| attached_branch(h, cwd, &c))
    {
        Err(e) if !numbered => {
            eprintln!(
                "ai thread reply read this session's transcript alone, as it cannot read this project's threads: {}",
                error::line(&e)
            );
            None
        }
        r => r?,
    };
    let quotes = match branch {
        Some(b) => each(&b.items(), Whose::Branch)?,
        None => {
            let tree = session_tree(cwd, &c)?;
            let path = tree.tips().last().map_or_else(Vec::new, |&t| tree.path(t));
            each(&path, Whose::Session)?
        }
    };
    write!(out, "{}", quotes.join("\n"))?;
    Ok(ExitCode::SUCCESS)
}

/// The items of session `c`'s transcript, linked into their branches. Claude Code names the
/// transcript when the session starts but writes it later, so a given path with no file yet
/// holds no items, as sync reads it.
fn session_tree(cwd: &Path, c: &Current) -> Result<super::model::Tree> {
    let Some(path) = c.transcript(cwd) else {
        bail!("Cannot find the transcript of session {}.", c.session);
    };
    let unwritten = |e: &anyhow::Error| {
        e.downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::NotFound)
    };
    let items = match c.harness.adapter().items(&c.session, &path) {
        Err(e) if unwritten(&e) => Vec::new(),
        r => r?,
    };
    Ok(super::model::Tree::new(items))
}

/// Session `c`'s branch of the thread it is attached to in `homes`, synced first, as `ai thread
/// zoom` reads it: to its newest item, else to where it took the thread up. `None` outside a
/// project, while the session is attached to none, or while its branch holds no item, as its
/// transcript then holds none either.
fn attached_branch(homes: &Homes, cwd: &Path, c: &Current) -> Result<Option<Branch>> {
    let Some((_, t, c)) = synced_session(homes, cwd, c.clone())? else {
        return Ok(None);
    };
    read_branch(&t.snapshot()?, Some(&c), Counts::default())
}

/// What one line of level `l` of a thread covers: a turn's work, a turn, or turns.
fn covers(l: u32) -> String {
    match l {
        0 => "work".into(),
        _ => plural(1 << (l - 1), "turn"),
    }
}

/// Writes the thread's ready lines, or with `rebuild` rewrites them all; with `id`, that one
/// line. It shows its plan, its progress and what it did, unless it is the `background`
/// summariser, and stops at the first line that fails unless it is. With `dry_run`, prints its
/// plan alone; with `preview`, prints what it would write instead, and stores nothing.
fn build_cmd(homes: &Homes, cwd: &Path, out: &mut dyn Write, a: Build) -> Result<ExitCode> {
    let Build {
        target,
        id,
        rebuild: again,
        model,
        dry_run: dry,
        preview,
        background,
    } = a;
    let (id, model) = (id.as_deref(), model.as_deref());
    let usage = "ai thread build -t <name>";
    // The session picks the thread when none is named, and the branch a line's id is read on.
    // A build of a named thread's ready lines needs neither, so it does not ask for one: the
    // background summariser is started in the environment of whichever command starts it.
    let c = match (&target.thread, id) {
        (Some(_), None) => None,
        _ => target.session.current()?,
    };
    let (store, t, session) = pick(homes, cwd, target.thread, c, usage)?;
    let line = match id {
        Some(v) => {
            let id = Id::parse(v).with_context(|| {
                format!("'{v}' is not an id. Ids look like 12 (a turn), 8+4 (turns 8 to 11) or 12.1+7 (the work of turn 12).")
            })?;
            let key = read_branch(&t.snapshot()?, session.as_ref(), counts(&store)?)?
                .and_then(|b| b.line_key(id))
                .with_context(|| {
                    format!("{id} is not a line on this branch. Lines are closed turns (12), aligned nodes over closed turns (8+4) and their work (12.1+7).")
                })?;
            Some((id, key))
        }
        None => None,
    };
    if preview {
        let backend = store.backend(&t, model)?;
        return preview_cmd(&t, out, backend, again, line.map(|l| l.1));
    }
    let name = t.name();
    let title = match (again, line) {
        (true, Some((id, _))) => format!("Rewriting line {id} of thread {name}"),
        (false, Some((id, _))) => format!("Building line {id} of thread {name}"),
        (true, None) => format!("Rebuilding thread {name}"),
        (false, None) => format!("Building thread {name}"),
    };
    let jobs = summariser::Config::read(&store.settings())?.jobs();
    let about = about(&t, title, store.model(model)?, jobs)?;
    if dry {
        let progress = Progress::new(&mut *out, Mode::Plain, about);
        if !progress.plan(&plan(&t, again, line.map(|l| l.1))?)? {
            drop(progress);
            nothing(out, line.map(|l| l.0))?;
        }
        return Ok(ExitCode::SUCCESS);
    }
    let backend = &|| store.backend(&t, model);
    let progress = Progress::new(&mut *out, Mode::of(!background), about);
    let built = match (again, line) {
        (true, Some((id, key))) => {
            let Some(r) = rewrite(&store, &t, backend, key, Instant::now() + WAIT, &progress)?
            else {
                bail!("A summariser is still running on {name}. Try again when it ends.");
            };
            progress.end(Some(r.dropped as u64), r.built.spent)?;
            if r.above > 0 {
                writeln!(
                    out,
                    "The next ai thread build -t {name} writes the {} above {id} again.",
                    plural(r.above as u64, "line")
                )?;
            }
            r.built
        }
        (false, Some((id, key))) => {
            let b = build(&store, &t, backend, &[key], &progress)?;
            match progress.planned() {
                true => progress.end(None, b.spent)?,
                false => {
                    drop(progress);
                    nothing(out, Some(id))?
                }
            }
            b
        }
        (true, None) => {
            let Some((dropped, b)) =
                rebuild(&store, &t, backend, Instant::now() + WAIT, &progress)?
            else {
                bail!("A summariser is still running on {name}. Try again when it ends.");
            };
            progress.end(Some(dropped as u64), b.spent)?;
            b
        }
        (false, None) => {
            let on_fail = match background {
                true => OnFail::Continue,
                false => OnFail::Stop,
            };
            let Some(b) = summarise(&store, &t, backend, on_fail, &progress)? else {
                drop(progress);
                writeln!(
                    out,
                    "A summariser is already running on {name}; it writes these lines too."
                )?;
                return Ok(ExitCode::SUCCESS);
            };
            match progress.planned() {
                true => progress.end(None, b.spent)?,
                false => {
                    drop(progress);
                    nothing(out, None)?
                }
            }
            b
        }
    };
    outcome(&t, out, &built)
}

/// What a build of thread `t` titled `title` shows, `model` writing its lines, `jobs` at once.
fn about(t: &Thread, title: String, model: String, jobs: usize) -> Result<About> {
    let log = t.log_path();
    Ok(About {
        title,
        unit: "line",
        covers,
        first_bar: 0,
        model,
        jobs,
        past: Past::read(&log, |id| id.split_once('@')?.0.parse().ok())?,
        log,
    })
}

/// Says a build of line `id`, else of the thread, has nothing to write.
fn nothing(out: &mut dyn Write, id: Option<Id>) -> io::Result<()> {
    match id {
        Some(id) => writeln!(out, "{id} is written already. Rewrite it with --rebuild."),
        None => writeln!(out, "Nothing to write."),
    }
}

/// `build --preview`: each line a build would write, or with `again` a rebuild, of `line` and
/// what it is made from if given, written by the model and printed beside the line it
/// replaces; stores nothing.
fn preview_cmd(
    t: &Thread,
    out: &mut dyn Write,
    backend: Arc<dyn Backend>,
    again: bool,
    line: Option<Key>,
) -> Result<ExitCode> {
    let p = preview(t, backend, again, line)?;
    let tree = t.snapshot()?.tree()?;
    for l in &p.lines {
        let place = |seq: u64| tree.place(seq as usize);
        let id = Id::line(l.key.level, place(l.first), place(l.key.last));
        writeln!(out, "{id}|{}", l.text)?;
        if let Some(was) = &l.was {
            writeln!(out, "  was: {was}")?;
        }
    }
    writeln!(
        out,
        "Preview: {}, {} by the model; nothing stored.",
        plural(p.built.lines, "line"),
        p.built.calls
    )?;
    outcome(t, out, &p.built)
}

/// Prints each line of `built` that failed; failure if any did.
fn outcome(t: &Thread, out: &mut dyn Write, built: &Built) -> Result<ExitCode> {
    if built.failed.is_empty() {
        return Ok(ExitCode::SUCCESS);
    }
    for f in failures(&t.snapshot()?, &built.failed)? {
        writeln!(out, "{f}")?;
    }
    Ok(ExitCode::FAILURE)
}

#[cfg(test)]
mod index_replay;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::hook::Usage;

    /// The answer to `kind` of session s-1 of Claude Code, outside any project.
    fn answered(kind: Kind) -> Answer {
        let dir = tempfile::tempdir().unwrap();
        answered_in(dir.path(), kind)
    }

    /// The answer to `kind` of session s-1 of Claude Code, in `dir`, outside any project, with
    /// the homes in `dir`/home.
    fn answered_in(dir: &Path, kind: Kind) -> Answer {
        let homes = Homes::at(&dir.join("home"));
        let event = Event {
            session: "s-1".into(),
            transcript: None,
            usage: Some(Usage {
                tokens: 1,
                point: 2,
            }),
            kind,
        };
        let hook = Harness::Claude.adapter().hook().unwrap();
        answer(&homes, dir, Harness::Claude, hook, &event)
    }

    #[test]
    fn a_fork_tells_of_a_failed_commit_as_another_start_does() {
        let dir = tempfile::tempdir().unwrap();
        let failed =
            repo::git_dir(&Homes::at(&dir.path().join("home")).repo).join("ai-commit-failed");
        fs::create_dir_all(failed.parent().unwrap()).unwrap();
        fs::write(&failed, "Cannot commit ~/ai: locked.\n").unwrap();
        let start = |how| Kind::Start { how, after: None };
        let resumed = answered_in(dir.path(), start(Began::Resumed)).told;
        assert_eq!(resumed.len(), 1, "{resumed:?}");
        assert!(
            resumed[0].starts_with("The last commit of ~/ai failed"),
            "{resumed:?}"
        );
        assert!(
            resumed[0].contains("Cannot commit ~/ai: locked."),
            "{resumed:?}"
        );
        let forked = answered_in(dir.path(), start(Began::Forked)).told;
        assert_eq!(forked, [resumed[0].clone(), FORKED.into()]);
    }

    #[test]
    fn a_fold_is_answered_with_the_instructions_for_its_handoff_on_no_thread_too() {
        let hook = Harness::Claude.adapter().hook().unwrap();
        assert_eq!(
            answered(Kind::Fold),
            Answer {
                instructions: Some(harness::hook::instructions(hook)),
                ..Answer::none()
            }
        );
        assert_eq!(answered(Kind::TurnEnd), Answer::none(), "only a fold");
    }
}
