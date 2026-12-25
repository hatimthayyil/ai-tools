//! The index: which words the notes of a store use, so that a reader can learn a word to search
//! for. `spec/index.qnt` specifies it. The memory and a thread each give their notes to one
//! [`Index`], which is made anew for each question, and [`told`] writes its answer.

pub mod forms;
mod near;
mod pieces;
mod rank;
#[cfg(test)]
pub(crate) mod replay;
mod told;
pub mod words;

use clap::Args;

pub use near::{Near, near};
pub use pieces::{LENGTH, pieces};
pub use rank::{
    Answer, Entry, Index, Listing, MINIMUM, Measures, Note, Reading, Said, Suggestion, Suggestions,
    score,
};
pub use told::{Names, Turns, told};

/// How many words are listed or suggested at most, if `-m` gives no number.
const LIMIT: usize = 30;

/// What is asked of an index, and how many words it lists or suggests.
#[derive(Args, Debug)]
pub struct Asked {
    #[arg(
        value_name = "WORD|ID",
        help = "a word, in any form; or an id, as zoom takes, or of any run: 2048+300"
    )]
    pub what: String,
    #[arg(
        short = 'm',
        long = "max-count",
        value_name = "N",
        default_value_t = LIMIT as u64,
        value_parser = clap::value_parser!(u64).range(1..),
        help = "list at most N keywords or suggestions"
    )]
    max: u64,
}

impl Asked {
    /// The most words to list, or to suggest.
    pub fn limit(&self) -> usize {
        self.max as usize
    }

    /// The arguments, as typed, or in an order that reads back as the same.
    pub fn args(&self) -> Vec<String> {
        let max = match self.limit() {
            LIMIT => Vec::new(),
            _ => vec!["-m".into(), self.max.to_string()],
        };
        match self.what.starts_with('-') {
            true => [max, vec!["--".into(), self.what.clone()]].concat(),
            false => [vec![self.what.clone()], max].concat(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_read_back_as_the_same() {
        for (what, max, args) in [
            ("ing", 30, &["ing"][..]),
            ("ing", 9, &["ing", "-m", "9"]),
            ("-ing", 9, &["-m", "9", "--", "-ing"]),
        ] {
            let what = what.into();
            assert_eq!(Asked { what, max }.args(), args);
        }
    }
}
