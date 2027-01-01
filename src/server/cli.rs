//! The `ai server` command.

use std::{
    io::{self, Write},
    process::ExitCode,
};

use ai_server::{
    server::Harnesses,
    service::{SERVICE, SOCKET, Service},
};
use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};

use super::{VERSION, connect, install, service, stop, told};
use crate::{acp, file::pretty, ingest, memory, settings_file::Homes, snapshots};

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
        after_help = "One server runs for each ~/.ai; a second one is refused. Ctrl-C, SIGTERM or a closed terminal stops it once the requests it has are answered, 10 seconds later at most, and a second one at once."
    )]
    Run,
    #[command(about = "which server runs; exits 1 when none does.")]
    Status,
    #[command(
        about = "ask the server to stop, and wait until it has.",
        after_help = "It ends once the requests it has are answered, 10 seconds later at most. Under its service, the next command that asks it something starts it again. A server that has the data folder but does not answer gets SIGTERM."
    )]
    Stop,
    #[command(
        about = "have systemd run the server from login on, and start it now.",
        after_help = "It writes two units of your systemd user manager, a socket and the service that the socket starts, and enables them. The service runs the ai that this command is, by its path on PATH where it is there. A server that runs already is stopped first.\n\nIt is for the ~/.ai of your home, not for another that AI_HOME names. systemd is the only service manager it knows so far."
    )]
    Install,
    #[command(
        about = "stop the server that systemd runs, and remove its units.",
        after_help = "It stays uninstalled until ai server install: a command that needs the server then fails where none runs."
    )]
    Uninstall,
}

impl Cli {
    pub fn exec(self) -> Result<ExitCode> {
        let homes = Homes::user()?;
        let data_folder = &homes.machine;
        let mut out = io::stdout();
        match self.command {
            Command::Run => {
                let (snapshots, summaries) = (snapshots::load(&homes)?, memory::setup(&homes));
                let harnesses = Harnesses {
                    conversations: acp::harnesses(),
                    ingest: ingest::setup(&homes),
                };
                ai_server::server::run(
                    data_folder,
                    VERSION,
                    snapshots,
                    summaries,
                    harnesses,
                    || {
                        writeln!(
                            out,
                            "ai server {VERSION} for {}, process {}, listens on {}.",
                            pretty(data_folder),
                            std::process::id(),
                            pretty(&ai_server::socket_path(data_folder)),
                        )?;
                        Ok(())
                    },
                )?
            }
            Command::Status => {
                let client = connect(&homes)?;
                let status = client
                    .status(super::ANSWER)
                    .map_err(|e| told(e, service(&homes).as_ref()))?;
                writeln!(
                    out,
                    "Version: {}\nData folder: {}\nProcess: {}\nStarted: {:.0}\nDevice: {}\nRecords: {}",
                    status.version,
                    pretty(&status.data_folder),
                    status.process_id,
                    status.started,
                    status.store.device,
                    status.store.records,
                )?;
                let snapshot = status.store.snapshot;
                if let Some(last) = snapshot.last {
                    writeln!(out, "Last snapshot: {last:.0}")?;
                }
                if let Some(failure) = snapshot.failure {
                    writeln!(out, "The snapshot failed: {failure}")?;
                }
                for stray in snapshot.strays {
                    writeln!(out, "Not a file of the export: {}", pretty(&stray))?;
                }
                let archive = status.store.archive;
                if let Some(last) = archive.last {
                    writeln!(out, "Archive last checked: {last:.0}")?;
                }
                if let Some(failure) = archive.failure {
                    writeln!(out, "The check of the archive failed: {failure}")?;
                }
                if let Some(damage) = status.store.damage {
                    writeln!(out, "No records are added. {damage}")?;
                }
                let summaries = client.summarising(None, super::ANSWER)?;
                out.write_all(memory::told(&summaries).as_bytes())?;
            }
            Command::Stop => match stop(&connect(&homes)?)? {
                Some(stopped) => writeln!(
                    out,
                    "Stopped process {}{}.",
                    stopped.process_id,
                    match stopped.by_signal {
                        true => " by SIGTERM, as it did not answer",
                        false => "",
                    }
                )?,
                None => writeln!(out, "No server runs for {}.", pretty(data_folder))?,
            },
            Command::Install => {
                let service = in_home(&homes)?;
                if !service.is_supported()? {
                    bail!(
                        "The server can be installed as a service of systemd only, so far, and \
                         this system has none. `ai server run` runs it here."
                    );
                }
                let client = connect(&homes)?;
                let program = super::Program::this()?.to_run();
                let lock = super::installing(&homes)?;
                install(&homes, &client, &service, &program)?;
                drop(lock);
                let status = client
                    .status(super::ANSWER)
                    .map_err(|e| told(e, Some(&service)))?;
                writeln!(
                    out,
                    "Installed {SOCKET} and {SERVICE} in {}, to run {}.\nai server {} runs, process {}, \
                     and will from each login on.",
                    pretty(service.units()),
                    pretty(&program),
                    status.version,
                    status.process_id
                )?;
            }
            Command::Uninstall => {
                let service = in_home(&homes)?;
                match super::uninstall(&homes, &service)? {
                    true => writeln!(
                        out,
                        "Removed {SOCKET} and {SERVICE} from {}.",
                        pretty(service.units())
                    )?,
                    false => writeln!(out, "No service is installed.")?,
                }
            }
        }
        Ok(ExitCode::SUCCESS)
    }

    /// Whether this command stops by itself on the signals that end others.
    pub fn handles_termination(&self) -> bool {
        matches!(self.command, Command::Run)
    }
}

/// The service for `homes`; refuses where `AI_HOME` moves them, as the service serves the home alone.
fn in_home(homes: &Homes) -> Result<Service> {
    service(homes).with_context(|| {
        format!(
            "The service is for ~/.ai in your home, and AI_HOME names {}. Unset it, or run a server \
             for it: `ai server run`.",
            pretty(&homes.machine)
        )
    })
}
