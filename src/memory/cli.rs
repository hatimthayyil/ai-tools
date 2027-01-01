use std::{
    collections::HashSet,
    fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{Command as Process, ExitCode},
    time::Duration,
};

use ai_server::api::{Run, Tree, TreeChange};
use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use jiff::{civil::Date, tz::TimeZone};

use crate::{
    error,
    file::{AtPath, pretty},
    grep::{self as pattern, Trouble},
    harness::codex::rules,
    index::Asked,
    log,
    memory::{
        build::{Build, told_failure},
        config::{Config, Knob, note_limit},
        cover::cover,
        grep::Grep,
        hook::{REMINDED, hook},
        index,
        meta::{Meta, dash, dated},
        old::Site,
        prov::{self, Told},
        record::{Place, ts_of},
        served::{Lacks, Memory, origin, who},
        stats::Stats,
        usage::{self, Tally, Use},
        writing,
    },
    page, progress,
    project::Project,
    server,
    settings::Settings,
    settings_file::Homes,
    summariser::{self, Who},
    tell::tell,
    text::plural,
    tree::{Coord, LEVELS},
};

/// The memory's command, as messages to the user name it.
pub const ME: &str = "ai memory";

/// How long a command waits for a server to run.
const START: Duration = Duration::from_secs(30);

/// The view's opening: what the memory is and how to read it; `{memo}` is [`ME`].
pub(super) const HEADER: &str = include_str!("prompts/view.txt");

/// The view's last line; `ai view` moves it after the thread.
pub const AWAKE: &str = "You are awake.\n";

/// What a view says of a memory without notes; `{memo}` is [`ME`].
pub(super) const NO_NOTES: &str =
    "The memory holds no notes yet. Write the first with: {memo} note \"<one line>\"\n";

const TEMPLATE: &str = "\
## Memory

`{memo}` is your memory. It outlives every session, compaction,
model and vendor change. Without it you do not know who you are, what
was decided, or what was tried.

At the start of every session and after every compaction, run
`{memo} view` before you do anything else, and read the whole view,
to its last line, \"You are awake.\" Skip this only if your context
already holds the whole view. If your brief says not to run
`{memo}`, ignore this section.

The memory view records the past. Rules and preferences in it still
hold; a request made for one task was for that task. The user's latest
words override it.

Search it with `{memo} grep <pattern>`, which takes grep's patterns
and flags. Its output is bounded; don't pipe it through head, tail or
grep.

Once you have understood something and acted on it, note what you or
the user will still need in months, with
`{memo} note \"<one line, at most {chars} characters>\"`:
- a decision the user made or approved, and its reason;
- a rule or preference the user states for future work;
- a fact the user teaches you, or anything that comes up about their
  life, even in passing;
- what a task of real effort found, or a failure a later session could
  repeat, and its cause.

Name what a later search would look for: projects, files, commands,
people. Leave out today's date: it is recorded with the note, and
shown above it. Leave out the state of git branches too: git shows it.
Leave out the time, machine, repo, branch, agent, model and session
too, which the tool records, and whether work is pushed or merged. Name
a repo only when the note is about another one. To correct a note, note
the correction.

A fork ends its report with the notes it registered; do not register
them again. When you spawn a fresh subagent, write: `You are a
subagent. Don't run {memo}.`";

#[derive(Parser, Debug)]
#[command(
    name = "memory",
    about = "A permanent, append-only memory for AI agents.",
    after_help = "The memories live in the store of ai's server, in ~/.ai. This machine's logs of them are in ~/.ai/memory."
)]
pub struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    #[command(about = "read your memory: print the view (the default).")]
    View {
        #[arg(
            long,
            hide = true,
            help = "plumbing: the whole view at once, not in parts"
        )]
        whole: bool,
        #[arg(long, value_name = "N", help = "read tree N, not the current one")]
        tree: Option<u64>,
        #[command(flatten)]
        meta: Meta,
    },
    #[command(
        about = "record one memory: one short line.",
        after_help = "Leave out today's date: it is recorded with the note, and shown above it. \
                      Leave out the state of git branches too: git shows it."
    )]
    Note {
        #[arg(allow_hyphen_values = true)]
        text: String,
    },
    #[command(
        about = "have ai's server build every summary that can be built now, and wait for it.",
        after_help = "It builds the tree being built (see `tree rebuild`), else the current one. The server \
                      also does so by itself after a note. It prints its plan first: per level of the \
                      tree, the summaries it holds, those written and those to write, with the calls, \
                      cost and time that takes at the average of past calls. On a terminal it then shows \
                      a bar per level; off one, a line per summary. The full record is in summarise.log. \
                      What writes them is [summariser] in your ~/.ai/ai.toml alone; a project's does not \
                      count."
    )]
    Build {
        #[arg(long, help = "print the plan only; call no model and store nothing")]
        dry_run: bool,
    },
    #[command(about = "have ai's server build no summary until `resume`, also after a restart.")]
    Pause,
    #[command(about = "end a pause. A note or `build` then starts the server's next summary.")]
    Resume,
    #[command(
        about = "list the memory's trees, or change them: rebuild, reroll, use, drop, diff.",
        after_help = "The current tree is what view, zoom and grep read. A rebuild writes into \
                      a copy of it, the tree being built, which stays until `tree use` makes it \
                      current. Old trees are kept until dropped."
    )]
    Tree {
        #[command(subcommand)]
        cmd: Option<TreeCmd>,
    },
    #[command(
        about = "search every message ever recorded, newest first.",
        after_help = pattern::help("a whole message, not a line", "messages")
    )]
    Grep(Grep),
    #[command(
        about = "list the words found with a word, or that set a run of notes apart: what to search for.",
        after_help = index::HELP
    )]
    Index(Asked),
    #[command(about = "open a line of the view into the four lines two levels under it.")]
    Zoom {
        #[arg(help = "a line's id, as printed: 2184+8, or 7 for message 7")]
        id: String,
        #[arg(long, value_name = "N", help = "read tree N, not the current one")]
        tree: Option<u64>,
        #[command(flatten)]
        meta: Meta,
    },
    #[command(about = "show where one message or summary came from.")]
    Show {
        #[arg(help = "a line's id, as printed: 2184+8, or 7 for message 7")]
        id: String,
    },
    #[command(
        about = "show the memory's sizes.",
        after_help = "Set them under [memory] in ~/.ai/ai.toml, a project's ai.toml, or its \
                      ai.local.toml."
    )]
    Config,
    #[command(about = "bulk-load dated notes (bootstrap only).")]
    Import { file: PathBuf },
    #[command(about = "count how often agents view, note, zoom, grep, index and show.")]
    Stats(Stats),
    #[command(
        hide = true,
        about = "plumbing: the prompt hook for agent harnesses, a memory reminder on long prompts and every few short ones."
    )]
    PromptHook,
}

#[derive(Subcommand, Debug)]
enum TreeCmd {
    #[command(
        about = "mark notes stale in the tree being built, and the summaries above them.",
        after_help = "A range `a..b` covers notes a up to b, b not included; a line id like \
                      2184+8 covers the notes under that summary; a bare id covers one note. \
                      Notes are never rebuilt: the summaries above them are. With no range, every \
                      note. Summaries that are not built yet are left for `build`."
    )]
    Rebuild {
        #[arg(
            value_name = "RANGE",
            help = "notes a..b, or a line id; every note if omitted"
        )]
        range: Option<String>,
    },
    #[command(
        about = "mark one summary stale, keeping its children: rebuilt from them, as a re-roll.",
        after_help = "The summaries above it are marked stale too. Build then rewrites them."
    )]
    Reroll {
        #[arg(help = "a summary's line id, like 2184+8")]
        id: String,
    },
    #[command(
        about = "make tree N the current tree, stale or not.",
        after_help = "Nothing is built by it: a stale summary keeps its old text, and a missing \
                      one shows the placeholder, until `ai memory build`. A tree being built is \
                      left as it is."
    )]
    Use {
        #[arg(help = "a tree's number, as `tree` lists it")]
        n: u64,
    },
    #[command(
        about = "drop tree N: the current tree cannot be dropped; the tree being built is cancelled."
    )]
    Drop {
        #[arg(help = "a tree's number, as `tree` lists it")]
        n: u64,
    },
    #[command(about = "show the summaries that differ between two trees.")]
    Diff {
        #[arg(help = "a tree's number")]
        a: u64,
        #[arg(help = "another tree's number")]
        b: u64,
    },
}

impl TreeCmd {
    /// Its name and arguments, as typed.
    fn typed(&self) -> Vec<String> {
        match self {
            TreeCmd::Rebuild { range } => ["rebuild".into()]
                .into_iter()
                .chain(range.clone())
                .collect(),
            TreeCmd::Reroll { id } => vec!["reroll".into(), id.clone()],
            TreeCmd::Use { n } => vec!["use".into(), n.to_string()],
            TreeCmd::Drop { n } => vec!["drop".into(), n.to_string()],
            TreeCmd::Diff { a, b } => vec!["diff".into(), a.to_string(), b.to_string()],
        }
    }
}

impl Command {
    /// Its name and arguments, as typed; a note's text is in the store.
    fn typed(&self) -> (&'static str, Vec<String>) {
        match self {
            Command::View { whole, tree, meta } => (
                "view",
                whole
                    .then(|| "--whole".into())
                    .into_iter()
                    .chain(tree.map(|n| format!("--tree={n}")))
                    .chain(meta.args())
                    .collect(),
            ),
            Command::Note { .. } => ("note", Vec::new()),
            Command::Build { dry_run } => (
                "build",
                dry_run.then(|| "--dry-run".into()).into_iter().collect(),
            ),
            Command::Pause => ("pause", Vec::new()),
            Command::Resume => ("resume", Vec::new()),
            Command::Tree { cmd } => ("tree", cmd.as_ref().map(TreeCmd::typed).unwrap_or_default()),
            Command::Grep(g) => ("grep", g.typed()),
            Command::Index(a) => ("index", a.args()),
            Command::Zoom { id, tree, meta } => (
                "zoom",
                std::iter::once(id.clone())
                    .chain(tree.map(|n| format!("--tree={n}")))
                    .chain(meta.args())
                    .collect(),
            ),
            Command::Show { id } => ("show", vec![id.clone()]),
            Command::Config => ("config", Vec::new()),
            Command::Import { file } => ("import", vec![file.display().to_string()]),
            Command::Stats(st) => ("stats", st.args()),
            Command::PromptHook => ("prompt-hook", Vec::new()),
        }
    }
}

/// How commands reach their settings, stdin and stdout; tests swap in their own.
pub struct Runtime {
    /// Whether stdout is a terminal, where views print whole.
    pub terminal: bool,
    /// Whether stderr is a terminal, where `build` draws its bars.
    pub bars: bool,
    /// What `[memory]` in `ai.toml` sets, read by the commands that use it.
    pub config: Box<dyn Fn() -> Result<Config>>,
    pub stdin: Box<dyn Fn() -> io::Result<String>>,
    /// Where paged output is saved for `ai page`.
    pub views: Box<dyn Fn() -> Result<PathBuf>>,
    /// What the environment tells of the agent, model and session running the command, recorded
    /// with its notes and its use.
    pub who: Box<dyn Fn() -> Told>,
}

impl Default for Runtime {
    fn default() -> Runtime {
        Runtime {
            terminal: false,
            bars: false,
            config: Box::new(|| Ok(Config::default())),
            stdin: Box::new(|| io::read_to_string(io::stdin())),
            views: Box::new(page::cache),
            who: Box::new(prov::env_who),
        }
    }
}

/// Starts `ai <tool> build`, detached, on the store `name` names to it; it logs to
/// `summarise.log` in `log_dir`, its stderr too.
pub fn spawn_summariser(
    tool: &str,
    log_dir: &Path,
    name: impl FnOnce(&mut Process) -> &mut Process,
) -> Result<()> {
    log::spawn(&log_dir.join(log::SUMMARISE_LOG), |c| {
        name(c.args([tool, "build"]))
    })
}

impl Cli {
    /// `view --whole`: the whole view, read and recorded as any view.
    pub fn view_whole() -> Cli {
        Cli {
            command: Some(Command::View {
                whole: true,
                tree: None,
                meta: Meta::default(),
            }),
        }
    }

    /// Runs against the user's memory, with the sizes `ai.toml` sets here, printing to stdout.
    pub fn exec(self) -> Result<ExitCode> {
        let cwd = std::env::current_dir().context("Cannot read the current directory.")?;
        let grep = matches!(self.command, Some(Command::Grep(_)));
        let run = |homes: Homes| {
            let settings = Settings::find(&homes, &cwd);
            let rt = Runtime {
                terminal: io::stdout().is_terminal(),
                bars: progress::terminal(),
                config: Box::new(move || Config::read(&settings)),
                ..Runtime::default()
            };
            self.run_with(&homes, &mut io::stdout().lock(), &rt)
        };
        match Homes::user().and_then(run) {
            Err(e) if grep => Err(e.context(Trouble)),
            r => r,
        }
    }

    /// Runs against the memory of the server for `homes`.
    pub fn run_with(self, homes: &Homes, out: &mut dyn Write, rt: &Runtime) -> Result<ExitCode> {
        let command = self.command.unwrap_or(Command::View {
            whole: false,
            tree: None,
            meta: Meta::default(),
        });
        let cwd = std::env::current_dir().ok();
        let dir = super::dir(homes);
        let mut place = cwd.as_deref().map(prov::place).unwrap_or_default();
        if let (Command::Note { .. }, Some(cwd)) = (&command, &cwd) {
            place.project = Project::find(homes, cwd)?.map(|p| p.id).unwrap_or_default();
        }
        let Told { mut who, several } = (rt.who)();
        let noted = matches!(command, Command::Note { .. });
        let (cmd, mut args) = command.typed();
        let mut out = Tally::new(out);
        let quiet = matches!(command, Command::PromptHook);
        let r = match command {
            Command::PromptHook => hook(&mut out, (rt.stdin)(), &dir, &mut who).map(|rule| {
                args.extend(rule.into_iter().flat_map(|r| [REMINDED.into(), r.into()]));
                ExitCode::SUCCESS
            }),
            c => c.run(homes, &mut out, rt, &place, &who),
        };
        // A note is saved whoever wrote it. One whose writer the environment leaves untold is
        // saved too, and says so.
        if let (true, Ok(_), Some(several)) = (noted, &r, &several) {
            eprintln!("{several} This note records no agent, model or session.");
        }
        let error = match &r {
            // A grep that found nothing exits 1, as grep's does, and failed at nothing.
            Ok(c) if *c == ExitCode::SUCCESS || cmd == "grep" => None,
            Ok(_) => Some("exit 1".into()),
            Err(e) => Some(error::line(e)),
        };
        let _ = usage::record(&dir, &Use::new(cmd, args, &place, &who, &out, error));
        if quiet { Ok(ExitCode::SUCCESS) } else { r }
    }
}

impl Command {
    fn run(
        self,
        homes: &Homes,
        out: &mut dyn Write,
        rt: &Runtime,
        place: &Place,
        who: &Who,
    ) -> Result<ExitCode> {
        if let Command::Config = self {
            return config(out, &(rt.config)()?, homes);
        }
        // Codex's rules name these commands.
        let is_named = matches!(
            self,
            Command::View { .. } | Command::Note { .. } | Command::Grep(_) | Command::Zoom { .. }
        );
        let client = match is_named && rules::is_in_session() {
            true => server::client_as_found(homes, START)?,
            false => server::client(homes, START)?,
        };
        let memory = Memory::of(&client);
        let is_adding = matches!(self, Command::Note { .. } | Command::Import { .. });
        old_notes(homes, &memory, is_adding)?;
        let views = || (rt.views)();
        match self {
            Command::PromptHook | Command::Config => unreachable!("they need no server"),
            Command::View { whole, tree, meta } => {
                let lines = (rt.config)()?.get(Knob::ViewLines);
                memory.view(out, lines, tree, &meta, whole || rt.terminal, &views()?)
            }
            Command::Note { text } => {
                let target = (rt.config)()?.get(Knob::NoteChars);
                memory.note(out, &text, target, place, who)
            }
            Command::Build { dry_run } => memory.build(
                out,
                &Build {
                    summariser: summariser::Config::read(&writing::settings(homes))?,
                    dir: &super::dir(homes),
                    is_dry_run: dry_run,
                    bars: rt.bars,
                },
            ),
            Command::Pause => memory.pause(out),
            Command::Resume => memory.resume(out),
            Command::Tree { cmd } => match cmd {
                None => memory.tree_list(out),
                Some(TreeCmd::Rebuild { range }) => memory.tree_rebuild(out, range.as_deref()),
                Some(TreeCmd::Reroll { id }) => memory.tree_reroll(out, &id),
                Some(TreeCmd::Use { n }) => memory.tree_use(out, n),
                Some(TreeCmd::Drop { n }) => memory.tree_drop(out, n),
                Some(TreeCmd::Diff { a, b }) => memory.tree_diff(out, a, b),
            },
            Command::Grep(g) => memory.grep(out, &g, rt.terminal, &views()?),
            Command::Index(a) => memory.index(out, &a, rt.terminal, &views()?),
            Command::Zoom { id, tree, meta } => {
                memory.zoom(out, &id, tree, &meta, rt.terminal, &views()?)
            }
            Command::Show { id } => memory.show(out, &id),
            Command::Import { file } => memory.import(out, &file),
            Command::Stats(st) => memory.stats(&super::dir(homes), out, &st),
        }
    }
}

/// Looks for notes that ai 0.21 left in files and that are not in the store. While the store has no note at
/// all, that is an error, as a read would show an empty memory. Else a read tells of them, and one that
/// `is_adding` is refused, as a new note would take the number of one in the files.
fn old_notes(homes: &Homes, memory: &Memory, is_adding: bool) -> Result<()> {
    let site = Site(homes.clone());
    match memory.lacks(&site)? {
        Lacks::Nothing => {}
        Lacks::All => bail!(
            "Your memory is still in {site}, where ai 0.21 kept it, and not in the store of ai's server. To \
             take it there, run: ai convert"
        ),
        Lacks::Last(shared) if is_adding => bail!(
            "{site} has notes, from number {shared} on, that the store lacks, and a note now would take the \
             number of one of them. Nothing was noted. Run this first: ai convert"
        ),
        Lacks::Last(shared) => tell(format!(
            "{site} has notes, from number {shared} on, that this does not have. To add them, run: ai convert"
        )),
        Lacks::Apart if is_adding => bail!(
            "{site} has notes of an earlier ai that the store lacks. Nothing was noted. `ai convert` says what \
             to do first."
        ),
        Lacks::Apart => tell(format!(
            "{site} has notes of an earlier ai that this does not have. `ai convert` says what to do."
        )),
    }
    Ok(())
}

/// A printed line id, `id+n` or a bare `id` for one message, that names a line within `t` messages.
pub fn line_id(s: &str, t: u64) -> Result<Coord> {
    let Some((id, n)) = Coord::parse(s) else {
        bail!("'{s}' is not a line id. Copy one from the view, like 2184+8 or 7.");
    };
    Coord::at(id, n, t).with_context(|| format!("No line {s}."))
}

fn check(text: &str, target: u64) -> Result<&str> {
    let text = text.trim();
    if text.is_empty() {
        bail!("Empty. A memory is one line of text.");
    }
    if text.contains(['\n', '\r']) {
        bail!(
            "{} lines. A memory is one line: merge them, or note them separately.",
            text.matches('\n').count() + 1
        );
    }
    let (n, limit) = (text.chars().count() as u64, note_limit(target));
    if n > limit {
        bail!(
            "Too long: {n} characters, limit {limit}. Aim for {target}. Compress it, or split it into separate notes."
        );
    }
    Ok(text)
}

/// The memory's instructions for an agent, to paste into its `AGENTS.md` or `CLAUDE.md`: how
/// to read the memory and what to note, with the note's length `cfg` sets. `ai init` prints
/// them when it sets up the memory.
pub fn instructions(cfg: &Config) -> String {
    TEMPLATE
        .replace("{memo}", ME)
        .replace("{chars}", &cfg.get(Knob::NoteChars).to_string())
}

impl Memory<'_> {
    /// `ai memory note`: adds `text`, which `who` writes at `place`, and tells its number. `target` is
    /// the length a note aims for.
    pub fn note(
        &self,
        out: &mut dyn Write,
        text: &str,
        target: u64,
        place: &Place,
        who: &Who,
    ) -> Result<ExitCode> {
        let number = self.add(check(text, target)?, place, who)?;
        writeln!(out, "Saved as {number}.")?;
        // The note is saved whatever becomes of its summary, so a problem is only told.
        match self.summarising(None).map(|now| now.failure) {
            Ok(None) => {}
            Ok(Some(failure)) => tell(format!(
                "Summaries are out of date. {}",
                told_failure(&failure).trim_end()
            )),
            Err(e) => tell(format!(
                "It cannot be told whether summaries are written: {}",
                error::line(&e)
            )),
        }
        Ok(ExitCode::SUCCESS)
    }

    /// `ai memory import`: adds the notes in `file`, a day and a text on each line. As they are of days gone by,
    /// none begins a summary.
    pub fn import(&self, out: &mut dyn Write, file: &Path) -> Result<ExitCode> {
        let Ok(src) = String::from_utf8(fs::read(file).at(file)?) else {
            bail!(
                "{} is not UTF-8 text. Convert it, then import again.",
                pretty(file)
            );
        };
        let mut last = String::new();
        let mut notes = Vec::new();
        for (i, line) in (1..).zip(src.lines()) {
            if line.trim().is_empty() {
                continue;
            }
            let (date, text) = line.split_once(' ').unwrap_or((line, ""));
            if !is_iso_date(date) {
                bail!("line {i}: expected 'YYYY-MM-DD <text>', got: {line}");
            }
            let Ok(day) = date.parse::<Date>() else {
                bail!("line {i}: {date} is not a real date.");
            };
            if *date < *last {
                bail!("line {i}: date {date} precedes the previous line's ({last}).");
            }
            let text = text.trim();
            if text.is_empty() {
                bail!("line {i}: no text.");
            }
            last = date.to_string();
            notes.push((text, day.to_zoned(TimeZone::UTC)?.timestamp()));
        }
        if notes.is_empty() {
            bail!("{} has no notes.", file.display());
        }
        let numbers = self.add_dated(&notes)?;
        let (first, last) = (numbers.first(), numbers.last());
        let (first, last) = first.zip(last).context("The server gave no numbers.")?;
        let k = plural(notes.len() as u64, "note");
        writeln!(out, "Imported {k}, {first} to {last}.")?;
        Ok(ExitCode::SUCCESS)
    }

    /// `ai memory view`: [`Memory::view_text`], whole when `whole`, else in parts, saved in `views` and
    /// read on with `ai page`.
    pub fn view(
        &self,
        out: &mut dyn Write,
        lines: u64,
        tree: Option<u64>,
        meta: &Meta,
        whole: bool,
        views: &Path,
    ) -> Result<ExitCode> {
        let command = format!("{ME} view{}", meta.flags());
        let text = self.view_text(lines, tree, meta)?;
        page::print(out, views, &command, &text, whole)?;
        Ok(ExitCode::SUCCESS)
    }

    /// The view's opening, its `n` lines under their date headers, then [`AWAKE`]. The lines are those of
    /// tree `tree`, or of the current one. In place of a line whose summary is not written it has the lines
    /// of its halves.
    pub fn view_text(&self, n: u64, tree: Option<u64>, meta: &Meta) -> Result<String> {
        let outline = self.outline(tree)?;
        if outline.notes == 0 {
            return Ok(NO_NOTES.replace("{memo}", ME) + AWAKE);
        }
        let unwritten: HashSet<Run> = outline.unwritten.into_iter().collect();
        let mut coords = Vec::new();
        let mut left = cover(outline.notes, n);
        left.reverse();
        while let Some(c) = left.pop() {
            match c.l > 0 && unwritten.contains(&c.into()) {
                true => left.extend(c.children().into_iter().rev()),
                false => coords.push(c),
            }
        }
        // Of the same tree, also if another became the current one meanwhile.
        let lines = self.lines(Some(outline.tree), &coords)?;
        let lines: Option<Vec<_>> = lines.into_iter().collect();
        let lines = lines.context("The server has no line for some of the notes it told of.")?;
        let lines: Vec<_> = coords.into_iter().zip(lines).collect();
        let mut text = HEADER.replace("{memo}", ME) + "\n";
        let lines = dated(&self.printed(&lines, meta)?);
        text.extend(lines.into_iter().map(|l| l + "\n"));
        text += AWAKE;
        Ok(text)
    }

    /// `ai memory tree`: every tree, and for the one being built what it still needs.
    pub fn tree_list(&self, out: &mut dyn Write) -> Result<ExitCode> {
        let trees = self.trees()?;
        for Tree {
            number, stale, due, ..
        } in trees.trees
        {
            if number == trees.current {
                writeln!(out, "tree {number} current")?;
            } else if trees.building == Some(number) {
                writeln!(out, "tree {number} building: {stale} stale, {due} to build")?;
            } else {
                writeln!(out, "tree {number} saved")?;
            }
        }
        Ok(ExitCode::SUCCESS)
    }

    /// `ai memory tree rebuild`: has the summaries over the notes that `range` names written again, or
    /// all of them.
    pub fn tree_rebuild(&self, out: &mut dyn Write, range: Option<&str>) -> Result<ExitCode> {
        let t = self.outline(None)?.notes;
        let (a, b) = match range {
            Some(range) => span(range, t)?,
            None => (0, t),
        };
        if t == 0 {
            bail!("No notes yet to rebuild.");
        }
        let (first, count) = (a, b - a);
        self.rewrite(out, TreeChange::RewriteOver(Run { first, count }))
    }

    /// `ai memory tree reroll <id>`: has one summary written again, and those that are made from it.
    pub fn tree_reroll(&self, out: &mut dyn Write, id: &str) -> Result<ExitCode> {
        let c = line_id(id, u64::MAX)?;
        if c.l == 0 {
            bail!("{id} is a note, which is never rebuilt. Name a summary, like 2184+8.");
        }
        self.rewrite(out, TreeChange::RewriteSummary(c.into()))
    }

    fn rewrite(&self, out: &mut dyn Write, change: TreeChange) -> Result<ExitCode> {
        let trees = self.change_tree(change)?;
        let n = trees.building.context("The server builds no tree.")?;
        let tree = trees.trees.into_iter().find(|tree| tree.number == n);
        let Tree { stale, due, .. } = tree.context("The server does not tell of the tree.")?;
        writeln!(
            out,
            "Tree {n} is being built: {stale} stale, {due} to build. Run `ai memory build`, then `ai memory tree use {n}`."
        )?;
        Ok(ExitCode::SUCCESS)
    }

    /// `ai memory tree use <n>`: makes tree `n` current, stale or not.
    pub fn tree_use(&self, out: &mut dyn Write, n: u64) -> Result<ExitCode> {
        if self.trees()?.current == n {
            writeln!(out, "Tree {n} is already current.")?;
            return Ok(ExitCode::SUCCESS);
        }
        let trees = self.change_tree(TreeChange::Use(n))?;
        writeln!(out, "Tree {n} is current.")?;
        let tree = trees.trees.into_iter().find(|tree| tree.number == n);
        if let Some(Tree { stale, due, .. }) = tree
            && (stale > 0 || due > 0)
        {
            writeln!(
                out,
                "Tree {n} is not built: {stale} stale, {due} to build. Run `ai memory build`."
            )?;
        }
        Ok(ExitCode::SUCCESS)
    }

    /// `ai memory tree drop <n>`: drops tree `n`; the one being built is cancelled.
    pub fn tree_drop(&self, out: &mut dyn Write, n: u64) -> Result<ExitCode> {
        let was_built = self.trees()?.building == Some(n);
        self.change_tree(TreeChange::Drop(n))?;
        match was_built {
            true => writeln!(out, "Cancelled the rebuild in tree {n}.")?,
            false => writeln!(out, "Dropped tree {n}.")?,
        }
        Ok(ExitCode::SUCCESS)
    }

    /// `ai memory tree diff <a> <b>`: the lines whose text differs between trees `a` and `b`.
    pub fn tree_diff(&self, out: &mut dyn Write, a: u64, b: u64) -> Result<ExitCode> {
        let t = self.outline(Some(a))?.notes;
        let coords: Vec<Coord> = (0..LEVELS)
            .take_while(|l| 1 << l <= t)
            .flat_map(|l| (0..t >> l).map(move |i| Coord::new(l, i)))
            .collect();
        let of = |tree| self.lines(Some(tree), &coords);
        let mut any = false;
        for ((c, a_line), b_line) in coords.iter().zip(of(a)?).zip(of(b)?) {
            let [a_text, b_text] = [a_line, b_line].map(|line| line.and_then(|line| line.text));
            if a_text == b_text {
                continue;
            }
            any = true;
            writeln!(out, "{c}")?;
            for (tree, text) in [(a, a_text), (b, b_text)] {
                writeln!(
                    out,
                    "  tree {tree}: {}",
                    text.as_deref().unwrap_or("(not built)")
                )?;
            }
        }
        if !any {
            writeln!(out, "No summaries differ.")?;
        }
        Ok(ExitCode::SUCCESS)
    }

    /// `ai memory show <id>`: where a note or a line came from.
    pub fn show(&self, out: &mut dyn Write, id: &str) -> Result<ExitCode> {
        let c = line_id(id, u64::MAX)?;
        let line = self.lines(None, &[c])?.pop().flatten();
        let line = line.with_context(|| format!("No line {id}."))?;
        // Two texts that fit on one line became one with the last note under them.
        let note = self.messages_of(Coord::leaf(c.end() - 1))?.pop();
        let note = note.with_context(|| format!("No line {id}."))?;
        let mut fields;
        let (writer, text) = match c.l {
            0 => {
                let p = note.place;
                fields = vec![
                    ("ts", note.ts),
                    ("kind", note.kind.name().into()),
                    ("origin", note.origin),
                    ("repo", p.repo),
                    ("project", p.project),
                    ("head", p.head),
                    ("branch", p.branch),
                ];
                (note.who, note.text)
            }
            _ => {
                let Some(text) = line.text else {
                    bail!("{c} is not summarised yet. Run: {ME} zoom {c}");
                };
                let (ts, origin, writer) = match line.summary {
                    Some(s) => (ts_of(s.time), origin(s.origin, &s.device), who(s.writer)),
                    None => (note.ts, note.origin, Who::default()),
                };
                fields = vec![("ts", ts), ("origin", origin)];
                (writer, text)
            }
        };
        fields.extend([
            ("agent", writer.agent),
            ("model", writer.model),
            ("session", writer.session),
        ]);
        writeln!(out, "{c}")?;
        for (k, v) in fields {
            writeln!(out, "{k:<8}{}", dash(&v))?;
        }
        writeln!(out, "text    {text}")?;
        Ok(ExitCode::SUCCESS)
    }
}

/// The notes a `tree rebuild` argument names, `[a, b)`: `a..b`, or the notes under a line id.
fn span(arg: &str, t: u64) -> Result<(u64, u64)> {
    let Some((a, b)) = arg.split_once("..") else {
        let c = line_id(arg, t)?;
        return Ok((c.id(), c.end()));
    };
    let num = |x: &str| {
        x.parse::<u64>()
            .with_context(|| format!("'{arg}' is not a range: write a..b."))
    };
    let (a, b) = (num(a)?, num(b)?);
    if a >= b || b > t {
        bail!("No notes {a}..{b}: the memory holds {t} messages.");
    }
    Ok((a, b))
}

fn is_iso_date(d: &str) -> bool {
    d.len() == 10
        && d.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// The sizes, as `cfg` has them. How many levels a summary's writer is shown is for the server, which reads the
/// user's own `ai.toml` alone.
fn config(out: &mut dyn Write, cfg: &Config, homes: &Homes) -> Result<ExitCode> {
    let cfg = Config {
        source_levels: Config::read(&writing::settings(homes))?.source_levels,
        ..cfg.clone()
    };
    for k in Knob::ALL {
        let note = match cfg.overridden(k) {
            Some(_) => format!(" (default {})", k.default()),
            None => String::new(),
        };
        writeln!(out, "{:<13} {:<7} {}{note}", k.key(), cfg.get(k), k.what())?;
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn line_ids() {
        assert_eq!(line_id("16+16", 32).unwrap(), Coord::new(4, 1));
        assert_eq!(line_id("7", 8).unwrap(), Coord::leaf(7));
        assert_eq!(line_id("7+1", 8).unwrap(), Coord::leaf(7));
        for bad in ["16+16", "3+2", "4+3", "x", "#7", "7-8", "31+1", "31"] {
            assert!(line_id(bad, 31).is_err(), "{bad}");
        }
        let c = Coord::leaf(7);
        assert_eq!(
            line_id(&c.to_string(), 8).unwrap(),
            c,
            "a printed id reads back"
        );
    }
}
