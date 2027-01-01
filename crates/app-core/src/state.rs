//! What the core holds, and what each event changes in it.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use crux_core::render::render;

use crate::{
    index::{self, Project, ThreadKey},
    list::{BlockId, BranchKey, Edge, List, Reading},
    request::{BringIntoSight, Effect, Part, ReadIndex, ReadList},
    view::{ListView, Load, Trouble, View},
};

/// What happens to the core.
#[derive(Debug)]
pub enum Event {
    /// The first event. A second one changes nothing.
    Start(Limits),
    /// What the page's address names: a thread, or none. The view follows it, once the index has arrived.
    Open(Option<ThreadKey>),
    /// The page's address names this thread, and the reader asks for this branch of it.
    Show(ThreadKey, BranchKey),
    /// The projects and threads that there are now, or why that is not known. Comes after the answer to
    /// the request for the index, as often as they change.
    Listed(Result<Vec<Project>, String>),
    /// The thread has changed: what was read of it may lack something.
    Changed(ThreadKey),
    /// The reader has come near to an edge of the window, at which this block stands.
    Reach(Edge, BlockId),
    /// The reader goes to the end of the open thread.
    ToEnd,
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
        thread: ThreadKey,
        part: Part,
        read: Result<Reading, String>,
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
    lists: BTreeMap<ThreadKey, Asked>,
    /// Those that are being read.
    reading: BTreeMap<ThreadKey, Reads>,
    /// Those that changed while they were read, and are to be read again.
    stale: BTreeSet<ThreadKey>,
    /// Those of which something else was read as more was asked for, and is to be read after it.
    earlier: BTreeSet<ThreadKey>,
    /// The branches that the reader asked for and that are still to be read.
    wanted: BTreeMap<ThreadKey, BranchKey>,
    /// What the page's address names.
    named: Option<ThreadKey>,
    /// The open thread. Its list is the one shown.
    open: Option<ThreadKey>,
    /// The thread that was asked for and is not in the index. Then none is open.
    missing: Option<ThreadKey>,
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
    Loaded(List, Trouble),
}

/// A reading that runs.
#[derive(Clone, Debug)]
struct Reads {
    part: Part,
    /// The branch that the reader asked for, if he did.
    branch: Option<BranchKey>,
    /// Whether the thread had changed since it was read last. Every part brings what it has gained too.
    has_news: bool,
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
            (Event::Show(thread, branch), Some(state)) => state.show(thread, branch),
            (Event::Listed(projects), Some(state)) => state.listed(projects),
            (Event::Changed(thread), Some(state)) => state.changed(thread),
            (Event::Reach(edge, at), Some(state)) => state.reach(edge, &at),
            (Event::ToEnd, Some(state)) => state.go_to_end(),
            (Event::Answered(Answer(answer)), Some(state)) => match answer {
                Answered::Index(projects) => state.index_answered(projects),
                Answered::List { thread, part, read } => state.list_answered(thread, part, read),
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
            reading: BTreeMap::new(),
            stale: BTreeSet::new(),
            earlier: BTreeSet::new(),
            wanted: BTreeMap::new(),
            named: None,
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
        self.set_index(projects);
        render()
    }

    fn set_index(&mut self, projects: Result<Vec<Project>, String>) {
        self.index = match projects {
            Ok(mut projects) => {
                index::sort(&mut projects);
                Load::Loaded(projects.into())
            }
            Err(e) => Load::Failed(e),
        };
    }

    /// The page follows its address anew: the thread that it names may have come or gone.
    fn listed(&mut self, projects: Result<Vec<Project>, String>) -> Command {
        let before = self.index.clone();
        self.set_index(projects);
        let is_followed = self.open.is_some() && self.open == self.named;
        let follows = match (&self.index, &self.open) {
            (Load::Loaded(projects), Some(open))
                if is_followed && index::find(projects, open).is_some() =>
            {
                Command::done()
            }
            _ => self.follow(self.named.clone()),
        };
        match before == self.index {
            true => follows,
            false => render().and(follows),
        }
    }

    fn follow(&mut self, named: Option<ThreadKey>) -> Command {
        self.named.clone_from(&named);
        let Load::Loaded(projects) = &self.index else {
            return Command::done();
        };
        match named {
            Some(thread) if index::find(projects, &thread).is_some() => self.open(thread),
            missing if self.open.is_none() && self.missing == missing => Command::done(),
            missing => {
                self.open = None;
                self.missing = missing;
                render()
            }
        }
    }

    /// Opens `thread` at `branch`.
    fn show(&mut self, thread: ThreadKey, branch: BranchKey) -> Command {
        self.wanted.insert(thread.clone(), branch);
        let opens = self.follow(Some(thread.clone()));
        // Otherwise it goes with the reading that the opening has asked for.
        match self.wanted.contains_key(&thread) && self.open.as_ref() == Some(&thread) {
            true => opens.and(self.changed(thread)),
            false => opens,
        }
    }

    /// Opens `thread`, which the index holds. To open one that could not be read asks for it again.
    fn open(&mut self, thread: ThreadKey) -> Command {
        self.missing = None;
        let was_open = self.open.replace(thread.clone()).as_ref() == Some(&thread);
        match self.lists.get_mut(&thread) {
            None | Some(Asked::Failed(_)) => {
                self.lists.insert(thread.clone(), Asked::Waiting);
                render().and(self.read(thread, Part::End))
            }
            Some(Asked::Loaded(_, trouble)) if was_open => match std::mem::take(trouble) {
                Trouble {
                    earlier: Some(_),
                    news,
                } => {
                    if news.is_some() {
                        // It comes too, and by itself if that fails.
                        self.stale.insert(thread.clone());
                    }
                    render().and(self.read(thread, Part::Earlier))
                }
                Trouble { news: Some(_), .. } => render().and(self.read(thread, Part::News)),
                _ => Command::done(),
            },
            Some(Asked::Waiting) if was_open => Command::done(),
            Some(Asked::Waiting) => render(),
            Some(Asked::Loaded(list, _)) => {
                // What it brings into sight is there.
                list.go_to_end();
                render().and(self.bring_into_sight())
            }
        }
    }

    /// Asks for a part of `thread`. One reading of it runs at a time: while another does, more of it waits
    /// for that one's end, and anything else comes with it.
    fn read(&mut self, thread: ThreadKey, part: Part) -> Command {
        if let Some(running) = self.reading.get(&thread) {
            if part == Part::Earlier && running.part != part {
                self.earlier.insert(thread);
            }
            return Command::done();
        }
        let reads = Reads {
            part,
            branch: self.wanted.remove(&thread),
            has_news: self.stale.remove(&thread) || part == Part::News,
        };
        self.reading.insert(thread.clone(), reads.clone());
        self.asked += 1;
        Command::request_from_shell(ReadList {
            number: self.asked,
            thread: thread.clone(),
            part,
            branch: reads.branch,
        })
        .then_send(move |read| Event::Answered(Answer(Answered::List { thread, part, read })))
    }

    fn changed(&mut self, thread: ThreadKey) -> Command {
        if self.reading.contains_key(&thread) {
            self.stale.insert(thread);
            return Command::done();
        }
        if self.open.as_ref() != Some(&thread) {
            // It is read when it is opened.
            self.lists.remove(&thread);
            return Command::done();
        }
        let part = match self.lists.get(&thread) {
            Some(Asked::Loaded(..)) => Part::News,
            _ => Part::End,
        };
        self.read(thread, part)
    }

    fn list_answered(
        &mut self,
        thread: ThreadKey,
        part: Part,
        read: Result<Reading, String>,
    ) -> Command {
        let reads = self.reading.remove(&thread);
        let had_news = reads.as_ref().is_some_and(|r| r.has_news);
        let branch = reads.and_then(|r| r.branch);
        let is_other_branch = branch.is_some() && read.is_ok();
        if read.is_err()
            && let Some(branch) = branch
        {
            self.wanted.entry(thread.clone()).or_insert(branch);
        }
        let is_shown = self.open.as_ref() == Some(&thread);
        let is_earlier = part == Part::Earlier;
        let asked = match (self.lists.remove(&thread), read) {
            (Some(Asked::Loaded(mut list, mut trouble)), Ok(read)) => {
                list.take(read, is_earlier);
                if is_other_branch {
                    list.go_to_end();
                }
                trouble.news = None;
                if is_earlier {
                    trouble.earlier = None;
                }
                Asked::Loaded(list, trouble)
            }
            (Some(Asked::Loaded(list, mut trouble)), Err(e)) => {
                match is_earlier {
                    true => trouble.earlier = Some(e),
                    false => trouble.news = Some(e),
                }
                if is_earlier && had_news {
                    self.stale.insert(thread.clone());
                }
                Asked::Loaded(list, trouble)
            }
            (_, Ok(read)) => Asked::Loaded(List::new(read, self.limits), Trouble::default()),
            (_, Err(e)) => Asked::Failed(e),
        };
        let is_loaded = matches!(asked, Asked::Loaded(..));
        self.lists.insert(thread.clone(), asked);
        let wants_earlier = self.earlier.remove(&thread) && is_shown && is_loaded;
        let again = if wants_earlier {
            self.read(thread, Part::Earlier)
        } else if self.stale.remove(&thread) {
            self.changed(thread)
        } else {
            Command::done()
        };
        match (is_shown, part) {
            (true, part) if part == Part::End || is_other_branch => {
                render().and(self.bring_into_sight()).and(again)
            }
            (true, _) => render().and(again),
            (false, _) => again,
        }
    }

    fn reach(&mut self, edge: Edge, at: &BlockId) -> Command {
        let Some((thread, list)) = self.shown() else {
            return Command::done();
        };
        let before = list.view();
        let needs_more = list.reach(edge, at);
        let moves = match list.view() == before {
            true => Command::done(),
            false => render(),
        };
        // What failed is asked for again by the reader, who sees that it did.
        let has_failed = matches!(
            self.lists.get(&thread),
            Some(Asked::Loaded(
                _,
                Trouble {
                    earlier: Some(_),
                    ..
                }
            ))
        );
        match needs_more && !has_failed {
            true => moves.and(self.read(thread, Part::Earlier)),
            false => moves,
        }
    }

    fn go_to_end(&mut self) -> Command {
        match self.shown() {
            Some((_, list)) => {
                list.go_to_end();
                render()
            }
            None => Command::done(),
        }
    }

    /// The open thread and its list, once that was read.
    fn shown(&mut self) -> Option<(ThreadKey, &mut List)> {
        let open = self.open.clone()?;
        match self.lists.get_mut(&open)? {
            Asked::Loaded(list, _) => Some((open, list)),
            _ => None,
        }
    }

    /// Asks for the selection of the list shown, if it has one.
    fn bring_into_sight(&mut self) -> Command {
        let Some((_, list)) = self.shown() else {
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
        let list = |thread: &ThreadKey| {
            let asked = self.lists.get(thread)?;
            let (is_working, others, trouble) = match asked {
                Asked::Loaded(list, trouble) => {
                    (list.is_working(), list.others().to_vec(), trouble.clone())
                }
                _ => (false, Vec::new(), Trouble::default()),
            };
            Some(ListView {
                thread: thread.clone(),
                is_working,
                others,
                trouble,
                window: match asked {
                    Asked::Waiting => Load::Waiting,
                    Asked::Failed(e) => Load::Failed(e.clone()),
                    Asked::Loaded(list, _) => Load::Loaded(list.view()),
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
