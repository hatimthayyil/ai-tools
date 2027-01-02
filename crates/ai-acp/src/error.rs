//! What can fail, and what of it is told.

use std::{io, path::PathBuf, process::ExitStatus, sync::Arc};

use agent_client_protocol as acp;

/// Why something failed. It can be cloned, as the end of an agent is told to each of its sessions.
#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    #[error("There is no program {0} on the PATH.")]
    Missing(String),
    #[error("The agent cannot start in {0}, which is not a directory.")]
    Directory(PathBuf),
    #[error("Cannot start {program}")]
    Start {
        program: String,
        #[source]
        cause: Arc<io::Error>,
    },
    /// `said` is the end of its error output, here and below.
    #[error("The agent ended by itself, {status}.{}", last(.said))]
    Exited { status: ExitStatus, said: String },
    #[error("The agent closed its output, and was ended.{}", last(.said))]
    Closed { said: String },
    /// The caller stopped the agent, or dropped it.
    #[error("The agent was stopped.")]
    Stopped,
    /// `methods` are the names of the ways to sign in that the agent offers.
    #[error("The agent asks for a sign-in: {said}.{}", offered(.methods))]
    SignIn { said: String, methods: Vec<String> },
    /// The agent answered with an error, or with what cannot be used, such as a version of the protocol
    /// other than 1.
    #[error("The request {method} to the agent failed")]
    Refused {
        method: &'static str,
        #[source]
        cause: Box<acp::Error>,
    },
    #[error("The agent cannot continue a session: it does not declare session/resume.")]
    NoResume,
    #[error(
        "The agent cannot be told anything before the first message: it does not declare \
         sessionCapabilities.systemPrompt."
    )]
    NoSystemPrompt,
    #[error("The connection to the agent failed.{}", last(.said))]
    Connection {
        said: String,
        #[source]
        cause: Box<acp::Error>,
    },
    #[error("Cannot write the record of the protocol's lines")]
    Record(#[source] Arc<io::Error>),
    #[error("The session's turn has not ended, and it takes one prompt at a time.")]
    TurnRuns,
    #[error("The question was answered already, as its turn was cancelled.")]
    Answered,
    #[error("The agent has withdrawn the question.")]
    Withdrawn,
}

impl Error {
    /// The error of a message that could not be sent.
    pub(crate) fn connection(cause: acp::Error) -> Error {
        Error::Connection {
            said: String::new(),
            cause: Box::new(cause),
        }
    }

    /// The error that an agent answered `method` with. `methods` are the names of its ways to sign in.
    pub(crate) fn refused(method: &'static str, cause: acp::Error, methods: &[String]) -> Error {
        match cause.code == acp::ErrorCode::AUTH_REQUIRED {
            true => Error::SignIn {
                said: cause.message,
                methods: methods.to_vec(),
            },
            false => Error::Refused {
                method,
                cause: Box::new(cause),
            },
        }
    }
}

fn last(said: &str) -> String {
    match said.is_empty() {
        true => String::new(),
        false => format!(" It last wrote to its error output:\n{said}"),
    }
}

fn offered(methods: &[String]) -> String {
    match methods.is_empty() {
        true => String::new(),
        false => format!(" It offers: {}.", methods.join(", ")),
    }
}
