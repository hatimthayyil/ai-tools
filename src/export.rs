//! `ai export`: the export of the server's store brought up to date now, and written as plain text where the
//! user asks for that, with the session files of the archive.

use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

use ai_server::{
    api::{ArchivedFile, LONGEST_ADDITION, Span, Version},
    client::Client,
};
use anyhow::{Context, Result, bail, ensure};
use clap::Args;
use ring::digest::{self, SHA256};

use crate::{
    error,
    file::{hex, pretty},
    server,
    settings_file::Homes,
};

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
        help = "write all to FOLDER too, as plain text: the records, a file for each device and a line for each; and in sessions/ the archived session files, as their harnesses wrote them"
    )]
    text: Option<PathBuf>,
    #[arg(
        long,
        requires = "text",
        help = "with --text, write the earlier versions of the session files too, which a harness changed"
    )]
    all_versions: bool,
}

impl Cli {
    pub fn exec(self) -> Result<ExitCode> {
        let client = server::client(&Homes::user()?, START)?;
        let export = client.export(LIMIT)?;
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
            write_sessions(
                &client,
                &folder.join("sessions"),
                self.all_versions,
                &mut out,
            )?;
        }
        Ok(ExitCode::SUCCESS)
    }
}

/// Writes the archived files of every session to the folder `to`: for each harness a folder, and in it one
/// for each session, by the harness's own id. What cannot be written is an error at the end, after the rest.
fn write_sessions(
    client: &Client,
    to: &Path,
    all_versions: bool,
    out: &mut dyn Write,
) -> Result<()> {
    let sessions = client.archived_sessions(LIMIT)?;
    let mut problems = Vec::new();
    let mut count = 0;
    for session in &sessions {
        let folder = to.join(plain(&session.harness)).join(plain(&session.key));
        for file in &session.files {
            // A version of which only a part came is not what the harness wrote.
            let versions = file.versions.iter();
            let newest = versions.clone().rfind(|its| its.is_complete);
            let newest = newest.or(file.versions.last()).map(|its| its.number);
            for version in versions {
                let is_newest = newest == Some(version.number);
                if !is_newest && !all_versions {
                    continue;
                }
                let folder = match is_newest {
                    true => folder.clone(),
                    false => folder.join(format!("version-{}", version.number)),
                };
                let path = folder.join(name(file));
                match write_version(client, file, version, &path) {
                    Ok(()) => count += 1,
                    Err(e) => problems.push(error::line(&e)),
                }
                if !version.is_complete {
                    writeln!(out, "Only the first part was archived: {}", pretty(&path))?;
                }
            }
        }
    }
    if count > 0 {
        let of = sessions.len();
        writeln!(out, "{} holds {count} files of {of} sessions.", pretty(to))?;
    }
    match problems.is_empty() {
        true => Ok(()),
        false => bail!("{}", problems.join("\n")),
    }
}

/// `text` as the name of a folder.
fn plain(text: &str) -> String {
    match text {
        "" | "." | ".." => "_".to_owned(),
        text => text.replace('/', "_"),
    }
}

/// Where a file goes in the folder of its session. The names of files beside the session file are the
/// harness's, and lead nowhere else.
fn name(file: &ArchivedFile) -> PathBuf {
    let Some(beside) = &file.file.beside else {
        return "session.jsonl".into();
    };
    let parts = Path::new(beside).components().map(|part| match part {
        Component::Normal(name) => name.to_owned(),
        _ => "_".into(),
    });
    Path::new("beside").join(parts.collect::<PathBuf>())
}

/// Writes a version to a new file at `path`, or none if it does not come as it was archived.
fn write_version(
    client: &Client,
    file: &ArchivedFile,
    version: &Version,
    path: &Path,
) -> Result<()> {
    let cannot = || format!("Cannot write {}", pretty(path));
    let folder = path.parent().with_context(cannot)?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .with_context(cannot)?;
    let mut out = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(cannot)?;
    let mut write = || {
        let mut hash = digest::Context::new(&SHA256);
        let mut from = 0;
        while from < version.length {
            let span = Span {
                file: file.file.clone(),
                version: version.number,
                from,
                length: (version.length - from).min(LONGEST_ADDITION as u64),
            };
            let bytes = client.archived_bytes(&span, LIMIT)?;
            hash.update(&bytes);
            out.write_all(&bytes)?;
            from += span.length;
        }
        ensure!(
            hex(hash.finish().as_ref()) == version.sha256,
            "The archive has it otherwise than it was added."
        );
        Ok(())
    };
    let written = write().with_context(cannot);
    if written.is_err() {
        fs::remove_file(path).with_context(cannot)?;
    }
    written
}
