use std::{error::Error, fmt};

/// The condition of an act did not hold, so nothing was changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the act is not possible on this thread as it is")
    }
}

impl Error for Refused {}
