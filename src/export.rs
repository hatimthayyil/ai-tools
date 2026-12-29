//! `ai export`: the export of the server's store brought up to date now, and written as plain text where the
//! user asks for that.

use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
    time::Duration,
};

use anyhow::Result;
use clap::Args;

use crate::{file::pretty, server, settings_file::Homes};

/// How long to wait for a server.
const START: Duration = Duration::from_secs(15);
/// How long to wait for the export. The first is of the whole store, which can be of many gigabytes.
const LIMIT: Duration = Duration::from_secs(60 * 60);

/// `ai export`.
#[derive(Args)]
pub struct Cli {
    #[arg(
        long,
        value_name = "FOLDER",
        help = "write the records to FOLDER too, as plain text: a file for each device, a line for each record"
    )]
    text: Option<PathBuf>,
}

impl Cli {
    pub fn exec(self) -> Result<ExitCode> {
        let export = server::client(&Homes::user()?, START)?.export(LIMIT)?;
        let mut out = io::stdout();
        writeln!(
            out,
            "{} holds every record up to {:.0}.",
            pretty(&export.folder),
            export.time
        )?;
        for stray in export.strays {
            writeln!(out, "Not a file of the export: {}", pretty(&stray))?;
        }
        if let Some(folder) = self.text {
            ai_server::write_text(&export.folder, &folder)?;
            writeln!(out, "{} holds them as plain text.", pretty(&folder))?;
        }
        Ok(ExitCode::SUCCESS)
    }
}
