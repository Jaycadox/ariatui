//! The Scheduler tab: manual limit, usual speed, and today's hourly plan.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span, Text},
    widgets::{Cell, Paragraph, Row},
};

use crate::{
    schedule::WEEKDAY_NAMES,
    state::SpeedMode,
    tui::{
        actions::mode_label,
        app::App,
        keys::Tab,
        plan::{self, Range},
        widgets::{ACCENT, BOLD, DIM, SELECTED, WARN, kv, panel, render_table},
    },
    units::format_limit,
};

const GRAPH_ROWS: u8 = 8;

pub fn draw(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let [summary, graph, ranges] = Layout::vertical([
        Constraint::Length(8),
        Constraint::Length(GRAPH_ROWS as u16 + 4),
        Constraint::Min(4),
    ])
    .areas(area);
    let scheduler = &app.snapshot.scheduler;
    let selected = app.selected(Tab::Scheduler);
    let row = |index: usize, label: &str, value: String| {
        let line = kv(label, 22, value);
        if index == selected {
            line.style(SELECTED)
        } else {
            line
        }
    };
    let plan = if scheduler.per_day {
        let day = WEEKDAY_NAMES[usize::from(scheduler.current_weekday).min(6)];
        format!("{day}'s plan (each day has its own; edit other days in the web UI or CLI)")
    } else {
        "every day".to_string()
    };
    let plan = match &scheduler.source {
        Some(source) => match &source.error {
            Some(error) => format!("in sync with {} ({error}) · {plan}", source.name),
            None => format!("in sync with {} · {plan}", source.name),
        },
        None => plan,
    };
    let mode_style = if scheduler.mode == SpeedMode::Scheduled {
        Style::new().fg(ACCENT)
    } else {
        BOLD
    };
    let lines = vec![
        kv(
            "Mode",
            22,
            Span::styled(mode_label(scheduler.mode), mode_style),
        ),
        kv("Plan", 22, plan),
        row(0, "Manual limit", format_limit(scheduler.manual_limit_bps)),
        row(
            1,
            "Usual internet speed",
            format_limit(scheduler.usual_internet_speed_bps),
        ),
        kv(
            "In force now",
            22,
            Span::styled(format_limit(scheduler.effective_limit_bps), BOLD),
        ),
        kv("Next change", 22, scheduler.next_change_at_local.clone()),
    ];
    frame.render_widget(
        Paragraph::new(Text::from(lines)).block(panel(" Speed limit ")),
        summary,
    );

    let selected_range = app.selected_range();
    frame.render_widget(
        Paragraph::new(graph_text(
            &scheduler.today_limits_bps,
            usize::from(scheduler.current_hour),
            selected_range,
        ))
        .block(panel(" Today ")),
        graph,
    );

    let rows = app
        .schedule_ranges()
        .iter()
        .map(|range| {
            Row::new(vec![
                Cell::from(format!("{:02}:00", range.start)),
                Cell::from(format!("{:02}:00", range.end)),
                Cell::from(format_limit(range.limit)),
            ])
        })
        .collect();
    render_table(
        frame,
        ranges,
        panel(" Ranges "),
        &["From", "Until", "Limit"],
        &[
            Constraint::Length(8),
            Constraint::Length(8),
            Constraint::Fill(1),
        ],
        rows,
        selected.checked_sub(2),
    );
}

/// Bars per hour; taller is faster, unlimited reaches the top. Limits are
/// ranked rather than scaled so a few slow hours stay visible.
fn graph_text(limits: &[Option<u64>], now: usize, selected: Option<Range>) -> Text<'static> {
    let hours = plan::hours(limits);
    let mut finite: Vec<u64> = hours.iter().flatten().copied().collect();
    finite.sort_unstable();
    finite.dedup();
    let height = |limit: Option<u64>| -> u8 {
        match limit {
            None => GRAPH_ROWS,
            Some(value) => {
                let rank = finite.iter().position(|v| *v == value).unwrap_or(0) + 1;
                let max = usize::from(GRAPH_ROWS - 1);
                (rank * max).div_ceil(finite.len()).clamp(1, max) as u8
            }
        }
    };
    let mut lines: Vec<Line> = (1..=GRAPH_ROWS)
        .rev()
        .map(|row| {
            let mut spans = vec![Span::styled(
                if row == GRAPH_ROWS { " ∞ " } else { "   " },
                DIM,
            )];
            spans.extend(hours.iter().enumerate().map(|(hour, limit)| {
                let filled = height(*limit) >= row;
                let in_range = selected.is_some_and(|range| range.contains(hour));
                let color = match (filled, in_range) {
                    (true, true) => Color::Yellow,
                    (true, false) => ACCENT,
                    (false, _) => Color::Reset,
                };
                Span::styled(if filled { "██ " } else { "   " }, Style::new().fg(color))
            }));
            Line::from(spans)
        })
        .collect();
    let mut axis = vec![Span::raw("   ")];
    axis.extend((0..24).map(|hour| {
        let style = if hour == now {
            WARN.add_modifier(ratatui::style::Modifier::BOLD)
        } else {
            DIM
        };
        Span::styled(format!("{hour:02} "), style)
    }));
    lines.push(Line::from(axis));
    Text::from(lines)
}
