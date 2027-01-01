//! The client for a command that needs the server: one that is not older than the command, and that is
//! started, and installed as a service, where there is none.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};

use ai_server::{
    api::Identity,
    client::{Client, Error},
    service::{SERVICE, SOCKET, Service},
};
use anyhow::{Context, Result, bail};
use semver::Version;

use super::{
    Program, UNINSTALLED, VERSION, connect, install, installing, is_same_program, on_path, service,
    told,
};
use crate::{file::pretty, settings_file::Homes};

/// A client of the server for `homes`, for a command that needs it and can wait `limit` for one. See
/// [`client_of`].
pub fn client(homes: &Homes, limit: Duration) -> Result<Client> {
    client_of(
        homes,
        &Program::this()?,
        service(homes).as_ref(),
        limit,
        &mut io::stderr().lock(),
    )
}

/// A client of the server for `homes`, which runs the version of `this` or a later one.
///
/// Where `service` listens, a request itself starts a server. With no server and no service, it
/// installs `service`, where `this` is installed on `PATH`, and says so on `notice`.
///
/// A server of an earlier version is asked to stop where `service` runs it and would start `this` in its
/// place. Any other goes on, and is an error: what stopped it would only find another like it.
///
/// It gives up after `limit`, but that installing the service, which happens once, may take longer. A
/// server that stops takes up to [`FINISHING`](ai_server::server::FINISHING), so a shorter limit may find
/// it stopping.
pub fn client_of(
    homes: &Homes,
    this: &Program,
    service: Option<&Service>,
    limit: Duration,
    notice: &mut dyn Write,
) -> Result<Client> {
    let client = connect(homes)?;
    let wanted = Version::parse(&this.version)?;
    let mut stopped_older = false;
    let deadline = Instant::now() + limit;
    let left = || deadline.saturating_duration_since(Instant::now());
    loop {
        match client.identity(left()) {
            Ok(server) => {
                let runs = Version::parse(&server.version)
                    .with_context(|| format!("The server's version is {:?}", server.version))?;
                if runs >= wanted {
                    return Ok(client);
                }
                let started = started_by(service, &server).with_context(|| {
                    format!(
                        "The server is ai {runs}, older than this ai, {wanted}, and it cannot be told \
                         whether its service runs it"
                    )
                })?;
                match &started {
                    Some(program) if !stopped_older && is_same_program(program, &this.path) => {}
                    _ => bail!(older(homes, this, &server, started.as_deref())),
                }
                client
                    .stop(server.process_id, left())
                    .map_err(|e| told(e, service))?;
                writeln!(
                    notice,
                    "Stopped ai server {runs}, older than this ai, {wanted}."
                )?;
                stopped_older = true;
            }
            // It waits also for one that stops, as the next request then starts another.
            Err(Error::NotListening { .. } | Error::Stopping { .. }) if !left().is_zero() => {
                sleep(Duration::from_millis(20));
            }
            Err(Error::NoServer(_)) => {
                first_need(homes, &client, this, service, left(), notice)?;
            }
            Err(Error::TimedOut(_)) => return Err(told(Error::TimedOut(limit), service)),
            Err(e) => return Err(told(e, service)),
        }
    }
}

/// [`client`] for a command that Codex's rules name, in a session of Codex: it starts, installs and replaces
/// no server, and says what does that outside Codex.
pub fn client_as_found(homes: &Homes, limit: Duration) -> Result<Client> {
    let client = connect(homes)?;
    let wanted = Version::parse(VERSION)?;
    let folder = pretty(&homes.machine);
    let deadline = Instant::now() + limit;
    loop {
        // Looked up first, because a request would start a server where a service manager listens.
        if client.holder()?.is_none() {
            bail!(
                "No server runs for {folder}, and in a session of Codex this command starts none. `ai memory \
                 view`, run outside Codex, starts it or says how."
            );
        }
        let left = deadline.saturating_duration_since(Instant::now());
        match client.identity(left) {
            Ok(server) => {
                let runs = Version::parse(&server.version)
                    .with_context(|| format!("The server's version is {:?}", server.version))?;
                if runs < wanted {
                    bail!(
                        "The server for {folder} is ai {runs}, older than this ai, {wanted}, and in a session \
                         of Codex this command does not replace it. `ai memory view`, run outside Codex, \
                         replaces it or says how."
                    );
                }
                return Ok(client);
            }
            Err(Error::NotListening { .. } | Error::Stopping { .. } | Error::NoServer(_))
                if !left.is_zero() =>
            {
                sleep(Duration::from_millis(20));
            }
            Err(Error::TimedOut(_)) => return Err(told(Error::TimedOut(limit), None)),
            Err(e) => return Err(told(e, None)),
        }
    }
}

/// The program that `service` starts, where it is what runs `server`.
fn started_by(service: Option<&Service>, server: &Identity) -> Result<Option<PathBuf>> {
    match service {
        Some(service)
            if service.is_supported()? && service.process_id()? == Some(server.process_id) =>
        {
            Ok(Some(service.program()?))
        }
        _ => Ok(None),
    }
}

/// That `server` is older than `this`, and what to update; `started` is the program that a service
/// started it from.
fn older(homes: &Homes, this: &Program, server: &Identity, started: Option<&Path>) -> String {
    let update = match started {
        Some(program) => format!(
            "Its service starts {}: update that one, or have it start this one by `ai server \
             install`.",
            pretty(program)
        ),
        None => "No service of ai runs it: end it by `ai server stop`, and start this one by `ai \
                 server run`."
            .to_owned(),
    };
    format!(
        "The server for {} is ai {}, {}, older than this ai, {}, {}. {update}",
        pretty(&homes.machine),
        server.version,
        pretty(&server.program),
        this.version,
        pretty(&this.path),
    )
}

/// Installs `service`, for a command that found no server. An error where that cannot help.
fn first_need(
    homes: &Homes,
    client: &Client,
    this: &Program,
    service: Option<&Service>,
    limit: Duration,
    notice: &mut dyn Write,
) -> Result<()> {
    let folder = pretty(&homes.machine);
    let none = || format!("No server runs for {folder}. `ai server run` starts one.");
    let Some(service) = service else {
        bail!(none());
    };
    if !service.is_supported().with_context(none)? {
        bail!(none());
    }
    // Of commands that come here at once, one installs, and the others find its server.
    let _lock = installing(homes)?;
    if service.is_registered()? {
        return match client.identity(limit) {
            Err(e @ Error::NoServer(_)) if service.has_failed()? => Err(told(e, Some(service))),
            Err(Error::NoServer(_)) => bail!(
                "No server runs for {folder}, though its service is installed: {SOCKET} does not \
                 listen. `systemctl --user start {SOCKET}` starts it."
            ),
            _ => Ok(()),
        };
    }
    if homes.machine.join(UNINSTALLED).exists() {
        bail!(
            "No server runs for {folder}, and you uninstalled its service. `ai server install` \
             installs it again, and `ai server run` runs a server without it."
        );
    }
    let Some(program) = installed(this).next() else {
        bail!(
            "No server runs for {folder}, and this ai, {}, is not installed on PATH, where its service \
             would find it. `ai server install` has the service run it from where it is, and `ai \
             server run` runs a server without one.",
            pretty(&this.path)
        );
    };
    install(homes, client, service, &program)?;
    writeln!(
        notice,
        "Installed ai's server as a service of systemd, {SERVICE}, which runs {} from each login \
         on. `ai server uninstall` removes it.",
        pretty(&program)
    )?;
    Ok(())
}

/// The paths on the `PATH` of `this` by which it is installed, and so by which later versions will be. A
/// build of cargo's in a `target` folder is not installed, nor is a path in Nix's store, which holds one
/// version and may be removed.
pub(super) fn installed(this: &Program) -> impl Iterator<Item = PathBuf> {
    on_path(&this.search_path).filter(|ai| {
        is_same_program(ai, &this.path)
            && !ai.iter().any(|part| part == "target")
            && !ai.starts_with("/nix/store")
    })
}
