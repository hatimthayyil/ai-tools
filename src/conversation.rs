//! `ai conversation`: the conversations with harnesses that `ai`'s server holds, asked for by hand. It
//! prints what the server answers, each answer and each event as a line of JSON. It does not run inside a
//! session of a harness, as [`acp::refuse_within_session`] says why.

use std::{
    env,
    io::{self, Write},
    path::{self, PathBuf},
    process::ExitCode,
    time::Duration,
};

use ai_server::api::{
    BranchId, ConversationId, MessageId, SegmentId, ThreadId,
    conversation::{self, Answer, Message, Start},
};
use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use clap_complete::ArgValueCandidates;
use serde::Serialize;

use crate::{acp, harness::Harness, server, settings_file::Homes, thread::complete};

/// How long the server may take to answer, but where a harness has to start or to end.
const ANSWER: Duration = Duration::from_secs(10);

/// How long a harness may take to start or to end, a while longer than the server gives it.
const HARNESS: Duration = Duration::from_secs(90);

/// `ai conversation`.
#[derive(Args, Debug)]
pub struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    #[command(about = "start a conversation with a harness, or continue a session of it.")]
    Start {
        #[arg(help = "the harness, claude or codex", add = ArgValueCandidates::new(complete::harnesses))]
        harness: Harness,
        #[arg(
            long,
            value_name = "DIR",
            help = "where it works; this directory without it"
        )]
        directory: Option<PathBuf>,
        #[arg(
            long,
            value_name = "ID",
            help = "the harness's own id of the session to continue"
        )]
        session: Option<String>,
        #[command(flatten)]
        landing: Option<Landing>,
    },
    #[command(about = "send a message, which begins a turn.")]
    Send {
        conversation: ConversationId,
        message: String,
    },
    #[command(about = "print the events, those that were and those that come, until it has ended.")]
    Events {
        conversation: ConversationId,
        #[arg(
            long,
            default_value_t = 0,
            value_name = "NUMBER",
            help = "only those after this one"
        )]
        after: u64,
    },
    #[command(about = "answer a question for permission.")]
    Answer {
        conversation: ConversationId,
        #[arg(help = "the id of the question")]
        question: String,
        #[arg(help = "the id of one of its options")]
        option: String,
    },
    #[command(about = "stop the turn that runs.")]
    Stop { conversation: ConversationId },
    #[command(
        about = "end a conversation, and its harness.",
        after_help = "It returns once the harness has ended and, where the conversation lands in a thread, its session is read to the end."
    )]
    End { conversation: ConversationId },
    #[command(about = "print those that live.")]
    List,
}

/// Where a conversation lands: all three, or none.
#[derive(Args, Debug)]
struct Landing {
    #[arg(
        long,
        value_name = "ID",
        requires_all = ["branch", "segment"],
        help = "the thread that takes in what is said"
    )]
    thread: ThreadId,
    #[arg(
        long,
        value_name = "ID",
        requires = "thread",
        help = "the branch of that thread"
    )]
    branch: BranchId,
    #[arg(
        long,
        value_name = "ID",
        requires = "thread",
        help = "the id of the segment to open on the branch: segment_, and a UUID as TypeID writes it"
    )]
    segment: SegmentId,
}

impl From<Landing> for conversation::Landing {
    fn from(landing: Landing) -> conversation::Landing {
        conversation::Landing {
            thread: landing.thread,
            branch: landing.branch,
            segment: landing.segment,
        }
    }
}

impl Cli {
    /// Runs in the current directory, printing to stdout.
    pub fn exec(self) -> Result<ExitCode> {
        acp::refuse_within_session(&|name| env::var(name).ok())?;
        let client = server::client(&Homes::user()?, ANSWER)?;
        match self.command {
            Cmd::Start {
                harness,
                directory,
                session,
                landing,
            } => {
                let directory = match directory {
                    Some(directory) => path::absolute(directory),
                    None => env::current_dir(),
                };
                let start = Start {
                    id: ConversationId::new(),
                    harness: harness.name().into(),
                    directory: directory.context("Cannot tell the directory.")?,
                    session,
                    landing: landing.map(Into::into),
                };
                print(&client.start_conversation(&start, HARNESS)?)?;
            }
            Cmd::Send {
                conversation,
                message: text,
            } => {
                let id = MessageId::new();
                let message = Message { id, text };
                print(&client.send_message(conversation, &message, ANSWER)?)?;
            }
            Cmd::Events {
                conversation,
                after,
            } => {
                let mut events = client.events(conversation, after, ANSWER)?;
                while let Some(event) = events.next()? {
                    print(&event)?;
                }
            }
            Cmd::Answer {
                conversation,
                question,
                option,
            } => {
                let answer = Answer { question, option };
                print(&client.answer_question(conversation, &answer, ANSWER)?)?;
            }
            Cmd::Stop { conversation } => print(&client.stop_turn(conversation, ANSWER)?)?,
            Cmd::End { conversation } => print(&client.end_conversation(conversation, HARNESS)?)?,
            Cmd::List => {
                for conversation in client.conversations(ANSWER)? {
                    print(&conversation)?;
                }
            }
        }
        Ok(ExitCode::SUCCESS)
    }
}

fn print(told: &impl Serialize) -> Result<()> {
    let mut out = io::stdout().lock();
    writeln!(out, "{}", serde_json::to_string(told)?)?;
    Ok(out.flush()?)
}
