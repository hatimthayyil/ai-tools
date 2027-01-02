//! An agent: its start, the sessions it opens, and its end.

use std::{
    fs::File,
    future, io,
    path::PathBuf,
    pin::pin,
    process::{Command, ExitStatus},
    sync::Arc,
};

use agent_client_protocol::{
    self as acp, ConnectTo, Handled, JsonRpcRequest,
    schema::ProtocolVersion,
    v1::{
        ConnectionTo,
        schema::{
            Implementation, InitializeRequest, InitializeResponse, NewSessionRequest,
            ResumeSessionRequest, SessionId, SystemPrompt,
        },
    },
};
use tokio::{
    select,
    sync::{oneshot, watch},
    time::timeout,
};

use crate::{
    Error, Events, Session,
    lines::{self, Record},
    process::{Errors, Process, REST},
    session::Sessions,
};

/// An agent program that runs and has answered `initialize`. When it is dropped, the program is ended in
/// the background as by [`Agent::stop`]. When the runtime ends first, or this program does, it has the
/// same time to end by itself, and is made to after that; what it says meanwhile is lost.
pub struct Agent {
    declared: InitializeResponse,
    connection: ConnectionTo<acp::Agent>,
    sessions: Arc<Sessions>,
    life: Life,
}

/// The agent's process, as seen from here.
struct Life {
    /// Nothing is ever sent: that it is dropped is the word to end.
    hold: watch::Sender<()>,
    end: watch::Receiver<Option<End>>,
}

/// How an agent ended.
#[derive(Clone)]
struct End {
    why: Error,
    /// Unknown when it could not be waited for.
    status: Option<ExitStatus>,
}

impl Agent {
    /// Starts `command`, in its directory and its environment, and initializes the connection. `client` is
    /// what the agent is told of who starts it. With `record`, every line of the protocol is written to
    /// that file: after `> ` what went to the agent, after `< ` what came from it.
    ///
    /// The input and outputs of `command` are set here, and its process group: the agent is out of
    /// reach of the signals of this program's terminal. It may take as long as it likes to answer;
    /// dropping the future ends it. An error is told once the agent has ended.
    pub async fn start(
        command: Command,
        client: Implementation,
        record: Option<File>,
    ) -> Result<Agent, Error> {
        Agent::start_unless(command, client, record, future::pending()).await
    }

    /// [`Agent::start`], given up when `stop` completes before the agent has answered: the agent is ended
    /// then as by [`Agent::stop`], and the error is [`Error::Stopped`].
    pub async fn start_unless(
        command: Command,
        client: Implementation,
        record: Option<File>,
        stop: impl Future<Output = ()>,
    ) -> Result<Agent, Error> {
        let (process, pipes) = Process::start(command)?;
        let record = Record::new(record);
        let (to_broken, broken) = oneshot::channel();
        let transport = lines::transport(pipes.input, pipes.output, &record, to_broken);
        let sessions = Arc::new(Sessions::default());
        let (hold, held) = watch::channel(());
        let (ended, end) = watch::channel(None);
        let life = Life { hold, end };
        let (to, connection) = oneshot::channel();
        let connected = connect(transport, sessions.clone(), to, held.clone());
        tokio::spawn({
            let sessions = sessions.clone();
            async move {
                let end = attend(process, pipes.errors, connected, broken, held, record).await;
                sessions.over(end.why.clone());
                ended.send_replace(Some(end));
            }
        });
        let initialized = async {
            // None where the agent has ended, which says why.
            let connection = connection.await.map_err(|_| None)?;
            let request = InitializeRequest::new(ProtocolVersion::V1).client_info(client);
            let answer = connection.send_request(request).block_task().await;
            let declared = answer.map_err(|cause| sessions.refused("initialize", cause))?;
            Ok((connection, declared))
        };
        let initialized = select! {
            initialized = initialized => initialized,
            () = stop => return Err(life.stop().await.why),
        };
        let (connection, declared) = match initialized {
            Ok(initialized) => initialized,
            Err(None) => return Err(life.ended().await.why),
            Err(Some(e)) => {
                life.stop().await;
                return Err(e);
            }
        };
        let names = declared.auth_methods.iter().map(|m| m.name().to_owned());
        let _ = sessions.sign_in.set(names.collect());
        Ok(Agent {
            declared,
            connection,
            sessions,
            life,
        })
    }

    /// What the agent declared of itself: its name and version, what it can do, how one signs in.
    pub fn declared(&self) -> &InitializeResponse {
        &self.declared
    }

    /// Opens a new session that works in `dir`, an absolute path, and gives it no MCP servers. `told` is what
    /// the agent adds to its own instructions for the session: its system prompt, which is no message of the
    /// user's. It is an error if it is given and the agent does not declare that it takes one. It has no time
    /// limit, and an agent may never answer: the caller sets one, and may drop the future at any time.
    pub async fn new_session(
        &self,
        dir: impl Into<PathBuf>,
        told: Option<String>,
    ) -> Result<(Session, Events), Error> {
        let can = &self.declared.agent_capabilities.session_capabilities;
        if told.is_some() && can.system_prompt.is_none() {
            return Err(Error::NoSystemPrompt);
        }
        // It is appended, which every agent that takes one can.
        let told = told.map(|text| SystemPrompt::new(vec![text.into()]));
        let request = NewSessionRequest::new(dir).system_prompt(told);
        self.open("session/new", request, |answer| answer.session_id)
            .await
    }

    /// Continues the session `id`, which the agent opened before, in this process or an earlier one, and
    /// which is not open here now. `dir` is the directory that it works in, the same as before. Nothing of
    /// what was said in it is told again. It is an error if the agent does not declare that it can do this.
    /// The time that it takes is as for [`Agent::new_session`].
    pub async fn resume_session(
        &self,
        id: impl Into<SessionId>,
        dir: impl Into<PathBuf>,
    ) -> Result<(Session, Events), Error> {
        let can = &self.declared.agent_capabilities.session_capabilities;
        if can.resume.is_none() {
            return Err(Error::NoResume);
        }
        let id = id.into();
        let request = ResumeSessionRequest::new(id.clone(), dir);
        self.open("session/resume", request, |_| id).await
    }

    /// Sends `request`, which is `method`, and waits for the session, whose id `id` tells by the answer.
    async fn open<R: JsonRpcRequest<Response: Send + 'static>>(
        &self,
        method: &'static str,
        request: R,
        id: impl FnOnce(R::Response) -> SessionId + Send + 'static,
    ) -> Result<(Session, Events), Error> {
        let (to, opened) = oneshot::channel();
        self.sessions
            .open(&self.connection, method, request, id, to);
        let Ok(opened) = opened.await else {
            return Err(self.life.ended().await.why);
        };
        let (id, events) = opened?;
        let session = Session::new(id, self.connection.clone(), self.sessions.clone());
        Ok((session, events))
    }

    /// Ends the agent, and tells how it ended. Its input is closed, which is how the protocol tells it to
    /// end; if it has not after some seconds, it is sent SIGTERM, and is killed in the end. What it still
    /// says is told to its sessions, and recorded. What it leaves running in its process group is
    /// killed. An error says that it had ended before, and why.
    pub async fn stop(self) -> Result<ExitStatus, Error> {
        match self.life.stop().await {
            End {
                why: Error::Stopped,
                status: Some(status),
            } => Ok(status),
            End { why, .. } => Err(why),
        }
    }
}

impl Life {
    /// Has the agent end, and tells how it did.
    async fn stop(self) -> End {
        drop(self.hold);
        ended(self.end).await
    }

    /// How the agent ended, once it has.
    async fn ended(&self) -> End {
        ended(self.end.clone()).await
    }
}

async fn ended(mut end: watch::Receiver<Option<End>>) -> End {
    match end.wait_for(Option::is_some).await.as_deref() {
        Ok(Some(end)) => end.clone(),
        // The runtime is shutting down, and the agent with it.
        _ => End {
            why: Error::Stopped,
            status: None,
        },
    }
}

/// Runs the connection: hands what comes to `sessions`, and the means to send to `to`. When `held` says
/// so, the agent's input is closed. It ends when the agent's output does.
async fn connect(
    transport: impl ConnectTo<acp::Client> + 'static,
    sessions: Arc<Sessions>,
    to: oneshot::Sender<ConnectionTo<acp::Agent>>,
    mut held: watch::Receiver<()>,
) -> Result<(), acp::Error> {
    let asked = sessions.clone();
    acp::Client
        .v1()
        .on_receive_notification(
            async move |message: acp::UntypedMessage, connection| {
                Ok(match sessions.told(message) {
                    None => Handled::Yes,
                    Some(message) => Handled::No {
                        message: (message, connection),
                        retry: false,
                    },
                })
            },
            acp::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request, responder, _| asked.asked(request, responder),
            acp::on_receive_request!(),
        )
        .connect_with(
            transport,
            async move |connection: ConnectionTo<acp::Agent>| {
                let _ = to.send(connection.clone());
                select! {
                    _ = held.changed() => {
                        let close = acp::UntypedMessage::new(lines::CLOSE_INPUT, ())?;
                        connection.send_notification(close)?;
                        connection.incoming_closed().await;
                    }
                    () = connection.incoming_closed() => {}
                }
                Ok(())
            },
        )
        .await
}

/// Sees the agent through to its end, and tells how it came. It comes when the connection ends, when
/// the process does, when the agent takes no more, or when `held` says so. What the agent says is
/// heard until its process has ended.
async fn attend(
    mut process: Process,
    errors: Errors,
    connected: impl Future<Output = Result<(), acp::Error>>,
    broken: oneshot::Receiver<io::Error>,
    mut held: watch::Receiver<()>,
    record: Record,
) -> End {
    let mut connected = Box::pin(connected);
    let (mut over, mut failed) = (None, None);
    select! {
        result = &mut connected => over = Some(result),
        () = process.exited() => {}
        Ok(e) = broken => failed = Some(acp::Error::into_internal_error(e)),
        _ = held.changed() => {}
    }
    let is_stopped = held.has_changed().is_err();
    let mut end = pin!(process.end());
    // The agent's input is closed by now, or is as soon as what was sent before has gone out.
    let ended = select! {
        ended = &mut end => ended,
        result = &mut connected, if over.is_none() => {
            over = Some(result);
            end.await
        }
    };
    if over.is_none() {
        // What is still in the pipe. It stays open when a process outside the group has it.
        over = timeout(REST, &mut connected).await.ok();
    }
    let said = errors.said().await;
    let status = ended.as_ref().ok().map(|(status, _)| *status);
    let failed = failed.or_else(|| over.and_then(Result::err));
    let why = match (record.failure(), ended, failed) {
        (Some(cause), ..) => Error::Record(cause),
        _ if is_stopped => Error::Stopped,
        // That it takes no more, for one, comes of its end.
        (_, Ok((status, false)), _) => Error::Exited { status, said },
        (_, _, Some(cause)) => Error::Connection {
            said,
            cause: Box::new(cause),
        },
        _ => Error::Closed { said },
    };
    End { why, status }
}
