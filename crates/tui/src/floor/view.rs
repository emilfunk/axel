//! Drawing the floor: a header, what waits on the owner, the work, the
//! workers with live spinners and spend sparks, then the blueprint.

use axel_i18n::t;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::blueprint::{self, bold, dim, fit, gate, good, worker};
use super::{Floor, Presence, Row};
use crate::model::{RequestKind, StatusState};
use crate::theme;

/// Braille spinner frames for a working agent.
const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// Spark cells per worker: the last ten minutes of the dashboard's series.
const SPARK_CELLS: usize = 10;
const SPARK_LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

pub fn render(frame: &mut Frame, floor: &Floor, tick: u64) {
    let area = frame.area();
    let [head, body, foot] = Layout::vertical([Constraint::Length(3), Constraint::Min(1), Constraint::Length(1)]).areas(area);
    frame.render_widget(Paragraph::new(header(floor)), head);
    let width = usize::from(body.width);
    let mut lines = Vec::new();
    rows(&mut lines, floor, tick, width);
    if let Some(factory) = &floor.factory
        && let Some(drawn) = &factory.blueprint
    {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(t!("BLUEPRINT").to_string(), bold())));
        lines.extend(blueprint::lines(factory, drawn, width, &[]));
    }
    frame.render_widget(Paragraph::new(lines), body);
    let keys = t!("↑↓ select · enter show in the conversation panes · q quit");
    frame.render_widget(Paragraph::new(Line::from(Span::styled(keys.to_string(), dim()))), foot);
}

fn header(floor: &Floor) -> Vec<Line<'static>> {
    let Some(factory) = &floor.factory else {
        let text = if floor.health.errors > 0 { t!("the factory has errors: run axel factory check") } else { t!("loading the factory…") };
        return vec![Line::from(vec![Span::styled("◆ ", gate()), Span::raw(text.to_string())])];
    };
    let health = &floor.health;
    let verdict = if health.errors > 0 {
        Span::styled(format!("✗ {}", t!("{n} errors: showing the last good version", n = health.errors)), theme::danger())
    } else if health.unsupported > 0 {
        Span::styled(format!("! {}", t!("{n} unsupported", n = health.unsupported)), gate())
    } else {
        Span::styled(format!("✓ {}", t!("ready")), good())
    };
    let mut title = vec![Span::styled("◆ ", good()), Span::styled(factory.name.clone(), bold())];
    if factory.handle != factory.name {
        title.push(Span::styled(format!("  @{}", factory.handle), dim()));
    }
    title.push(Span::raw("  "));
    title.push(verdict);
    let (workers, waiting, threads) = (factory.workers.len(), floor.requests().len(), floor.work().len());
    let counts = [
        if workers == 1 { t!("1 worker").to_string() } else { t!("{n} workers", n = workers).to_string() },
        t!("{n} waiting on you", n = waiting).to_string(),
        if threads == 1 { t!("1 thread").to_string() } else { t!("{n} threads", n = threads).to_string() },
    ];
    let mut second = vec![Span::styled(format!("  {}", counts.join(" · ")), dim())];
    if let Some(failure) = &floor.failure {
        second.push(Span::styled(format!("  {failure}"), theme::danger()));
    }
    vec![Line::from(title), Line::from(second)]
}

fn rows(lines: &mut Vec<Line<'static>>, floor: &Floor, tick: u64, width: usize) {
    let selected = floor.selected();
    let mark = |row: Row| if selected.as_ref() == Some(&row) { "▸ " } else { "  " };
    let style_of = |row: &Row| if selected.as_ref() == Some(row) { theme::selected() } else { Style::default() };
    let requests = floor.requests();
    lines.push(Line::from(Span::styled(format!("{}  {}", t!("NEEDS YOU"), requests.len()), bold())));
    if requests.is_empty() {
        lines.push(Line::from(Span::styled(format!("  {}", t!("nothing waits on you")), dim())));
    }
    for request in requests {
        let row = Row::Request(request.id.clone());
        let icon = match request.kind {
            RequestKind::Question => "?",
            RequestKind::Permission => "⏸",
        };
        let text = fit(&request.content, width.saturating_sub(request.agent_name.len() + 10));
        let spans = vec![Span::raw(mark(row.clone())), Span::styled(format!("{icon} "), gate()), Span::styled(format!("@{}  ", request.agent_name), worker()), Span::raw(text)];
        lines.push(Line::from(spans).style(style_of(&row)));
    }
    lines.push(Line::default());
    let work = floor.work();
    let mut heading = vec![Span::styled(format!("{}  {}", t!("WORK"), work.len()), bold())];
    let quiet = floor.quiet();
    if quiet > 0 {
        heading.push(Span::styled(format!("   {}", t!("{n} quiet", n = quiet)), dim()));
    }
    lines.push(Line::from(heading));
    let hidden = work.len().saturating_sub(super::WORK_ROWS_MAX);
    if work.is_empty() {
        lines.push(Line::from(Span::styled(format!("  {}", t!("nobody is working in this factory's repositories")), dim())));
    }
    for thread in work.into_iter().take(super::WORK_ROWS_MAX) {
        let row = Row::Work(thread.id.clone());
        let names: Vec<String> = thread.agents.iter().map(|(n, _)| n.clone()).collect();
        let spans = vec![
            Span::raw(mark(row.clone())),
            state_icon(thread.state, tick),
            Span::styled(fit(&thread.title, width.saturating_sub(30)), bold()),
            Span::styled(format!("  {}", names.join(", ")), worker()),
        ];
        lines.push(Line::from(spans).style(style_of(&row)));
    }
    if hidden > 0 {
        lines.push(Line::from(Span::styled(format!("  {}", t!("+{n} more", n = hidden)), dim())));
    }
    lines.push(Line::default());
    workers(lines, floor, tick, width, &mark, &style_of);
}

fn workers(
    lines: &mut Vec<Line<'static>>,
    floor: &Floor,
    tick: u64,
    width: usize,
    mark: &dyn Fn(Row) -> &'static str,
    style_of: &dyn Fn(&Row) -> Style,
) {
    lines.push(Line::from(Span::styled(t!("WORKERS").to_string(), bold())));
    let workers = floor.workers();
    let name_width = workers.iter().map(|(w, _)| w.name.chars().count()).max().unwrap_or(0);
    for (spec, agent) in workers {
        let row = Row::Worker(spec.name.clone());
        let star = if spec.role == axel_factory::WorkerRole::Foreman { "★ " } else { "  " };
        let mut spans = vec![Span::raw(mark(row.clone())), Span::styled(star, gate()), Span::styled(format!("{:<name_width$}  ", spec.name), worker())];
        match agent {
            Presence::NoAgent => spans.push(Span::styled(t!("no agent of this name yet").to_string(), dim())),
            Presence::Elsewhere => spans.push(Span::styled(format!("· {}", t!("elsewhere")), dim())),
            Presence::Here(agent) => {
                spans.push(state_icon(agent.state, tick));
                spans.push(Span::styled(format!("{:<8}", agent.state.as_str()), Style::default().fg(theme::state_color(agent.state))));
                let title = agent.thread_title.clone().unwrap_or_default();
                spans.push(Span::raw(fit(&title, width.saturating_sub(name_width + 34))));
                spans.push(Span::styled(format!("  {}", spark(&agent.spark)), Style::default().fg(theme::state_color(agent.state))));
            }
        }
        lines.push(Line::from(spans).style(style_of(&row)));
    }
}

/// A spinner while working, a mark otherwise.
fn state_icon(state: StatusState, tick: u64) -> Span<'static> {
    let color = Style::default().fg(theme::state_color(state));
    match state {
        StatusState::Working => Span::styled(format!("{} ", SPINNER[(tick % SPINNER.len() as u64) as usize]), color.add_modifier(Modifier::BOLD)),
        StatusState::Blocked => Span::styled("⏸ ", color),
        StatusState::Done => Span::styled("✓ ", color),
        StatusState::Error => Span::styled("✗ ", color),
        StatusState::Idle => Span::styled("· ", color),
    }
}

/// The last cells of a series as block characters, scaled to its peak.
pub(super) fn spark(series: &[u64]) -> String {
    let tail = &series[series.len().saturating_sub(SPARK_CELLS)..];
    let peak = tail.iter().copied().max().unwrap_or(0);
    if peak == 0 {
        return String::new();
    }
    tail.iter()
        .map(|&v| {
            let level = (v.saturating_mul(SPARK_LEVELS.len() as u64 - 1) / peak) as usize;
            SPARK_LEVELS[level]
        })
        .collect()
}
