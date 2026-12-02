//! Everything that calls a model to write a summary: the backends, the request for one line
//! and its retries, the pool that runs calls at once, what the calls spent, and `[summariser]` in
//! `ai.toml`.

mod api;
mod backend;
mod claude;
mod line;
mod pool;
mod spend;

use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};

use anyhow::{Result, bail};
use genai::chat::ReasoningEffort;
use serde::{Deserialize, Deserializer, de::Error};

use crate::{
    error,
    file::pretty,
    settings::Settings,
    settings_file::{Layer, positive},
};

use api::{Api, Provider};
pub use backend::{Backend, Block, Conversation, JOBS, MakeBackend, Usage};
pub use claude::CALLS;
use claude::ClaudeCode;
pub use line::{NODE, SCALE, WORDS, Who, limit, ruler, write_line};
pub use pool::{Done, Pool};
pub(crate) use spend::spend;
pub use spend::{Spend, TRIES};

/// How long `build --rebuild` waits for a running summariser.
pub const WAIT: Duration = Duration::from_secs(60);

/// The settings `read` gave, if they can make a backend ([`Config::check`]). If they can't, says
/// why on stderr and gives none: the summariser a command starts in the background tells its
/// errors only to its log, so the command that would start it is where a person sees them.
pub fn usable(read: Result<Config>) -> Option<Config> {
    match read.and_then(|c| c.check().map(|()| c)) {
        Ok(c) => Some(c),
        Err(e) => {
            eprintln!(
                "No summariser started, so summaries stay out of date until this is fixed: {}",
                error::line(&e)
            );
            None
        }
    }
}

/// `[summariser]` in `ai.toml`: what writes every summary, for threads, memory and notes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Default [`Kind::Claude`].
    pub backend: Option<Kind>,
    /// In the backend's own spelling, `<provider>/<model>` for [`Kind::Api`]; default Sonnet.
    #[serde(deserialize_with = "model")]
    pub model: Option<String>,
    /// How hard the model thinks; unset, the backend's own default: medium for
    /// [`Kind::Claude`], the provider's for [`Kind::Api`].
    pub effort: Option<Effort>,
    /// Calls a build runs at once; default [`JOBS`].
    #[serde(deserialize_with = "positive")]
    pub jobs: Option<usize>,
    /// `[summariser.keys]`: for [`Kind::Api`], the shell command that prints each provider's
    /// key, by the provider's name in `model`. A key goes only to the provider it is set for; a
    /// provider with none takes its key from its environment variable. Only the user's own
    /// `ai.toml` may set it, as [`Config::read`] checks.
    #[serde(deserialize_with = "keys")]
    pub keys: BTreeMap<String, String>,
}

/// Where a summary is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Claude Code in print mode, `claude -p`.
    Claude,
    /// A provider's API through `genai`; see `Api`.
    Api,
}

/// `[summariser] effort`: one of genai's reasoning efforts, `zero` (or `none`), `minimal`,
/// `low`, `medium`, `high`, `xhigh` and `max`, or a budget of thinking tokens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Effort(String);

/// The efforts `claude --effort` takes.
const CLAUDE_EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

impl Effort {
    /// This effort as genai takes it.
    pub fn reasoning(&self) -> ReasoningEffort {
        self.0.parse().expect("an effort is checked as it is read")
    }

    /// This effort as `claude --effort` takes it; an error if it takes no such level.
    pub fn claude(&self) -> Result<&str> {
        match CLAUDE_EFFORTS.contains(&self.0.as_str()) {
            true => Ok(&self.0),
            false => bail!(
                "`[summariser] effort = \"{}\"` is no effort `claude -p` takes: with \
                 `backend = \"claude\"`, use {}.",
                self.0,
                CLAUDE_EFFORTS.join(", ")
            ),
        }
    }
}

impl<'de> Deserialize<'de> for Effort {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Effort, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Word(String),
            Budget(i64),
        }
        let given = match Raw::deserialize(d)? {
            Raw::Word(w) => w.trim().to_string(),
            Raw::Budget(n) if n > 0 && u32::try_from(n).is_ok() => n.to_string(),
            Raw::Budget(n) => {
                return Err(D::Error::custom(format!(
                    "{n} is no budget: give at least 1 thinking token"
                )));
            }
        };
        match given.parse::<ReasoningEffort>() {
            Ok(ReasoningEffort::Budget(0)) | Err(_) => Err(D::Error::custom(format!(
                "`{given}` is no effort: use zero, minimal, low, medium, high, xhigh, max, or a \
                 budget of thinking tokens"
            ))),
            Ok(e) => Ok(Effort(e.to_string())),
        }
    }
}

fn model<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match String::deserialize(d)?.trim() {
        "" => Err(D::Error::custom(
            "is empty: name a model, or leave the key out",
        )),
        m => Ok(Some(m.into())),
    }
}

fn keys<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    let mut keys = BTreeMap::<String, String>::deserialize(d)?;
    for (provider, command) in &mut keys {
        Provider::named(provider, "[summariser.keys]").map_err(D::Error::custom)?;
        *command = command.trim().to_string();
        if command.is_empty() {
            return Err(D::Error::custom(format!(
                "`{provider}` is empty: give a command that prints the key, or leave it out"
            )));
        }
    }
    Ok(keys)
}

impl Config {
    /// The backend, Claude Code unless set.
    pub fn kind(&self) -> Kind {
        self.backend.unwrap_or(Kind::Claude)
    }

    /// The model, `sonnet` unless set.
    pub fn model(&self) -> String {
        self.model.clone().unwrap_or_else(|| "sonnet".into())
    }

    /// Calls at once, [`JOBS`] unless set.
    pub fn jobs(&self) -> usize {
        self.jobs.unwrap_or(JOBS)
    }

    /// `[summariser]` as `settings` set it, each file's keys over those beneath it. Only the
    /// user's own file may set `[summariser.keys]`: a project's settings never run commands.
    pub fn read(settings: &Settings) -> Result<Config> {
        settings.part_checked("summariser", Config::over, |path, layer, c| match layer {
            Layer::Project | Layer::Local if !c.keys.is_empty() => bail!(
                "{}: [summariser.keys] belongs in your own {}: a project's settings never \
                     run commands.",
                pretty(path),
                settings.user_file()
            ),
            _ => Ok(()),
        })
    }

    /// These settings, then `base`'s for those unset here.
    fn over(self, base: Config) -> Config {
        Config {
            backend: self.backend.or(base.backend),
            model: self.model.or(base.model),
            effort: self.effort.or(base.effort),
            jobs: self.jobs.or(base.jobs),
            keys: base.keys.into_iter().chain(self.keys).collect(),
        }
    }

    /// What stops these settings making their backend, as far as shows without running a
    /// command or a model: an effort or a model the backend can't take, a provider with no key
    /// set.
    pub fn check(&self) -> Result<()> {
        match self.kind() {
            Kind::Claude => self
                .effort
                .as_ref()
                .map_or(Ok(()), |e| e.claude().map(drop)),
            Kind::Api => Provider::of(&self.model())?
                .key_command(&self.keys)
                .map(drop),
        }
    }

    /// The backend, with `model` over the configured one, keeping its calls in `calls`.
    pub fn backend(&self, model: Option<&str>, calls: &Path) -> Result<Arc<dyn Backend>> {
        let model = model.map_or_else(|| self.model(), str::to_string);
        let jobs = self.jobs();
        Ok(match self.kind() {
            Kind::Claude => {
                let effort = self.effort.as_ref().map(Effort::claude).transpose()?;
                let c = ClaudeCode::new(claude::find()?, &model, calls)?.with_jobs(jobs);
                Arc::new(match effort {
                    Some(e) => c.with_effort(e),
                    None => c,
                })
            }
            Kind::Api => {
                let effort = self.effort.as_ref().map(Effort::reasoning);
                Arc::new(Api::new(&model, effort, jobs, &self.keys, calls)?)
            }
        })
    }

    /// [`Config::backend`] with the configured model, for a store's runtime.
    pub fn maker(self) -> Box<MakeBackend> {
        Box::new(move |calls| self.backend(None, calls))
    }
}
