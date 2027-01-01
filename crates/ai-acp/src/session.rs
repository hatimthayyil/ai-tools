//! A session: what is asked of it, and what is told of it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak},
};

use agent_client_protocol::{
    self as acp, JsonRpcRequest, UntypedMessage,
    v1::{
        ConnectionTo, Responder,
        schema::{
            CancelNotification, PermissionOptionId, PromptRequest, PromptResponse, RequestId,
            RequestPermissionOutcome, RequestPermissionRequest, RequestPermissionResponse,
            SelectedPermissionOutcome, SessionId, SessionNotification,
        },
    },
};
use tokio::sync::{
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    oneshot,
};

use crate::Error;

/// A session of an [`Agent`](crate::Agent). What comes of its prompts is told by its [`Events`].
#[derive(Clone)]
pub struct Session {
    id: SessionId,
    connection: ConnectionTo<acp::Agent>,
    sessions: Arc<Sessions>,
}

impl Session {
    pub(crate) fn new(
        id: SessionId,
        connection: ConnectionTo<acp::Agent>,
        sessions: Arc<Sessions>,
    ) -> Session {
        Session {
            id,
            connection,
            sessions,
        }
    }

    /// The id that the agent gave it.
    pub fn id(&self) -> &SessionId {
        &self.id
    }

    /// Sends `text` as the user's message, which begins a turn. All that follows, the turn's end too, is
    /// told by the session's [`Events`]. An error here means that nothing was sent.
    pub fn prompt(&self, text: impl Into<String>) -> Result<(), Error> {
        let request = PromptRequest::new(self.id.clone(), vec![text.into().into()]);
        let (sessions, id) = (self.sessions.clone(), self.id.clone());
        // It is held until the prompt is on its way, so that a `cancel` of this turn goes after it.
        // Sending only puts the message in a queue.
        let mut inner = self.sessions.inner();
        let turn = &mut inner.open(&self.id)?.turn;
        if turn.is_some() {
            return Err(Error::TurnRuns);
        }
        *turn = Some(Turn::default());
        // This fails only when the connection has ended, and its end is told to each turn that runs.
        let _ = self
            .connection
            .prepare_request(request)
            .on_receiving_result(async move |answer| {
                sessions.turn_ended(&id, answer);
                Ok(())
            });
        Ok(())
    }

    /// Asks the agent to stop the turn that runs, if one does. The turn ends as others do, with
    /// [`StopReason::Cancelled`](crate::schema::StopReason::Cancelled), and events can come until then. The
    /// session's open questions for permission are answered with "cancelled", as are those that still
    /// come in this turn.
    pub fn cancel(&self) -> Result<(), Error> {
        // Held while it sends, as in `prompt`: another turn cannot begin in between.
        let mut inner = self.sessions.inner();
        let open = inner.open(&self.id)?;
        let Some(turn) = &mut open.turn else {
            return Ok(());
        };
        turn.is_cancelled = true;
        let told = self
            .connection
            .send_notification(CancelNotification::new(self.id.clone()));
        for question in open.questions.drain(..).filter_map(|q| q.upgrade()) {
            // Another answer may have come first.
            let _ = question.answer(RequestPermissionOutcome::Cancelled);
        }
        told.map_err(Error::connection)
    }
}

/// All that the agent tells of a session, in the order in which it came. They wait here until they are
/// taken, however many they are.
pub struct Events(UnboundedReceiver<Event>);

impl Events {
    /// The next one, once it has come. None when the agent has gone: [`Agent::stop`](crate::Agent::stop)
    /// then says how it ended.
    pub async fn next(&mut self) -> Option<Event> {
        self.0.recv().await
    }
}

/// What an agent tells of a session.
#[derive(Debug)]
pub enum Event {
    /// A piece of the reply or of the agent's thoughts, a tool call or a change to one, or any other kind
    /// of update that version 1 of the protocol has. It can come between turns too. Fields that are not in
    /// that version, which some agents add, are left out.
    Update(Box<SessionNotification>),
    /// A notification of the session that is beyond the protocol, or an update of a kind that is unknown
    /// here, as it came.
    Other(UntypedMessage),
    /// The agent asks whether it may do something, and waits for the answer.
    Permission(Permission),
    /// The agent has withdrawn the question with this [`Permission::id`], and takes no answer to it any
    /// more: one that is given is the error [`Error::Withdrawn`].
    Withdrawn(RequestId),
    /// The turn has ended, and the answer holds the reason. An error is the agent's answer to the prompt,
    /// or how the agent ended in the middle of the turn.
    TurnEnded(Result<PromptResponse, Error>),
}

/// A question of the agent's for permission. One that is dropped is answered with "cancelled".
#[derive(Debug)]
pub struct Permission {
    /// What it is about, and the options for the answer.
    pub request: Box<RequestPermissionRequest>,
    question: Arc<Question>,
}

impl Permission {
    /// What tells it from the other questions that are open.
    pub fn id(&self) -> &RequestId {
        &self.question.id
    }

    /// Answers with `option`, which is one of those that the request offers.
    pub fn choose(self, option: PermissionOptionId) -> Result<(), Error> {
        let selected = SelectedPermissionOutcome::new(option);
        self.question
            .answer(RequestPermissionOutcome::Selected(selected))
    }

    /// Answers that there is no decision, for an agent that offers no option that fits.
    pub fn cancel(self) -> Result<(), Error> {
        self.question.answer(RequestPermissionOutcome::Cancelled)
    }
}

impl Drop for Permission {
    fn drop(&mut self) {
        // It fails when there was an answer, which is the usual end.
        let _ = self.question.answer(RequestPermissionOutcome::Cancelled);
    }
}

#[derive(Debug)]
struct Question {
    id: RequestId,
    answer: Mutex<Answer>,
}

/// What has become of a question.
#[derive(Debug)]
enum Answer {
    /// None yet: the way back to the agent, for the one answer that goes it.
    Awaited(Box<Responder<RequestPermissionResponse>>),
    Given,
    /// The agent wants none any more.
    Withdrawn,
}

impl Question {
    fn inner(&self) -> MutexGuard<'_, Answer> {
        self.answer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn answer(&self, outcome: RequestPermissionOutcome) -> Result<(), Error> {
        let mut answer = self.inner();
        match std::mem::replace(&mut *answer, Answer::Given) {
            Answer::Awaited(responder) if responder.cancellation().is_cancelled() => {
                *answer = Answer::Withdrawn;
                // The protocol wants an answer all the same.
                let _ = respond(*responder, RequestPermissionOutcome::Cancelled);
                Err(Error::Withdrawn)
            }
            Answer::Awaited(responder) => respond(*responder, outcome),
            Answer::Given => Err(Error::Answered),
            Answer::Withdrawn => {
                *answer = Answer::Withdrawn;
                Err(Error::Withdrawn)
            }
        }
    }

    /// Whether the agent has withdrawn it before there was an answer. It is answered then.
    fn is_withdrawn(&self) -> bool {
        let is_withdrawn = match &*self.inner() {
            Answer::Awaited(responder) => responder.cancellation().is_cancelled(),
            Answer::Given | Answer::Withdrawn => false,
        };
        if is_withdrawn {
            let _ = self.answer(RequestPermissionOutcome::Cancelled);
        }
        is_withdrawn
    }
}

fn respond(
    responder: Responder<RequestPermissionResponse>,
    outcome: RequestPermissionOutcome,
) -> Result<(), Error> {
    responder
        .respond(RequestPermissionResponse::new(outcome))
        .map_err(Error::connection)
}

/// The sessions of an agent, as its connection tells of them.
#[derive(Default)]
pub struct Sessions {
    inner: Mutex<Inner>,
    /// The names of the agent's ways to sign in, known once it has answered `initialize`.
    pub sign_in: OnceLock<Vec<String>>,
}

#[derive(Default)]
struct Inner {
    open: HashMap<SessionId, Open>,
    /// How many requests for a session have no answer yet.
    awaited: usize,
    /// What came meanwhile of sessions that are not open here. One of them may be a new one, whose id is
    /// known only by the answer.
    early: Vec<(SessionId, UntypedMessage)>,
    /// Why there are none any more.
    over: Option<Error>,
}

struct Open {
    events: UnboundedSender<Event>,
    turn: Option<Turn>,
    /// The questions that may still be open.
    questions: Vec<Weak<Question>>,
}

/// A turn that runs.
#[derive(Default)]
struct Turn {
    is_cancelled: bool,
}

/// A session that has just been opened.
pub type Opened = Result<(SessionId, Events), Error>;

impl Sessions {
    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sign_in(&self) -> &[String] {
        self.sign_in.get().map_or(&[], Vec::as_slice)
    }

    /// The error that stands for `cause`, the answer to `method`. None when there was no answer, as
    /// the connection ended first: then the end of the agent says why.
    pub fn refused(&self, method: &'static str, cause: acp::Error) -> Option<Error> {
        let is_cut =
            acp::is_incoming_transport_closed(&cause) || acp::is_connection_terminated(&cause);
        (!is_cut).then(|| Error::refused(method, cause, self.sign_in()))
    }

    /// Sends `request`, which is `method` and asks for a session, over `connection`. `id` is what tells the
    /// session's id by the answer. What comes of it is told to `to`, which is dropped without a word when
    /// the connection ends first.
    pub fn open<R: JsonRpcRequest<Response: Send + 'static>>(
        self: &Arc<Self>,
        connection: &ConnectionTo<acp::Agent>,
        method: &'static str,
        request: R,
        id: impl FnOnce(R::Response) -> SessionId + Send + 'static,
        to: oneshot::Sender<Opened>,
    ) {
        let sessions = self.clone();
        self.inner().awaited += 1;
        // This fails only when the connection has ended.
        let _ = connection
            .prepare_request(request)
            .on_receiving_result(async move |answer| {
                sessions.opened(method, answer.map(id), to);
                Ok(())
            });
    }

    /// Takes the answer to `method`, the id of the session that it opened. It runs before the next line of
    /// the agent is looked at, so what came early is told before what comes later.
    fn opened(
        &self,
        method: &'static str,
        answer: Result<SessionId, acp::Error>,
        to: oneshot::Sender<Opened>,
    ) {
        let mut inner = self.inner();
        inner.awaited -= 1;
        match answer {
            Ok(id) => {
                let (events, told) = unbounded_channel();
                let open = Open {
                    events,
                    turn: None,
                    questions: Vec::new(),
                };
                for (_, message) in inner.early.extract_if(.., |(of, _)| *of == id) {
                    open.tell(message);
                }
                // When it fails, who asked for the session has gone.
                if to.send(Ok((id.clone(), Events(told)))).is_ok() {
                    inner.open.insert(id, open);
                }
            }
            Err(cause) => {
                if let Some(e) = self.refused(method, cause) {
                    let _ = to.send(Err(e));
                }
            }
        }
        if inner.awaited == 0 {
            inner.early.clear();
        }
    }

    /// Takes a notification. One that is of no session here is given back.
    pub fn told(&self, message: UntypedMessage) -> Option<UntypedMessage> {
        let mut inner = self.inner();
        if acp::is_cancel_request_notification(&message) {
            // The library has marked the question that it names by now.
            inner.open.values_mut().for_each(Open::tell_withdrawn);
            return None;
        }
        let Some(id) = message.params["sessionId"].as_str() else {
            return Some(message);
        };
        let id = SessionId::from(id.to_owned());
        match inner.open.get(&id) {
            Some(open) => open.tell(message),
            None if inner.awaited > 0 => inner.early.push((id, message)),
            None => return Some(message),
        }
        None
    }

    /// Takes a question for permission.
    pub fn asked(
        &self,
        request: RequestPermissionRequest,
        responder: Responder<RequestPermissionResponse>,
    ) -> Result<(), acp::Error> {
        let mut inner = self.inner();
        let Some(open) = inner.open.get_mut(&request.session_id) else {
            let error = acp::Error::invalid_params().data("There is no such session.");
            return responder.respond_with_error(error);
        };
        let question = Arc::new(Question {
            id: responder.id().clone(),
            answer: Mutex::new(Answer::Awaited(Box::new(responder))),
        });
        if open.turn.as_ref().is_some_and(|turn| turn.is_cancelled) {
            // The agent had not heard of it yet.
            let _ = question.answer(RequestPermissionOutcome::Cancelled);
            return Ok(());
        }
        open.questions.retain(|q| q.strong_count() > 0);
        open.questions.push(Arc::downgrade(&question));
        // With nobody to listen it is dropped, and so answered.
        let _ = open.events.send(Event::Permission(Permission {
            request: Box::new(request),
            question,
        }));
        Ok(())
    }

    /// Takes the answer to a prompt, which ends its turn.
    fn turn_ended(&self, id: &SessionId, answer: Result<PromptResponse, acp::Error>) {
        let answer = match answer {
            Ok(answer) => Ok(answer),
            Err(cause) => match self.refused("session/prompt", cause) {
                Some(e) => Err(e),
                // `over` tells it.
                None => return,
            },
        };
        if let Some(open) = self.inner().open.get_mut(id) {
            open.turn = None;
            let _ = open.events.send(Event::TurnEnded(answer));
        }
    }

    /// Ends every session, as the agent has ended: `why` is told to each turn that runs.
    pub fn over(&self, why: Error) {
        let mut inner = self.inner();
        for (_, open) in inner.open.drain() {
            if open.turn.is_some() {
                let _ = open.events.send(Event::TurnEnded(Err(why.clone())));
            }
        }
        inner.over = Some(why);
    }
}

impl Inner {
    fn open(&mut self, id: &SessionId) -> Result<&mut Open, Error> {
        match (self.open.get_mut(id), &self.over) {
            (Some(open), _) => Ok(open),
            (None, Some(why)) => Err(why.clone()),
            (None, None) => unreachable!("a session stays open until the agent ends"),
        }
    }
}

impl Open {
    /// Tells a notification of this session.
    fn tell(&self, message: UntypedMessage) {
        let update = (message.method == "session/update")
            .then(|| serde_json::from_value(message.params.clone()).ok())
            .flatten();
        // It fails when nobody listens any more.
        let _ = self.events.send(match update {
            Some(update) => Event::Update(update),
            None => Event::Other(message),
        });
    }

    /// Tells of each question that the agent has withdrawn.
    fn tell_withdrawn(&mut self) {
        self.questions.retain(|question| {
            let Some(question) = question.upgrade() else {
                return false;
            };
            let is_withdrawn = question.is_withdrawn();
            if is_withdrawn {
                let _ = self.events.send(Event::Withdrawn(question.id.clone()));
            }
            !is_withdrawn
        });
    }
}
