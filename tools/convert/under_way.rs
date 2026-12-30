//! How far the conversion to the user's store is. A file in `~/.ai` tells of it, so that a run goes on with
//! one that was cut short, undoes the pause that it left, and knows a finished one for what it is.

use std::{
    fs, io,
    path::PathBuf,
    thread::sleep,
    time::{Duration, Instant},
};

use ai_server::{api::Request, client::Client};
use ai_tools::{
    file::{self, AtPath},
    settings_file::Homes,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use super::memory::LIMIT;

const FILE: &str = "convert.json";

/// While this is held the server begins no summary: a model would write what the files have.
pub struct UnderWay {
    path: PathBuf,
    state: State,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
struct State {
    /// Whether a conversion paused the writing of summaries, and has not ended that. A pause of the user's is
    /// theirs to end.
    has_paused: bool,
    /// Whether a conversion was finished: the store had all of it, and it was compared.
    is_finished: bool,
}

impl UnderWay {
    /// Begins a run. `is_empty` says that the store has no notes: whatever was finished was another store's.
    pub fn begin(homes: &Homes, client: &Client, is_empty: bool) -> Result<UnderWay> {
        let before = UnderWay::read(homes)?;
        let is_paused = client.summarising(None, LIMIT)?.is_paused;
        let under_way = UnderWay {
            path: homes.machine.join(FILE),
            state: State {
                has_paused: !is_paused || before.is_some_and(|before| before.has_paused),
                is_finished: !is_empty && before.is_some_and(|before| before.is_finished),
            },
        };
        // First, so that no pause is left that nobody knows of.
        under_way.write()?;
        if !is_paused {
            client.ask_for_summaries(Request::Pause, LIMIT)?;
        }
        // One that is being written is finished, and is to be there before those of the files.
        let deadline = Instant::now() + 2 * LIMIT;
        while !client.summarising(None, LIMIT)?.running.is_empty() {
            ensure!(
                Instant::now() < deadline,
                "The server is still writing a summary. {}",
                under_way.told()
            );
            sleep(Duration::from_millis(100));
        }
        Ok(under_way)
    }

    /// What an earlier run left for the next; `None` if that is nothing.
    pub fn left(homes: &Homes) -> Result<Option<UnderWay>> {
        let state = UnderWay::read(homes)?;
        let state = state.filter(|state| state.has_paused || !state.is_finished);
        Ok(state.map(|state| UnderWay {
            path: homes.machine.join(FILE),
            state,
        }))
    }

    fn read(homes: &Homes) -> Result<Option<State>> {
        let path = homes.machine.join(FILE);
        match fs::read(&path) {
            Ok(text) => {
                let state = serde_json::from_slice(&text);
                Ok(Some(state.with_context(|| {
                    format!("{} is damaged", path.display())
                })?))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).at(&path),
        }
    }

    fn write(&self) -> Result<()> {
        file::replace(&self.path, &serde_json::to_vec(&self.state)?)
    }

    /// Whether an earlier run finished the conversion.
    pub fn was_finished(&self) -> bool {
        self.state.is_finished
    }

    /// What holds until another run succeeds, for the user.
    pub fn told(&self) -> String {
        let mut text = match self.state.is_finished {
            true => "A run of ai convert was cut short.".to_owned(),
            false => {
                "The conversion is not finished: the store may lack summaries and trees of the files. Run ai \
                 convert again to go on with it."
                    .to_owned()
            }
        };
        if self.state.has_paused {
            text += " Until then the server writes no summaries; `ai memory resume` has it go on without.";
        }
        text
    }

    /// Ends the run: the conversion is finished, by this one or an earlier.
    pub fn finish(mut self, client: &Client) -> Result<()> {
        // Before the pause ends, from when on the user can change the trees.
        self.state.is_finished = true;
        self.write()?;
        if self.state.has_paused {
            client.ask_for_summaries(Request::Resume, LIMIT)?;
            self.state.has_paused = false;
            self.write()?;
        }
        Ok(())
    }
}
