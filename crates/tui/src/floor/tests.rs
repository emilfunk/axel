//! The floor fed scripted events, with no store, no files changing and no
//! terminal: what it shows and what keys make it do.

use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;

use super::*;
use crate::model::{DashAgentRow, DashboardData, RequestKind, RequestRow, StatusState, ThreadRow};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../factory/tests/fixtures/warp").join(name)
}

/// Warp's default factory: workers `foreman`, `researcher` and `task-worker`.
fn factory_event() -> FloorEvent {
    FloorEvent::Factory(Box::new(axel_factory::load(&fixture("warp-default-blueprint"))))
}

fn agent(name: &str, state: StatusState, thread: Option<&str>) -> DashAgentRow {
    DashAgentRow {
        name: name.into(),
        state,
        thread_id: thread.map(String::from),
        thread_title: thread.map(|t| format!("title of {t}")),
        spark: vec![0, 1, 4, 2],
        ..DashAgentRow::default()
    }
}

fn request(id: &str, from: &str, thread: &str) -> RequestRow {
    RequestRow {
        id: id.into(),
        from_pubkey: String::new(),
        agent_name: from.into(),
        kind: RequestKind::Question,
        content: "keep the old flag?".into(),
        thread_id: Some(thread.into()),
        session_id: None,
        thread_title: None,
        created_at: 0,
    }
}

fn thread(id: &str, agents: &[&str], state: StatusState) -> ThreadRow {
    ThreadRow {
        id: id.into(),
        title: format!("title of {id}"),
        state,
        agents: agents.iter().map(|a| (a.to_string(), None)).collect(),
        ..ThreadRow::default()
    }
}

fn store_event() -> FloorEvent {
    FloorEvent::Store(Box::new(DashboardData {
        threads: vec![thread("t-work", &["task-worker"], StatusState::Working), thread("t-other", &["stranger"], StatusState::Idle)],
        agents: vec![agent("foreman", StatusState::Idle, Some("t-work")), agent("task-worker", StatusState::Working, Some("t-work"))],
        requests: vec![request("r1", "task-worker", "t-work"), request("r2", "stranger", "t-other")],
        ..DashboardData::default()
    }))
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn loaded_floor() -> Floor {
    let mut floor = Floor::new(PathBuf::from("/f"), None);
    floor.apply(factory_event());
    floor.apply(store_event());
    floor
}

#[test]
fn only_the_factory_s_workers_count() {
    let floor = loaded_floor();
    let requests: Vec<&str> = floor.requests().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(requests, ["r1"], "a stranger's question is not the factory's");
    let work: Vec<&str> = floor.work().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(work, ["t-work"]);
    let workers: Vec<(&str, bool)> = floor.workers().iter().map(|(w, a)| (w.name.as_str(), a.is_some())).collect();
    assert_eq!(workers, [("foreman", true), ("researcher", false), ("task-worker", true)]);
}

#[test]
fn rows_run_requests_then_work_then_workers() {
    let floor = loaded_floor();
    assert_eq!(
        floor.rows(),
        vec![
            Row::Request("r1".into()),
            Row::Work("t-work".into()),
            Row::Worker("foreman".into()),
            Row::Worker("researcher".into()),
            Row::Worker("task-worker".into()),
        ]
    );
}

#[test]
fn enter_focuses_the_selected_row_s_thread() {
    let mut floor = loaded_floor();
    assert_eq!(floor.handle_key(key(KeyCode::Enter)), FloorAction::Focus("t-work".into()), "the question's thread");
    floor.handle_key(key(KeyCode::Down));
    floor.handle_key(key(KeyCode::Down));
    floor.handle_key(key(KeyCode::Down));
    assert_eq!(floor.selected(), Some(Row::Worker("researcher".into())));
    assert_eq!(floor.handle_key(key(KeyCode::Enter)), FloorAction::Nothing, "a worker with no agent has no thread");
    assert_eq!(floor.focus.as_deref(), Some("t-work"), "the focus stays");
}

#[test]
fn selection_stays_within_the_rows() {
    let mut floor = loaded_floor();
    for _ in 0..20 {
        floor.handle_key(key(KeyCode::Down));
    }
    assert_eq!(floor.selected(), Some(Row::Worker("task-worker".into())));
    for _ in 0..20 {
        floor.handle_key(key(KeyCode::Up));
    }
    assert_eq!(floor.selected(), Some(Row::Request("r1".into())));
    floor.apply(FloorEvent::Store(Box::default()));
    assert!(floor.selected().is_some_and(|r| matches!(r, Row::Worker(_))), "rows shrank; selection follows");
}

#[test]
fn a_broken_edit_keeps_the_last_good_factory() {
    let mut floor = loaded_floor();
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("factory.yaml"), "schemaVersion: \"0.2.0\"\nname: [").unwrap();
    floor.apply(FloorEvent::Factory(Box::new(axel_factory::load(directory.path()))));
    assert!(floor.health.errors > 0);
    assert_eq!(floor.factory.as_ref().unwrap().name, "warp-default-blueprint");
}

#[test]
fn a_failure_shows_until_the_next_good_read() {
    let mut floor = loaded_floor();
    floor.apply(FloorEvent::Failed("database is locked".into()));
    assert_eq!(floor.failure.as_deref(), Some("database is locked"));
    floor.apply(store_event());
    assert_eq!(floor.failure, None);
}

#[test]
fn q_esc_and_ctrl_c_quit() {
    for event in [key(KeyCode::Char('q')), key(KeyCode::Esc), KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)] {
        assert_eq!(loaded_floor().handle_key(event), FloorAction::Quit);
    }
}

fn screen(floor: &Floor, tick: u64, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| render(f, floor, tick)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    (0..height).map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_string()).collect::<String>() + "\n").collect()
}

#[test]
fn the_screen_shows_the_sections_and_a_spinning_worker() {
    let floor = loaded_floor();
    let first = screen(&floor, 0, 110, 60);
    assert!(first.contains("◆ warp-default-blueprint"), "{first}");
    assert!(first.contains("@task-worker"), "{first}");
    assert!(first.contains("★ foreman"), "{first}");
    assert!(first.contains("▶ start"), "the blueprint is drawn: {first}");
    let later = screen(&floor, 1, 110, 60);
    assert_ne!(first, later, "a working agent's spinner moves with the tick");
}

#[test]
fn spark_scales_to_the_peak() {
    assert_eq!(view_spark(&[0, 0]), "");
    assert_eq!(view_spark(&[0, 7]), "▁█");
    assert_eq!(view_spark(&(0..20).collect::<Vec<u64>>()).chars().count(), 10, "the last ten cells");
}

fn view_spark(series: &[u64]) -> String {
    super::view::spark(series)
}

