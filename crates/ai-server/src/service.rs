//! The server as a service of the user's service manager, which listens on the server's socket from
//! login and starts the server then, and again whenever something connects while none runs.
//!
//! The manager is systemd, the only one so far. What is particular to it stays behind [`Service`], so
//! that another system's can take its place there.

use std::{
    ffi::OsStr,
    fs, io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, anyhow, bail};

/// The unit that listens, and the unit that it starts. `nix/home.nix` declares the same two.
pub const SOCKET: &str = "ai-tools-server.socket";
pub const SERVICE: &str = "ai-tools-server.service";

const SOCKET_UNIT: &str = "\
# Written by `ai server install`.
[Unit]
Description=The socket of ai's server

[Socket]
ListenStream=%h/.ai/server.sock
SocketMode=0600

[Install]
WantedBy=sockets.target
";

/// The service of the server for the data folder in the user's home, the only one it can be for: the
/// manager knows nothing of where a command was told to find another.
pub struct Service {
    systemctl: PathBuf,
    home: PathBuf,
    /// Where the user's own units are.
    units: PathBuf,
}

impl Service {
    /// The service by the manager that `systemctl` commands, for the user whose home is `home` and
    /// whose configuration is in `config_home`, `~/.config` by default.
    pub fn new(systemctl: impl Into<PathBuf>, home: &Path, config_home: &Path) -> Service {
        Service {
            systemctl: systemctl.into(),
            home: home.to_path_buf(),
            units: config_home.join("systemd/user"),
        }
    }

    /// Where the units are written.
    pub fn units(&self) -> &Path {
        &self.units
    }

    /// Whether this system has a service manager that `ai` knows. An error where it has one that
    /// cannot be reached, or that is not the one of the user whose home this is.
    pub fn is_supported(&self) -> Result<bool> {
        if !cfg!(target_os = "linux") {
            return Ok(false);
        }
        let read = match self.output(["show", "--property=UnitPath", "--value"]) {
            Err(e) if is_missing(&e) => return Ok(false),
            read => read?,
        };
        let is_read = format!(" {} ", read.trim()).contains(&format!(" {} ", self.units.display()));
        if !is_read || !self.has_home(&self.output(["show-environment"])?) {
            bail!(
                "systemd runs with another home or configuration folder than this command, whose \
                 units would be in {}.",
                self.units.display()
            );
        }
        Ok(true)
    }

    /// Whether `environment`, as systemd prints its own, has the home of this service.
    fn has_home(&self, environment: &str) -> bool {
        let Some(home) = environment.lines().find_map(|l| l.strip_prefix("HOME=")) else {
            return false;
        };
        // It quotes a value that a shell would split.
        let quoted = home.strip_prefix("$'").and_then(|h| h.strip_suffix('\''));
        match (
            fs::canonicalize(quoted.unwrap_or(home)),
            fs::canonicalize(&self.home),
        ) {
            (Ok(theirs), Ok(ours)) => theirs == ours,
            _ => false,
        }
    }

    /// Whether the manager knows the service, whoever wrote its units.
    pub fn is_registered(&self) -> Result<bool> {
        Ok(self.property(SOCKET, "LoadState")? != "not-found")
    }

    /// Whether the service failed to run a server, or is about to try once more after it did.
    pub fn has_failed(&self) -> Result<bool> {
        let state = self.property(SERVICE, "ActiveState")?;
        Ok(state == "failed" || state == "activating")
    }

    /// The process of the server that the service runs; `None` where it runs none.
    pub fn process_id(&self) -> Result<Option<u32>> {
        let id = self.property(SERVICE, "MainPID")?.parse()?;
        Ok(Some(id).filter(|id| *id != 0))
    }

    /// The program that the service starts.
    pub fn program(&self) -> Result<PathBuf> {
        // It prints `{ path=/bin/ai ; argv[]=/bin/ai server run ; ... }`.
        let start = self.property(SERVICE, "ExecStart")?;
        start
            .split_once("path=")
            .and_then(|(_, rest)| rest.split_once(" ; argv[]="))
            .map(|(path, _)| PathBuf::from(path))
            .with_context(|| format!("systemd says of {SERVICE} that it starts {start:?}"))
    }

    /// Writes the units, for the `ai` at `program`, in place of any that `ai` wrote before, and has
    /// the manager take them up at each login. The service is stopped then: [`Service::start`]
    /// follows.
    pub fn install(&self, program: &Path) -> Result<()> {
        self.refuse_links()?;
        fs::create_dir_all(&self.units)
            .with_context(|| format!("Cannot make {}", self.units.display()))?;
        for (unit, text) in [
            (SOCKET, SOCKET_UNIT.to_owned()),
            (SERVICE, service_unit(program)?),
        ] {
            let path = self.units.join(unit);
            fs::write(&path, text).with_context(|| format!("Cannot write {}", path.display()))?;
        }
        self.output(["daemon-reload"])?;
        self.output(["stop", SOCKET, SERVICE])?;
        self.output(["enable", SOCKET, SERVICE])?;
        Ok(())
    }

    /// Has the manager listen, and start the server. No other server may have the data folder.
    pub fn start(&self) -> Result<()> {
        self.forget_failures()?;
        self.output(["start", SOCKET, SERVICE]).map(drop)
    }

    /// Stops the service and removes the units and what enabled them, or what is left of those;
    /// `false` where there was nothing of them.
    pub fn uninstall(&self) -> Result<bool> {
        self.refuse_links()?;
        // `systemctl disable` refuses once a unit's file is missing.
        let left: Vec<_> = [
            self.units.join(SOCKET),
            self.units.join(SERVICE),
            self.units.join("sockets.target.wants").join(SOCKET),
            self.units.join("default.target.wants").join(SERVICE),
        ]
        .into_iter()
        .filter(|path| path.symlink_metadata().is_ok())
        .collect();
        if left.is_empty() {
            return Ok(false);
        }
        let mut stop = vec!["stop"];
        for unit in [SOCKET, SERVICE] {
            if self.property(unit, "ActiveState")? != "inactive" {
                stop.push(unit);
            }
        }
        if stop.len() > 1 {
            self.output(stop)?;
        }
        self.forget_failures()?;
        for path in left {
            fs::remove_file(&path).with_context(|| format!("Cannot remove {}", path.display()))?;
        }
        self.output(["daemon-reload"])?;
        Ok(true)
    }

    /// Clears the failures that would have the manager refuse to start the units again.
    fn forget_failures(&self) -> Result<()> {
        for unit in [SOCKET, SERVICE] {
            if self.property(unit, "ActiveState")? == "failed" {
                self.output(["reset-failed", unit])?;
            }
        }
        Ok(())
    }

    fn property(&self, unit: &str, name: &str) -> Result<String> {
        let value = self.output(["show", "--property", name, "--value", unit])?;
        Ok(value.trim().to_owned())
    }

    /// Refuses where a unit is a link, as Home Manager makes them: what made it would undo a change.
    fn refuse_links(&self) -> Result<()> {
        for unit in [SOCKET, SERVICE] {
            let path = self.units.join(unit);
            if path.is_symlink() {
                bail!(
                    "{} is a link, so ai did not write it. Change the service where it is \
                     declared, such as your Home Manager configuration.",
                    path.display()
                );
            }
        }
        Ok(())
    }

    /// What `systemctl --user` prints on `args`.
    fn output<'a>(&self, args: impl IntoIterator<Item = &'a str>) -> Result<String> {
        let args: Vec<_> = args.into_iter().collect();
        let command = || format!("`systemctl --user {}`", args.join(" "));
        let output = Command::new(&self.systemctl)
            .arg("--user")
            .args(&args)
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("Cannot run {}", command()))?;
        if !output.status.success() {
            return Err(
                anyhow!("{}", String::from_utf8_lossy(&output.stderr).trim())
                    .context(format!("{} failed", command())),
            );
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// Whether `e` is that there is no `systemctl`.
fn is_missing(e: &anyhow::Error) -> bool {
    e.downcast_ref::<io::Error>()
        .is_some_and(|e| e.kind() == io::ErrorKind::NotFound)
}

/// The unit that runs the server. It takes its socket from the other one also when login starts it.
/// It is not restarted after it ended well, as when a newer `ai` asked it to stop: the next connection
/// starts it. A stop signals the server alone at first, which then ends the harnesses that it runs.
/// `AI_HOME` would have it serve another folder than the one its socket is in.
fn service_unit(program: &Path) -> Result<String> {
    Ok(format!(
        "\
# Written by `ai server install`.
[Unit]
Description=ai's server
Requires={SOCKET}
After={SOCKET}

[Service]
ExecStart={} server run
KillMode=mixed
UnsetEnvironment=AI_HOME
Restart=on-failure

[Install]
WantedBy=default.target
",
        quoted(program.as_os_str())?
    ))
}

/// `program` as systemd reads it at the start of `ExecStart`, where `%`, `"` and `\` mean something.
fn quoted(program: &OsStr) -> Result<String> {
    let program = program
        .to_str()
        .with_context(|| format!("{} is not UTF-8.", program.display()))?;
    let mut out = String::from('"');
    for c in program.chars() {
        match c {
            '%' => out.push_str("%%"),
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => bail!("The path of ai has a control character: {program:?}."),
            c => out.push(c),
        }
    }
    out.push('"');
    Ok(out)
}
