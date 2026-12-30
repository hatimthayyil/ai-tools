use std::{
    env,
    io::{self, IsTerminal, Write},
    path::Path,
    process::ExitCode,
};

use anyhow::{Context, Result};
use clap::Args;
use clap_complete::ArgValueCandidates;

use crate::{
    memory::{
        self,
        prov::{self, Told},
    },
    page,
    settings::Settings,
    settings_file::Homes,
    summariser::Who,
    thread,
};

/// `ai view`: the memory's whole view, read as `ai memory view`, then the project's threads
/// and a thread's view (`thread::thread_view`), then the memory's [`memory::AWAKE`]; whole on a
/// terminal, else in parts read on with `ai page`, cut between memory lines and thread entries.
#[derive(Args, Debug)]
pub struct Cli {
    #[arg(help = thread::THREAD_HELP, add = ArgValueCandidates::new(thread::complete::threads))]
    thread: Option<String>,
    #[arg(
        long,
        hide = true,
        help = "plumbing: the whole view at once, not in parts"
    )]
    whole: bool,
    #[command(flatten)]
    session: thread::Session,
}

impl Cli {
    /// Runs against the user's memory, in the current directory, printing to stdout.
    pub fn exec(self) -> Result<ExitCode> {
        let cwd = env::current_dir().context("Cannot read the current directory.")?;
        let terminal = io::stdout().is_terminal();
        let out = &mut io::stdout().lock();
        self.run(&Homes::user()?, &cwd, out, terminal, || prov::env_who().who)
    }

    /// Runs against the memory of the server for `homes` and the threads in them, in `cwd`, printing to
    /// `out`; whole on a `terminal`. The memory records its read as run by the agent, model
    /// and session `who` gives.
    pub fn run(
        self,
        homes: &Homes,
        cwd: &Path,
        out: &mut dyn Write,
        terminal: bool,
        who: impl Fn() -> Who + 'static,
    ) -> Result<ExitCode> {
        let thread = thread::thread_view(homes, cwd, self.thread, self.session)?;
        let settings = Settings::find(homes, cwd);
        let rt = memory::Runtime {
            config: Box::new(move || memory::Config::read(&settings)),
            who: Box::new(move || Told {
                who: who(),
                several: None,
            }),
            ..memory::Runtime::default()
        };
        let mut text = b"# Memory\n\n".to_vec();
        let woke = memory::Cli::view_whole().run_with(homes, &mut text, &rt)?;
        if woke != ExitCode::SUCCESS {
            out.write_all(&text)?;
            return Ok(woke);
        }
        let text = String::from_utf8(text).context("The memory's view is not UTF-8.")?;
        let mut entries: Vec<String> = text.split_inclusive('\n').map(String::from).collect();
        let mut command = "ai view".to_string();
        if let Some(thread::ThreadView {
            name,
            threads,
            entries: view,
        }) = thread
        {
            let awake = entries.pop_if(|e| *e == memory::AWAKE);
            entries.extend(threads.map(|t| format!("\n{t}")));
            entries.extend(view.into_iter().enumerate().map(|(k, e)| match k {
                0 => format!("\n{e}"),
                _ => e,
            }));
            entries.extend(awake.map(|e| format!("\n{e}")));
            command += &format!(" {name}");
        }
        page::print_entries(
            out,
            &page::cache()?,
            &command,
            &entries,
            self.whole || terminal,
        )?;
        Ok(ExitCode::SUCCESS)
    }
}
