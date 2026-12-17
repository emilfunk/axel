//! The floor: a live view of one factory (RFD 0011, "The floor"). Pure state
//! fed by [`FloorEvent`]s from background producers and by keys; it answers
//! with [`FloorAction`]s. Drawing is in `view`, the loop in `run`.
//!
//! What it shows before the blueprint runner exists: the open threads that
//! work in the factory's repositories, what waits on the owner in them, each
//! worker's live state, and the blueprint. A worker is the agent of its name
//! (RFD 0011, D3); since agents are shared across factories, a thread belongs
//! to the factory by its repositories, never by who is on it.

pub mod blueprint;
pub mod producers;
mod run;
mod view;

use std::collections::BTreeSet;
use std::path::PathBuf;

use axel_factory::{EffectiveFactory, Loaded, Severity};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::model::{DashAgentRow, DashboardData, RequestRow, ThreadRow};

/// Work rows drawn, so the workers and the blueprint stay on screen; the rest
/// is counted ("+N more").
pub const WORK_ROWS_MAX: usize = 12;

/// How long a thread that went quiet stays listed: a day, so an ask that
/// finished while the owner was away is still there when they come back.
pub const RECENT_SECS: i64 = 24 * 60 * 60;

pub use run::{FloorHost, run, wait_for_focus};
pub use view::render;

/// What a producer tells the floor.
#[derive(Debug)]
pub enum FloorEvent {
    /// The factory tree was loaded again (it changed on disk).
    Factory(Box<Loaded>),
    /// A fresh read of the store, and when it was read (Unix seconds).
    Store { data: Box<DashboardData>, now: i64 },
    /// A producer failed; the floor keeps its last good data and shows this.
    Failed(String),
}

/// What the floor asks its host to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FloorAction {
    Nothing,
    /// Show this thread in the conversation and composer panes.
    Focus(String),
    /// Start a new ask: a thread in `repo` (`owner/name`) handed to the
    /// factory's foreman.
    Ask { repo: String, text: String },
    Quit,
}

/// A new ask being typed (`n`): its text and which repository it is for.
#[derive(Debug, Default)]
pub struct AskDraft {
    pub input: crate::input::TextInput,
    /// Index into the factory's repositories.
    pub repo: usize,
}

/// A selectable row, in the order drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Request(String),
    Work(String),
    Worker(String),
}

/// The stage a handoff names: the word after the first `stage:` (any case).
fn stage_named(prompt: &str) -> Option<String> {
    let lower = prompt.to_ascii_lowercase();
    let at = lower.find("stage:")? + "stage:".len();
    let name: String = prompt[at..].trim_start().chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
    (!name.is_empty()).then_some(name)
}

/// Whether a thread has something happening: an agent working, or one
/// blocked on the owner. Idle, done and failed sessions are quiet.
pub(super) fn is_active(state: crate::model::StatusState) -> bool {
    use crate::model::StatusState;
    match state {
        StatusState::Working | StatusState::Blocked => true,
        StatusState::Idle | StatusState::Done | StatusState::Error => false,
    }
}

impl Floor {
    /// Where each stage stands, as far as the workers tell: a worker on this
    /// factory's work whose last prompt starts a stage (`stage: <name>`, the
    /// line a foreman opens each handoff with) marks that stage by its state.
    /// When two workers name one stage, running beats waiting beats failed
    /// beats done.
    pub fn stage_marks(&self) -> Vec<(axel_factory::StageId, blueprint::StageMark, String)> {
        use blueprint::StageMark;
        use crate::model::StatusState;
        let Some(drawn) = self.factory.as_ref().and_then(|f| f.blueprint.as_ref()) else { return Vec::new() };
        let rank = |mark: StageMark| match mark {
            StageMark::Running => 3,
            StageMark::Waiting => 2,
            StageMark::Failed => 1,
            StageMark::Done => 0,
        };
        let mut marks: Vec<(axel_factory::StageId, StageMark, String)> = Vec::new();
        for (worker, presence) in self.workers() {
            let Presence::Here(agent) = presence else { continue };
            let Some(name) = agent.last_prompt.as_deref().and_then(stage_named) else { continue };
            let Some(stage) = drawn.stage_id(&name) else { continue };
            let mark = match agent.state {
                StatusState::Working => StageMark::Running,
                StatusState::Blocked => StageMark::Waiting,
                StatusState::Error => StageMark::Failed,
                StatusState::Done | StatusState::Idle => StageMark::Done,
            };
            match marks.iter_mut().find(|(s, _, _)| *s == stage) {
                Some(existing) if rank(mark) > rank(existing.1) => *existing = (stage, mark, worker.name.clone()),
                Some(_) => {}
                None => marks.push((stage, mark, worker.name.clone())),
            }
        }
        marks
    }

    /// Workers whose latest session, on one of this factory's threads,
    /// failed: work is stuck until the owner looks.
    pub fn failed(&self) -> Vec<&DashAgentRow> {
        self.workers()
            .into_iter()
            .filter_map(|(_, presence)| match presence {
                Presence::Here(agent) if agent.state == crate::model::StatusState::Error => Some(agent),
                _ => None,
            })
            .collect()
    }
}

/// Where a worker's agent is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence<'a> {
    /// No agent has the worker's name yet.
    NoAgent,
    /// Its latest session is on a thread of another factory, or of none.
    Elsewhere,
    /// Its latest session is on one of this factory's threads.
    Here(&'a DashAgentRow),
}

/// The diagnostics of the last load, counted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Health {
    pub errors: usize,
    pub unsupported: usize,
    pub notes: usize,
}

#[derive(Debug)]
pub struct Floor {
    pub root: PathBuf,
    /// The last factory that loaded without error; kept while an edit breaks it.
    pub factory: Option<EffectiveFactory>,
    pub health: Health,
    pub store: DashboardData,
    /// The thread the conversation panes show.
    pub focus: Option<String>,
    pub failure: Option<String>,
    /// `Some` while the owner types a new ask.
    pub ask: Option<AskDraft>,
    /// Why the last ask could not start. Stays until the owner sends another
    /// ask or closes the box, so a failed ask is never lost silently.
    pub ask_error: Option<String>,
    /// When the store was last read (Unix seconds), to tell recent asks from old threads.
    pub now: i64,
    selected: usize,
}

impl Floor {
    pub fn new(root: PathBuf, focus: Option<String>) -> Floor {
        Floor { root, factory: None, health: Health::default(), store: DashboardData::default(), focus, failure: None, ask: None, ask_error: None, now: 0, selected: 0 }
    }

    pub fn apply(&mut self, event: FloorEvent) {
        match event {
            FloorEvent::Factory(loaded) => {
                let count = |s: Severity| loaded.diagnostics.iter().filter(|d| d.severity == s).count();
                self.health = Health { errors: count(Severity::Error), unsupported: count(Severity::Unsupported), notes: count(Severity::Note) };
                if let Some(factory) = loaded.factory {
                    self.factory = Some(factory);
                }
                self.failure = None;
            }
            FloorEvent::Store { data, now } => {
                self.store = *data;
                self.now = now;
                self.failure = None;
            }
            FloorEvent::Failed(message) => self.failure = Some(message),
        }
        let rows = self.rows().len();
        self.selected = self.selected.min(rows.saturating_sub(1));
    }

    /// The factory's repositories as the suffix of a repository key
    /// (`host/owner/name`): `/owner/name`, lower case.
    fn repo_suffixes(&self) -> Vec<String> {
        let Some(factory) = &self.factory else { return Vec::new() };
        factory.repositories.iter().map(|r| format!("/{}/{}", r.owner, r.name).to_ascii_lowercase()).collect()
    }

    /// Every thread, open or settled, that works in one of the factory's repositories.
    fn factory_threads(&self) -> BTreeSet<&str> {
        let suffixes = self.repo_suffixes();
        let ours = |t: &&ThreadRow| t.repo_keys.iter().any(|k| suffixes.iter().any(|s| k.to_ascii_lowercase().ends_with(s.as_str())));
        self.store.threads.iter().filter(ours).map(|t| t.id.as_str()).collect()
    }

    /// Questions and permissions waiting on the owner in the factory's threads.
    pub fn requests(&self) -> Vec<&RequestRow> {
        let threads = self.factory_threads();
        self.store.requests.iter().filter(|r| r.thread_id.as_deref().is_some_and(|t| threads.contains(t))).collect()
    }

    /// The factory's open threads worth a look: those where something is
    /// happening (an agent working, or blocked on the owner), then those that
    /// went quiet within `RECENT_SECS`, newest first (a finished ask waits
    /// for the owner to read it).
    pub fn work(&self) -> Vec<&ThreadRow> {
        let open = self.open_threads();
        let mut active: Vec<&ThreadRow> = open.iter().copied().filter(|t| is_active(t.state)).collect();
        let mut recent: Vec<&ThreadRow> = open.into_iter().filter(|t| !is_active(t.state) && self.is_recent(t)).collect();
        recent.sort_by_key(|t| std::cmp::Reverse(t.updated_at));
        active.extend(recent);
        active
    }

    /// The factory's other open threads: quiet, and not touched lately.
    pub fn quiet(&self) -> usize {
        self.open_threads().into_iter().filter(|t| !is_active(t.state) && !self.is_recent(t)).count()
    }

    fn is_recent(&self, thread: &ThreadRow) -> bool {
        self.now.saturating_sub(thread.updated_at) <= RECENT_SECS
    }

    fn open_threads(&self) -> Vec<&ThreadRow> {
        let threads = self.factory_threads();
        self.store.threads.iter().filter(|t| !t.settled && threads.contains(t.id.as_str())).collect()
    }

    /// Each worker, in the factory's order, with where its agent is.
    pub fn workers(&self) -> Vec<(&axel_factory::Worker, Presence<'_>)> {
        let Some(factory) = &self.factory else { return Vec::new() };
        let threads = self.factory_threads();
        let presence = |name: &str| match self.store.agents.iter().find(|a| a.name == name) {
            None => Presence::NoAgent,
            Some(agent) if agent.thread_id.as_deref().is_some_and(|t| threads.contains(t)) => Presence::Here(agent),
            Some(_) => Presence::Elsewhere,
        };
        factory.workers.iter().map(|w| (w, presence(&w.name))).collect()
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = self.requests().iter().map(|r| Row::Request(r.id.clone())).collect();
        rows.extend(self.work().iter().take(WORK_ROWS_MAX).map(|t| Row::Work(t.id.clone())));
        rows.extend(self.workers().iter().map(|(w, _)| Row::Worker(w.name.clone())));
        rows
    }

    pub fn selected(&self) -> Option<Row> {
        self.rows().into_iter().nth(self.selected)
    }

    /// The thread a row stands for, if it has one.
    pub fn thread_of(&self, row: &Row) -> Option<String> {
        match row {
            Row::Request(id) => self.store.requests.iter().find(|r| &r.id == id)?.thread_id.clone(),
            Row::Work(id) => Some(id.clone()),
            Row::Worker(name) => match self.workers().into_iter().find(|(w, _)| &w.name == name)?.1 {
                Presence::Here(agent) => agent.thread_id.clone(),
                Presence::NoAgent | Presence::Elsewhere => None,
            },
        }
    }

    /// The repository (`owner/name`) the ask being typed is for.
    pub fn ask_repo(&self) -> Option<String> {
        let draft = self.ask.as_ref()?;
        let repository = self.factory.as_ref()?.repositories.get(draft.repo)?;
        Some(repository.key())
    }

    /// The host started the ask on `thread`: show it beside the floor.
    pub fn started(&mut self, thread: String) {
        self.focus = Some(thread);
        self.ask_error = None;
    }

    /// The host could not start the ask: open the box again with its text,
    /// and say why, so nothing typed is lost.
    pub fn ask_failed(&mut self, repo: &str, text: &str, error: String) {
        let index = self.factory.as_ref().and_then(|f| f.repositories.iter().position(|r| r.key() == repo)).unwrap_or(0);
        self.ask = Some(AskDraft { input: crate::input::TextInput::with_text(text), repo: index });
        self.ask_error = Some(error);
    }

    fn handle_ask_key(&mut self, key: KeyEvent) -> FloorAction {
        let repositories = self.factory.as_ref().map_or(0, |f| f.repositories.len());
        let Some(draft) = self.ask.as_mut() else { return FloorAction::Nothing };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => {
                self.ask = None;
                self.ask_error = None;
            }
            KeyCode::Char('c') if ctrl => {
                self.ask = None;
                self.ask_error = None;
            }
            KeyCode::Tab if repositories > 0 => draft.repo = (draft.repo + 1) % repositories,
            KeyCode::Enter if !draft.input.text().trim().is_empty() => {
                let text = draft.input.text().trim().to_string();
                let Some(repo) = self.ask_repo() else { return FloorAction::Nothing };
                self.ask = None;
                return FloorAction::Ask { repo, text };
            }
            KeyCode::Backspace => draft.input.backspace(),
            KeyCode::Left => draft.input.left(),
            KeyCode::Right => draft.input.right(),
            KeyCode::Char(c) if !ctrl => draft.input.insert_char(c),
            _ => {}
        }
        FloorAction::Nothing
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> FloorAction {
        if self.ask.is_some() {
            return self.handle_ask_key(key);
        }
        let rows = self.rows().len();
        match key.code {
            KeyCode::Char('n') => {
                // An ask needs a repository to work in.
                if self.factory.as_ref().is_some_and(|f| !f.repositories.is_empty()) {
                    self.ask = Some(AskDraft::default());
                }
                FloorAction::Nothing
            }
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => FloorAction::Quit,
            KeyCode::Char('q') | KeyCode::Esc => FloorAction::Quit,
            KeyCode::Down | KeyCode::Char('j') => {
                self.selected = (self.selected + 1).min(rows.saturating_sub(1));
                FloorAction::Nothing
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.selected = self.selected.saturating_sub(1);
                FloorAction::Nothing
            }
            KeyCode::Enter => {
                let Some(thread) = self.selected().and_then(|row| self.thread_of(&row)) else { return FloorAction::Nothing };
                self.focus = Some(thread.clone());
                FloorAction::Focus(thread)
            }
            _ => FloorAction::Nothing,
        }
    }
}

#[cfg(test)]
mod tests;
