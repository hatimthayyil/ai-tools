//! `ai server`: the server that is to own the store. The crate `ai-server` holds it; this is its
//! command.

use std::{
    io::{self, Write},
    process::ExitCode,
};

use ai_server::client::{self, Client};
use anyhow::{Context, Result, anyhow};
use clap::{Args, Subcommand};

use crate::{file::pretty, settings_file::Homes};

/// `ai server`.
#[derive(Args)]
pub struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    #[command(
        about = "run the server here, until Ctrl-C or SIGTERM.",
        after_help = "One server runs for each ~/.ai; a second one is refused. Ctrl-C or SIGTERM stops it once the requests it has are answered, 10 seconds later at most, and a second one at once."
    )]
    Run,
    #[command(about = "which server runs; exits 1 when none does.")]
    Status,
}

impl Cli {
    pub fn exec(self) -> Result<ExitCode> {
        // The data folder is `~/.ai`, not `~/ai`, which git carries to other machines.
        let data_folder = Homes::user()?.machine;
        let mut out = io::stdout();
        match self.command {
            Command::Run => {
                let version = env!("CARGO_PKG_VERSION");
                ai_server::server::run(&data_folder, version, || {
                    writeln!(
                        out,
                        "ai server {version} for {}, process {}, listens on {}.",
                        pretty(&data_folder),
                        std::process::id(),
                        pretty(&ai_server::socket_path(&data_folder)),
                    )?;
                    Ok(())
                })?;
            }
            Command::Status => {
                let client = Client::new(&data_folder).context("Cannot start a client")?;
                let status = client.status().map_err(|e| match e {
                    client::Error::NoServer(folder) => anyhow!(
                        "No server runs for {}. `ai server run` starts one.",
                        pretty(&folder)
                    ),
                    e => e.into(),
                })?;
                writeln!(
                    out,
                    "Version: {}\nData folder: {}\nProcess: {}\nStarted: {:.0}",
                    status.version,
                    pretty(&status.data_folder),
                    status.process_id,
                    status.started,
                )?;
            }
        }
        Ok(ExitCode::SUCCESS)
    }

    /// Whether this command stops by itself on SIGTERM and SIGINT.
    pub fn handles_termination(&self) -> bool {
        matches!(self.command, Command::Run)
    }
}
