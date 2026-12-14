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
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{Error, IgnoredAny},
};
use toml::Spanned;

use crate::{
    error,
    settings::Settings,
    settings_file::{Layer, positive},
    tell::tell,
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

/// The settings `read` gave, if they can make a backend ([`Config::check`]). If they can't, tells
/// why ([`tell`]) and gives none: the summariser a command starts in the background tells its
/// errors only to its log, so the command that would start it is where a person sees them.
pub fn usable(read: Result<Config>) -> Option<Config> {
    match read.and_then(|c| c.check().map(|()| c)) {
        Ok(c) => Some(c),
        Err(e) => {
            tell(format!(
                "No summariser started, so summaries stay out of date until this is fixed: {}",
                error::line(&e)
            ));
            None
        }
    }
}

/// `[summariser]` in `ai.toml`: what writes every summary, for threads, memory and notes. Each
/// file's keys go over those beneath it, key by key, and each provider's key command over the
/// same provider's beneath it.
#[derive(Clone, Debug, PartialEq, Eq, schematic::Config)]
#[config(rename_all = "kebab-case")]
#[serde(expecting = "a table")]
pub struct Config {
    /// Default [`Kind::Claude`].
    pub backend: Option<Kind>,
    /// In the backend's own spelling, `<provider>/<model>` for [`Kind::Api`]; default Sonnet.
    #[setting(partial(serde(deserialize_with = "model", default)))]
    pub model: Option<String>,
    /// How hard the model thinks; unset, the backend's own default: medium for
    /// [`Kind::Claude`], the provider's for [`Kind::Api`].
    pub effort: Option<Effort>,
    /// Calls a build runs at once; default [`JOBS`].
    #[setting(partial(serde(deserialize_with = "positive", default)))]
    pub jobs: Option<usize>,
    /// `[summariser.key-commands]`: for [`Kind::Api`], the shell command that prints each
    /// provider's key, by the provider's name in `model`. A key goes only to the provider it is
    /// set for; a provider with none takes its key from its environment variable. Only the
    /// user's own `ai.toml` may set it, as [`Config::read`] checks.
    #[setting(
        merge = schematic::merge::merge_btreemap,
        partial(serde(deserialize_with = "key_commands", default))
    )]
    pub key_commands: BTreeMap<String, String>,
}

/// An `ai.toml` as `[summariser]` reads it: that table, the others left to the parts that read
/// them.
#[derive(schematic::Config)]
#[config(allow_unknown_fields)]
struct File {
    #[setting(nested)]
    summariser: Config,
}

/// Where an `ai.toml` sets `[summariser.key-commands]`: the table's header, or its first key
/// where it has none.
#[derive(Deserialize)]
struct KeyCommandsAt {
    summariser: Option<KeyCommandsIn>,
}

#[derive(Deserialize)]
struct KeyCommandsIn {
    #[serde(rename = "key-commands")]
    key_commands: Option<Spanned<IgnoredAny>>,
}

/// Where a summary is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// Claude Code in print mode, `claude -p`.
    Claude,
    /// A provider's API through `genai`; see `Api`.
    Api,
}

/// `[summariser] effort`: one of genai's reasoning efforts, `zero` (or `none`), `minimal`,
/// `low`, `medium`, `high`, `xhigh` and `max`, or a budget of thinking tokens.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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

/// Each entry is read on its own, so a bad one is refused at its own line.
fn key_commands<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<BTreeMap<String, String>>, D::Error> {
    let commands = BTreeMap::<KeyProvider, KeyCommand>::deserialize(d)?;
    Ok(Some(
        commands.into_iter().map(|(p, c)| (p.0, c.0)).collect(),
    ))
}

/// A key of `[summariser.key-commands]`: a provider genai knows.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct KeyProvider(String);

impl<'de> Deserialize<'de> for KeyProvider {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<KeyProvider, D::Error> {
        let name = String::deserialize(d)?;
        Provider::named(&name, "[summariser.key-commands]").map_err(D::Error::custom)?;
        Ok(KeyProvider(name))
    }
}

/// A value of `[summariser.key-commands]`: a command, trimmed.
struct KeyCommand(String);

impl<'de> Deserialize<'de> for KeyCommand {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<KeyCommand, D::Error> {
        match String::deserialize(d)?.trim() {
            "" => Err(D::Error::custom(
                "is empty: give a command that prints the key, or leave it out",
            )),
            c => Ok(KeyCommand(c.into())),
        }
    }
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
    /// user's own file may set `[summariser.key-commands]`: a project's settings never run
    /// commands.
    pub fn read(settings: &Settings) -> Result<Config> {
        let loaded = settings.layered::<File>()?;
        for (s, own) in &loaded.files {
            let commands = own
                .summariser
                .as_ref()
                .and_then(|c| c.key_commands.as_ref());
            if matches!(s.layer(), Layer::User) || commands.is_none_or(BTreeMap::is_empty) {
                continue;
            }
            let at: KeyCommandsAt = toml::from_str(s.text())?;
            let span = at.summariser.and_then(|t| t.key_commands).map(|k| k.span());
            return Err(s.mistake(
                span.expect("a file that sets [summariser.key-commands] holds it"),
                &format!(
                    "[summariser.key-commands] belongs in your own {}: a project's settings never \
                     run commands.",
                    settings.user_file()
                ),
            ));
        }
        Ok(loaded.config.summariser)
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
                .key_command(&self.key_commands)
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
                Arc::new(Api::new(&model, effort, jobs, &self.key_commands, calls)?)
            }
        })
    }

    /// [`Config::backend`] with the configured model, for a store's runtime.
    pub fn maker(self) -> Box<MakeBackend> {
        Box::new(move |calls| self.backend(None, calls))
    }
}
