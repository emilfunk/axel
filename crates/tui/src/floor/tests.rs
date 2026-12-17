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

/// A thread in `repo` (`owner/name`), with these agents on it.
fn thread(id: &str, repo: &str, agents: &[&str], state: StatusState) -> ThreadRow {
    ThreadRow {
        id: id.into(),
        title: format!("title of {id}"),
        state,
        agents: agents.iter().map(|a| (a.to_string(), None)).collect(),
        repo_keys: vec![format!("github.com/{repo}")],
        ..ThreadRow::default()
    }
}

fn store_event() -> FloorEvent {
    FloorEvent::Store(Box::new(DashboardData {
        threads: vec![
            thread("t-work", "Acme/API-Service", &["task-worker"], StatusState::Working),
            // The same shared agent, on another factory's repository.
            thread("t-other", "lgalabru/luthor", &["foreman", "task-worker"], StatusState::Working),
            ThreadRow { settled: true, ..thread("t-done", "acme/api-service", &["task-worker"], StatusState::Done) },
        ],
        agents: vec![
            agent("foreman", StatusState::Working, Some("t-other")),
            agent("task-worker", StatusState::Working, Some("t-work")),
        ],
        requests: vec![request("r1", "task-worker", "t-work"), request("r2", "task-worker", "t-other")],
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
fn threads_belong_to_the_factory_by_repository_not_by_agent() {
    let floor = loaded_floor();
    let requests: Vec<&str> = floor.requests().iter().map(|r| r.id.as_str()).collect();
    assert_eq!(requests, ["r1"], "the same worker's question on another repository is not this factory's");
    let work: Vec<&str> = floor.work().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(work, ["t-work"], "another repository and a settled thread are left out; case does not matter");
    let workers: Vec<(&str, &str)> = floor
        .workers()
        .iter()
        .map(|(w, p)| {
            let place = match p {
                Presence::NoAgent => "none",
                Presence::Elsewhere => "elsewhere",
                Presence::Here(_) => "here",
            };
            (w.name.as_str(), place)
        })
        .collect();
    assert_eq!(workers, [("foreman", "elsewhere"), ("researcher", "none"), ("task-worker", "here")]);
}

#[test]
fn quiet_threads_are_counted_not_listed() {
    let mut floor = loaded_floor();
    let threads = vec![
        thread("t-live", "acme/api-service", &[], StatusState::Blocked),
        thread("t-idle", "acme/api-service", &[], StatusState::Idle),
        thread("t-failed", "acme/api-service", &[], StatusState::Error),
    ];
    floor.apply(FloorEvent::Store(Box::new(DashboardData { threads, ..DashboardData::default() })));
    let work: Vec<&str> = floor.work().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(work, ["t-live"]);
    assert_eq!(floor.quiet(), 2);
}

#[test]
fn work_rows_are_capped_and_the_rest_counted() {
    let mut floor = loaded_floor();
    let many: Vec<ThreadRow> =
        (0..WORK_ROWS_MAX + 5).map(|i| thread(&format!("t{i}"), "acme/api-service", &[], StatusState::Working)).collect();
    floor.apply(FloorEvent::Store(Box::new(DashboardData { threads: many, ..DashboardData::default() })));
    assert_eq!(floor.work().len(), WORK_ROWS_MAX + 5);
    let work_rows = floor.rows().iter().filter(|r| matches!(r, Row::Work(_))).count();
    assert_eq!(work_rows, WORK_ROWS_MAX);
    assert!(screen(&floor, 0, 100, 60).contains("+5"), "the hidden ones are counted");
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
    assert_eq!(floor.selected(), Some(Row::Worker("foreman".into())));
    assert_eq!(floor.handle_key(key(KeyCode::Enter)), FloorAction::Nothing, "a worker busy elsewhere has no thread here");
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
    assert!(!first.contains("t-other"), "another repository's thread is not drawn: {first}");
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


#[test]
fn quiet_things_are_dim_and_live_things_are_not() {
    let floor = loaded_floor();
    let mut terminal = Terminal::new(TestBackend::new(110, 60)).unwrap();
    terminal.draw(|f| render(f, &floor, 0)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let find = |needle: &str| {
        (0..60u16).find_map(|y| {
            let row: String = (0..110u16).map(|x| buffer[(x, y)].symbol().to_string()).collect();
            row.find(needle).map(|byte| (row[..byte].chars().count() as u16, y))
        })
    };
    let dim_at = |(x, y): (u16, u16)| buffer[(x, y)].modifier.contains(ratatui::style::Modifier::DIM);
    let start = find("▶ start").expect("the blueprint is drawn");
    assert!(dim_at(start), "a blueprint with no run is dim");
    let elsewhere = find("foreman").expect("the foreman row");
    assert!(dim_at(elsewhere), "a worker busy elsewhere is dim");
    let working = find("task-worker").expect("the working worker");
    assert!(!dim_at(working), "a working worker is bright");
}


fn type_text(floor: &mut Floor, text: &str) {
    for c in text.chars() {
        floor.handle_key(key(KeyCode::Char(c)));
    }
}

#[test]
fn n_types_an_ask_and_enter_hands_it_over() {
    let mut floor = loaded_floor();
    assert_eq!(floor.handle_key(key(KeyCode::Char('n'))), FloorAction::Nothing);
    assert!(floor.ask.is_some());
    assert_eq!(floor.handle_key(key(KeyCode::Enter)), FloorAction::Nothing, "an empty ask is not sent");
    type_text(&mut floor, "add a quote cache");
    assert_eq!(floor.handle_key(key(KeyCode::Char('q'))), FloorAction::Nothing, "q types while asking; it does not quit");
    floor.handle_key(key(KeyCode::Backspace));
    let action = floor.handle_key(key(KeyCode::Enter));
    assert_eq!(action, FloorAction::Ask { repo: "acme/api-service".into(), text: "add a quote cache".into() });
    assert!(floor.ask.is_none(), "the draft closes once sent");
}

#[test]
fn esc_cancels_an_ask_and_tab_cycles_repositories() {
    let mut floor = loaded_floor();
    floor.handle_key(key(KeyCode::Char('n')));
    floor.handle_key(key(KeyCode::Tab));
    assert_eq!(floor.ask_repo().as_deref(), Some("acme/api-service"), "one repository: tab stays on it");
    type_text(&mut floor, "nope");
    floor.handle_key(key(KeyCode::Esc));
    assert!(floor.ask.is_none());
    assert_eq!(floor.handle_key(key(KeyCode::Char('q'))), FloorAction::Quit, "keys act on the floor again");
}

#[test]
fn starting_an_ask_focuses_its_thread() {
    let mut floor = loaded_floor();
    floor.apply(FloorEvent::Failed("old".into()));
    floor.started("t-new".into());
    assert_eq!(floor.focus.as_deref(), Some("t-new"));
    assert_eq!(floor.failure, None);
}

#[test]
fn a_failed_worker_on_this_factory_is_red_and_counted() {
    let mut floor = loaded_floor();
    floor.apply(FloorEvent::Store(Box::new(DashboardData {
        threads: vec![thread("t-work", "acme/api-service", &["task-worker"], StatusState::Error)],
        agents: vec![agent("task-worker", StatusState::Error, Some("t-work")), agent("foreman", StatusState::Error, Some("elsewhere"))],
        ..DashboardData::default()
    })));
    let failed: Vec<&str> = floor.failed().iter().map(|a| a.name.as_str()).collect();
    assert_eq!(failed, ["task-worker"], "a failure on another factory's thread is not this floor's");
    let text = screen(&floor, 0, 110, 40);
    assert!(text.contains("✗ 1 failed"), "{text}");
    let mut terminal = Terminal::new(TestBackend::new(110, 40)).unwrap();
    terminal.draw(|f| render(f, &floor, 0)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let (x, y) = (0..40u16)
        .find_map(|y| {
            let row: String = (0..110u16).map(|x| buffer[(x, y)].symbol().to_string()).collect();
            row.find("task-worker").map(|byte| (row[..byte].chars().count() as u16, y))
        })
        .unwrap();
    assert!(!buffer[(x, y)].modifier.contains(ratatui::style::Modifier::DIM), "a failed worker is not dimmed");
}
