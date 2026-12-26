//! What the core holds, and what each event changes in it.

use std::{collections::BTreeMap, sync::Arc};

use crux_core::render::render;

use crate::{
    index::{self, Project, ThreadId},
    list::{Block, List},
    request::{BringIntoSight, Effect, ReadIndex, ReadList},
    view::{ListView, Load, View},
};

/// What happens to the core.
#[derive(Debug)]
pub enum Event {
    /// The first event. A second one changes nothing.
    Start(Limits),
    /// What the page's address names: a thread, or none. The view follows it, once the index has arrived.
    Open(Option<ThreadId>),
    /// Comes of [`Core::resolve`](crux_core::Core::resolve), and cannot be made otherwise.
    Answered(Answer),
}

/// The answer to one of the core's requests.
#[derive(Debug)]
pub struct Answer(Answered);

#[derive(Debug)]
enum Answered {
    Index(Result<Vec<Project>, String>),
    List {
        thread: ThreadId,
        blocks: Result<Vec<Block>, String>,
    },
}

/// The size of the windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    bound: usize,
    margin: usize,
}

impl Limits {
    /// `bound` is the greatest length of a window at first, and `margin` the least number of blocks
    /// it keeps on each side of the selection. `None` unless a margin of at least 1 fits on both sides.
    pub fn new(bound: usize, margin: usize) -> Option<Limits> {
        (margin >= 1 && bound > margin.checked_mul(2)?).then_some(Limits { bound, margin })
    }

    pub fn bound(self) -> usize {
        self.bound
    }

    pub fn margin(self) -> usize {
        self.margin
    }
}

/// The core's rules, for [`crux_core::Core`] to run.
#[derive(Debug, Default)]
pub struct App;

/// What the core holds: nothing until [`Event::Start`].
#[derive(Debug, Default)]
pub struct Model(Option<State>);

#[derive(Debug)]
struct State {
    limits: Limits,
    index: Load<Arc<[Project]>>,
    /// The lists that were asked for.
    lists: BTreeMap<ThreadId, Asked>,
    /// The open thread. Its list is the one shown.
    open: Option<ThreadId>,
    /// The thread that was asked for and is not in the index. Then none is open.
    missing: Option<ThreadId>,
    /// The number of the latest request for data.
    asked: u64,
    /// The number of the latest request to bring a block into sight.
    brought: u64,
}

/// A list that was asked for.
#[derive(Debug)]
enum Asked {
    Waiting,
    Failed(String),
    Loaded(List),
}

type Command = crux_core::Command<Effect, Event>;

impl crux_core::App for App {
    type Event = Event;
    type Model = Model;
    type ViewModel = View;
    type Effect = Effect;

    fn update(&self, event: Event, model: &mut Model) -> Command {
        match (event, &mut model.0) {
            (Event::Start(limits), state @ None) => state.insert(State::new(limits)).read_index(),
            (Event::Open(named), Some(state)) => state.follow(named),
            (Event::Answered(Answer(answer)), Some(state)) => match answer {
                Answered::Index(projects) => state.index_answered(projects),
                Answered::List { thread, blocks } => state.list_answered(thread, blocks),
            },
            (Event::Start(_), Some(_)) | (_, None) => Command::done(),
        }
    }

    fn view(&self, model: &Model) -> View {
        model.0.as_ref().map(State::view).unwrap_or_default()
    }
}

impl State {
    fn new(limits: Limits) -> State {
        State {
            limits,
            index: Load::Waiting,
            lists: BTreeMap::new(),
            open: None,
            missing: None,
            asked: 0,
            brought: 0,
        }
    }

    fn read_index(&mut self) -> Command {
        self.asked += 1;
        Command::request_from_shell(ReadIndex { number: self.asked })
            .then_send(|projects| Event::Answered(Answer(Answered::Index(projects))))
    }

    fn index_answered(&mut self, projects: Result<Vec<Project>, String>) -> Command {
        self.index = match projects {
            Ok(mut projects) => {
                index::sort(&mut projects);
                Load::Loaded(projects.into())
            }
            Err(e) => Load::Failed(e),
        };
        render()
    }

    fn follow(&mut self, named: Option<ThreadId>) -> Command {
        let Load::Loaded(projects) = &self.index else {
            return Command::done();
        };
        match named {
            Some(thread) if index::holds(projects, &thread) => self.open(thread),
            missing if self.open.is_none() && self.missing == missing => Command::done(),
            missing => {
                self.open = None;
                self.missing = missing;
                render()
            }
        }
    }

    /// Opens `thread`, which the index holds.
    fn open(&mut self, thread: ThreadId) -> Command {
        self.missing = None;
        let was_open = self.open.replace(thread.clone()).as_ref() == Some(&thread);
        match self.lists.get(&thread) {
            None | Some(Asked::Failed(_)) => render().and(self.read_list(thread)),
            Some(_) if was_open => Command::done(),
            Some(Asked::Waiting) => render(),
            Some(Asked::Loaded(_)) => render().and(self.bring_into_sight()),
        }
    }

    fn read_list(&mut self, thread: ThreadId) -> Command {
        self.asked += 1;
        self.lists.insert(thread.clone(), Asked::Waiting);
        Command::request_from_shell(ReadList {
            number: self.asked,
            thread: thread.clone(),
        })
        .then_send(move |blocks| Event::Answered(Answer(Answered::List { thread, blocks })))
    }

    /// The answer is for the latest request for the list: no list is asked for while it is waiting,
    /// and Crux lets a request be answered once only.
    fn list_answered(&mut self, thread: ThreadId, blocks: Result<Vec<Block>, String>) -> Command {
        let is_shown = self.open.as_ref() == Some(&thread);
        let list = match blocks {
            Ok(blocks) => Asked::Loaded(List::new(blocks, self.limits)),
            Err(e) => Asked::Failed(e),
        };
        self.lists.insert(thread, list);
        if is_shown {
            render().and(self.bring_into_sight())
        } else {
            Command::done()
        }
    }

    /// Asks for the selection of the list shown, if it has one.
    fn bring_into_sight(&mut self) -> Command {
        let Some(Asked::Loaded(list)) = self.open.as_ref().and_then(|t| self.lists.get(t)) else {
            return Command::done();
        };
        let Some(block) = list.selected().cloned() else {
            return Command::done();
        };
        self.brought += 1;
        Command::notify_shell(BringIntoSight {
            number: self.brought,
            block,
        })
        .into()
    }

    fn view(&self) -> View {
        let list = |thread: &ThreadId| {
            Some(ListView {
                thread: thread.clone(),
                window: match self.lists.get(thread)? {
                    Asked::Waiting => Load::Waiting,
                    Asked::Failed(e) => Load::Failed(e.clone()),
                    Asked::Loaded(list) => Load::Loaded(list.view()),
                },
            })
        };
        View {
            index: self.index.clone(),
            open: self.open.clone(),
            missing: self.missing.clone(),
            list: self.open.as_ref().and_then(list),
        }
    }
}
