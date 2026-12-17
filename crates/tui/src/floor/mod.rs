//! The floor: a live view of one factory (RFD 0011, "The floor"). Pure state
//! fed by [`FloorEvent`]s from background producers and by keys; it answers
//! with [`FloorAction`]s. Drawing is in `view`, the loop in `run`.
//!
//! What it shows before the blueprint runner exists: what waits on the owner
//! (questions and permissions from the factory's workers), the threads its
//! workers are on, each worker's live state, and the blueprint. A worker is
//! the agent of its name (RFD 0011, D3).

pub mod blueprint;
pub mod producers;
mod run;
mod view;

use std::collections::BTreeSet;
use std::path::PathBuf;

use axel_factory::{EffectiveFactory, Loaded, Severity};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::model::{DashAgentRow, DashboardData, RequestRow, ThreadRow};

pub use run::{run, wait_for_focus};
pub use view::render;

/// What a producer tells the floor.
#[derive(Debug)]
pub enum FloorEvent {
    /// The factory tree was loaded again (it changed on disk).
    Factory(Box<Loaded>),
    /// A fresh read of the store.
    Store(Box<DashboardData>),
    /// A producer failed; the floor keeps its last good data and shows this.
    Failed(String),
}

/// What the floor asks its host to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FloorAction {
    Nothing,
    /// Show this thread in the conversation and composer panes.
    Focus(String),
    Quit,
}

/// A selectable row, in the order drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    Request(String),
    Work(String),
    Worker(String),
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
    selected: usize,
}

impl Floor {
    pub fn new(root: PathBuf, focus: Option<String>) -> Floor {
        Floor { root, factory: None, health: Health::default(), store: DashboardData::default(), focus, failure: None, selected: 0 }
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
            FloorEvent::Store(store) => {
                self.store = *store;
                self.failure = None;
            }
            FloorEvent::Failed(message) => self.failure = Some(message),
        }
        let rows = self.rows().len();
        self.selected = self.selected.min(rows.saturating_sub(1));
    }

    /// The factory's worker names; empty until a factory has loaded.
    fn worker_names(&self) -> BTreeSet<&str> {
        self.factory.iter().flat_map(|f| f.workers.iter().map(|w| w.name.as_str())).collect()
    }

    /// Questions and permissions waiting on the owner, from the factory's workers.
    pub fn requests(&self) -> Vec<&RequestRow> {
        let names = self.worker_names();
        self.store.requests.iter().filter(|r| names.contains(r.agent_name.as_str())).collect()
    }

    /// Open threads that one of the factory's workers is on.
    pub fn work(&self) -> Vec<&ThreadRow> {
        let names = self.worker_names();
        self.store.threads.iter().filter(|t| t.agents.iter().any(|(n, _)| names.contains(n.as_str()))).collect()
    }

    /// Each worker, in the factory's order, with its agent when one exists.
    pub fn workers(&self) -> Vec<(&axel_factory::Worker, Option<&DashAgentRow>)> {
        let Some(factory) = &self.factory else { return Vec::new() };
        factory.workers.iter().map(|w| (w, self.store.agents.iter().find(|a| a.name == w.name))).collect()
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<Row> = self.requests().iter().map(|r| Row::Request(r.id.clone())).collect();
        rows.extend(self.work().iter().map(|t| Row::Work(t.id.clone())));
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
            Row::Worker(name) => self.store.agents.iter().find(|a| &a.name == name)?.thread_id.clone(),
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> FloorAction {
        let rows = self.rows().len();
        match key.code {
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
