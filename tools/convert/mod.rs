//! `ai convert`: takes what the last ai kept as files to the store of the server. So far that is the
//! user's memory ([`memory`]).
//!
//! It reads the files as that ai left them and changes none. It sends what they hold through the routes
//! that every client has, so the server knows nothing of the files.

mod memory;
#[cfg(test)]
mod tests;
mod under_way;

use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};

use ai_server::{client::Client, summaries::Setup};
use ai_tools::{
    file::{AtPath, pretty},
    server,
    settings_file::Homes,
};
use anyhow::{Context, Result};
use tempfile::TempDir;

use self::under_way::UnderWay;

/// How the folder of a temporary store is named, in `~/.ai`.
const REHEARSAL: &str = "convert-rehearsal-";

/// How long to wait for a server.
const START: Duration = Duration::from_secs(30);

/// `ai convert`.
#[derive(clap::Args)]
#[command(
    after_help = "It reads your memory from the files in ~/ai/memory, format 4, which ai 0.21 writes, and \
                  adds it to the store of ai's server in ~/.ai. The files stay as they are.\n\nEvery note \
                  keeps its number, text and time, and every tree its summaries. No model is called. \
                  Afterwards it reads all of it back, and compares it with the files, and what ai memory \
                  view and zoom print from each. It does all this in a temporary store first, and leaves \
                  yours alone if anything differs there.\n\nWhile it runs the server writes \
                  no summaries.\n\nRun it before any note is written to the server: a store that has other \
                  notes in place of these is left alone, and it says what to do. Run it again if it was cut \
                  short: it goes on from there, and adds nothing twice. Run again after it finished, it adds \
                  what the files have gained, and changes no tree.\n\nWhat an ai before 0.21 kept, ai 0.21 converts first: install \
                  that version and run its ai convert."
)]
pub struct Cli {
    #[arg(
        long,
        help = "convert into a temporary store only, and tell whether all of it is the same there"
    )]
    dry_run: bool,
}

impl Cli {
    pub fn exec(self) -> Result<ExitCode> {
        let homes = Homes::user()?;
        let mut out = io::stdout().lock();
        let Some(files) = memory::Files::open(&homes)? else {
            writeln!(
                out,
                "memory: ~/ai/memory holds no notes, nothing to convert."
            )?;
            return Ok(ExitCode::SUCCESS);
        };
        for left in remove_leftovers(&homes, &files)? {
            writeln!(
                out,
                "Removed {}, a copy of your notes that an earlier run left when it was cut short.",
                pretty(&left)
            )?;
        }
        let outcome = match self.dry_run {
            true => rehearse(&homes, &files)?,
            false => {
                // What stops it here need not wait for the rehearsal.
                let client = server::client(&homes, START)?;
                notes_there(&homes, &files, &client)?;
                rehearse(&homes, &files)?;
                writeln!(
                    out,
                    "memory: converting. If this is cut short, run it again: until then the server writes no \
                     summaries."
                )?;
                out.flush()?;
                convert(&homes, &files, &client)?
            }
        };
        writeln!(out, "memory: {}", outcome.told(self.dry_run))?;
        writeln!(out, "  {} is unchanged.", pretty(&files.folder()))?;
        Ok(ExitCode::SUCCESS)
    }
}

/// Removes the temporary stores of runs that were killed, and tells which. No other run uses one: each holds
/// the locks that `_files` holds, from before it makes its own.
fn remove_leftovers(homes: &Homes, _files: &memory::Files) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    for entry in fs::read_dir(&homes.machine).at(&homes.machine)? {
        let entry = entry.at(&homes.machine)?;
        let is_ours = entry.file_name().to_string_lossy().starts_with(REHEARSAL);
        if is_ours && entry.file_type().at(&entry.path())?.is_dir() {
            fs::remove_dir_all(entry.path()).at(&entry.path())?;
            removed.push(entry.path());
        }
    }
    Ok(removed)
}

/// How many notes the store has, as [`memory::notes_there`] tells it. An error also says what an earlier run
/// left unfinished.
fn notes_there(homes: &Homes, files: &memory::Files, client: &Client) -> Result<usize> {
    let there = memory::notes_there(files, client);
    match (there, UnderWay::left(homes)?) {
        (Err(e), Some(left)) => Err(e.context(left.told())),
        (there, _) => there,
    }
}

/// Converts into the user's store.
fn convert(homes: &Homes, files: &memory::Files, client: &Client) -> Result<memory::Outcome> {
    let is_empty = notes_there(homes, files, client)? == 0;
    let under_way = UnderWay::begin(homes, client, is_empty)?;
    match memory::convert(files, client, under_way.was_finished()) {
        Ok(outcome) => {
            under_way.finish(client)?;
            Ok(outcome)
        }
        // All was there before, and nothing is left for another run to do.
        Err(e) if under_way.was_finished() => match under_way.finish(client) {
            Ok(()) => Err(e),
            Err(other) => Err(e.context(other)),
        },
        Err(e) => Err(e.context(under_way.told())),
    }
}

/// Converts into a store of its own, which is removed. A store takes no record back, so what goes wrong is
/// to go wrong here.
fn rehearse(homes: &Homes, files: &memory::Files) -> Result<memory::Outcome> {
    // In ~/.ai, which only the user can read. The path of a server's socket must be short, too.
    let folder = TempDir::with_prefix_in(REHEARSAL, &homes.machine).at(&homes.machine)?;
    let homes = Homes::at(folder.path());
    let server = server::start_with(&homes, Setup::none())?;
    let client = Client::new(&homes.machine).context("Cannot start a client of the server")?;
    let outcome = memory::convert(files, &client, false).context("In a temporary store");
    server.stop()?;
    outcome
}
