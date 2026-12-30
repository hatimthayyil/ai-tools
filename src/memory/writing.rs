//! What the server has the memory's summaries written with: the summariser of `[summariser]` in the user's
//! `ai.toml`, and the memory's own instructions to it. A server is of no project, so what a project's
//! `ai.toml` sets does not count.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use ai_server::{
    api::{Run, Spent, Writer},
    summaries::{Retry, Setup, Summariser, Task, Text},
};
use anyhow::{Context, Result};

use super::{
    Config,
    compact::{Job, SourceText, Step, summarize},
    config::Knob,
};
use crate::{
    error,
    file::AtPath,
    log,
    settings::Settings,
    settings_file::Homes,
    summariser::{self, Backend, CALLS, Spend},
    tree::Coord,
};

/// The settings that count for the server's summaries: the user's own.
pub fn settings(homes: &Homes) -> Settings {
    Settings::find(homes, Path::new("/"))
}

/// How the server for `homes` has its summaries written.
pub fn setup(homes: &Homes) -> Setup {
    let settings = settings(homes);
    let dir = super::dir(homes);
    let of = settings.clone();
    Setup {
        is_automatic: Box::new(move || Ok(Config::read(&of)?.summarise_in_background())),
        make: Box::new(move || {
            let config = summariser::Config::read(&settings)?;
            let levels = Config::read(&settings)?.get(Knob::SourceLevels);
            fs::create_dir_all(&dir).at(&dir)?;
            let backend = config.backend(None, &dir.join(CALLS))?;
            Ok(Arc::new(WithBackend::new(backend, levels, &dir)))
        }),
        retry: Retry::default(),
    }
}

/// A summariser that asks a [`Backend`], and logs what each call took.
pub struct WithBackend {
    backend: Arc<dyn Backend>,
    levels: u64,
    log: PathBuf,
}

impl WithBackend {
    /// Asks `backend`, each call shown `levels` levels. It logs to `summarise.log` in `dir`.
    pub fn new(backend: Arc<dyn Backend>, levels: u64, dir: &Path) -> WithBackend {
        WithBackend {
            backend,
            levels,
            log: dir.join(log::SUMMARISE_LOG),
        }
    }
}

impl Summariser for WithBackend {
    fn jobs(&self) -> usize {
        self.backend.jobs()
    }

    fn levels(&self) -> u32 {
        u32::try_from(self.levels).unwrap_or(u32::MAX)
    }

    fn write(&self, task: &Task, spent: &mut Spent) -> Result<(String, Writer)> {
        let _log = log::init(&self.log)?;
        let job = job(task)?;
        let (start, mut took) = (Instant::now(), Spend::default());
        let written = summarize(&*self.backend, &job, &mut took);
        *spent = Spent {
            requests: took.requests,
            retries: took.retries,
            tokens: took.all.tokens(),
            cost: took.all.cost,
        };
        let (node, secs) = (job.node, log::secs(start.elapsed()));
        match written {
            Ok((who, text)) => {
                let chars = text.chars().count();
                summariser::spend!(info, took, { node = %node, chars, secs }, "built");
                let writer = Writer {
                    agent: who.agent,
                    model: who.model,
                    session: who.session,
                };
                Ok((text, writer))
            }
            Err(e) => {
                summariser::spend!(warn, took, { node = %node, error = error::line(&e), secs }, "failed");
                Err(e)
            }
        }
    }

    fn stop(&self) {
        self.backend.stop();
    }
}

fn job(task: &Task) -> Result<Job> {
    let Run { first, count } = task.run;
    let node = Coord::at(first, count, u64::MAX);
    let node = node.with_context(|| format!("{} is no line of a tree.", task.run))?;
    let step = match &task.texts[..] {
        [note] => Step::Compress(note.text.clone()),
        [first, second] => Step::Merge(source(first), source(second)),
        texts => anyhow::bail!("{} texts to combine, and not one or two.", texts.len()),
    };
    Ok(Job { node, step })
}

fn source(text: &Text) -> SourceText {
    SourceText {
        text: text.text.clone(),
        from: text.from.iter().map(source).collect(),
    }
}
