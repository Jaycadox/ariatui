//! The Current and History tabs, and the download details pane.

use chrono::{DateTime, Local};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    text::{Line, Span, Text},
    widgets::{Cell, Paragraph, Row, Wrap},
};

use super::split_details;
use crate::{
    api::DownloadItem,
    eta::{ALL, Forecast, Phase},
    tui::{
        app::App,
        keys::Tab,
        widgets::{
            BOLD, DIM, ERROR, batch_label, kv, or_dash, panel, render_table, status_style,
            status_word,
        },
    },
    units::{clock, format_bytes, format_bytes_per_sec, format_eta, format_percent},
};

pub fn current(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let items = app.current_items();
    let view = &app.current;
    let [bar, main] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    let total = app.snapshot.current_downloads.len();
    frame.render_widget(
        filter_bar(
            &view.search,
            view.filter.label(),
            view.sort.label(),
            items.len(),
            total,
        ),
        bar,
    );

    let rows = items
        .iter()
        .map(|item| {
            Row::new(vec![
                Cell::from(status_word(item)).style(status_style(item)),
                Cell::from(batch_label(item.batch)),
                Cell::from(item.name.clone()),
                Cell::from(format_percent(item.progress())),
                Cell::from(sizes(item)),
                Cell::from(format_bytes_per_sec(item.download_speed_bps)),
                Cell::from(format_eta(item.eta_seconds)),
                Cell::from(
                    item.connections
                        .map_or_else(|| "-".into(), |n| n.to_string()),
                ),
            ])
        })
        .collect();
    let (list, details_area) = split_details(main, app.show_details);
    render_table(
        frame,
        list,
        panel(format!(" Current ({}) ", items.len())).title_bottom(all_done(app)),
        &[
            "Status", "Batch", "Name", "Done", "Size", "Speed", "ETA", "Conn",
        ],
        &[
            Constraint::Length(8),
            Constraint::Length(5),
            Constraint::Fill(1),
            Constraint::Length(4),
            Constraint::Length(21),
            Constraint::Length(12),
            Constraint::Length(9),
            Constraint::Length(4),
        ],
        rows,
        Some(app.selected(Tab::Current)),
    );
    if let Some(area) = details_area {
        details(frame, area, app);
    }
}

/// When the last of everything will be done.
fn all_done(app: &App) -> Line<'static> {
    let forecasts = &app.snapshot.forecasts;
    let Some(all) = forecasts.get(ALL).filter(|_| forecasts.len() > 2) else {
        return Line::default();
    };
    let count = forecasts.len() - 1;
    let text = format!(
        " {count} done around {} ({}) ",
        clock(Local::now(), all.likely),
        format_eta(Some(all.likely))
    );
    Line::from(text).right_aligned()
}

pub fn history(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let items = app.history_items();
    let view = &app.history;
    let [bar, main] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    let total = app.snapshot.history_downloads.len();
    frame.render_widget(
        filter_bar(
            &view.search,
            view.filter.label(),
            view.sort.label(),
            items.len(),
            total,
        ),
        bar,
    );

    let rows = items
        .iter()
        .map(|item| {
            let (outcome, style) = match &item.error_message {
                Some(error) => (error.clone(), ERROR),
                None => (or_dash(item.primary_path.as_deref()), DIM),
            };
            Row::new(vec![
                Cell::from(status_word(item)).style(status_style(item)),
                Cell::from(item.name.clone()),
                Cell::from(format_bytes(item.total_bytes)),
                Cell::from(outcome).style(style),
            ])
        })
        .collect();
    let (list, details_area) = split_details(main, app.show_details);
    render_table(
        frame,
        list,
        panel(format!(" History ({}) ", items.len())),
        &["Status", "Name", "Size", "Saved to / error"],
        &[
            Constraint::Length(9),
            Constraint::Fill(2),
            Constraint::Length(10),
            Constraint::Fill(3),
        ],
        rows,
        Some(app.selected(Tab::History)),
    );
    if let Some(area) = details_area {
        details(frame, area, app);
    }
}

fn filter_bar(search: &str, filter: &str, sort: &str, shown: usize, total: usize) -> Line<'static> {
    let search = if search.is_empty() {
        "-".to_string()
    } else {
        format!("\"{search}\"")
    };
    Line::from(vec![
        Span::styled(" search ", DIM),
        Span::raw(search),
        Span::styled("  filter ", DIM),
        Span::raw(filter.to_string()),
        Span::styled("  sort ", DIM),
        Span::raw(sort.to_string()),
        Span::styled(format!("  {shown} of {total} shown"), DIM),
    ])
}

fn sizes(item: &DownloadItem) -> String {
    if item.total_bytes == 0 {
        return format_bytes(item.completed_bytes);
    }
    format!(
        "{} / {}",
        format_bytes(item.completed_bytes),
        format_bytes(item.total_bytes)
    )
}

const LABEL: usize = 13;

fn details(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let block = panel(" Details ");
    let Some(item) = app.selected_download() else {
        frame.render_widget(
            Paragraph::new(Span::styled("Nothing selected", DIM)).block(block),
            area,
        );
        return;
    };
    let now = Local::now();
    let forecast = app.snapshot.forecasts.get(&item.gid);
    let mut lines = vec![
        Line::from(Span::styled(item.name.clone(), BOLD)),
        kv(
            "Status",
            LABEL,
            Span::styled(status_word(item), status_style(item)),
        ),
        kv(
            "Progress",
            LABEL,
            format!("{} ({})", sizes(item), format_percent(item.progress())),
        ),
        kv(
            "Speed",
            LABEL,
            format!(
                "{} (now {})",
                format_bytes_per_sec(item.download_speed_bps),
                format_bytes_per_sec(item.realtime_download_speed_bps)
            ),
        ),
    ];
    if item.upload_speed_bps > 0 {
        lines.push(kv(
            "Upload",
            LABEL,
            format_bytes_per_sec(item.upload_speed_bps),
        ));
    }
    match forecast {
        Some(forecast) => lines.extend(forecast_lines(now, forecast, LABEL)),
        None => lines.push(kv("Time left", LABEL, format_eta(item.eta_seconds))),
    }
    lines.extend([
        kv("Batch", LABEL, batch_label(item.batch)),
        kv(
            "Queue",
            LABEL,
            if item.queue_held {
                "held until its batch's turn"
            } else {
                "-"
            },
        ),
        kv(
            "Connections",
            LABEL,
            item.connections
                .map_or_else(|| "-".into(), |n| n.to_string()),
        ),
        kv("GID", LABEL, item.gid.clone()),
        kv("Path", LABEL, or_dash(item.primary_path.as_deref())),
        kv("Source", LABEL, or_dash(item.source_uri.as_deref())),
    ]);
    if let Some(error) = &item.error_message {
        let code = item
            .error_code
            .as_deref()
            .map(|code| format!(" (code {code})"))
            .unwrap_or_default();
        lines.push(kv(
            "Error",
            LABEL,
            Span::styled(format!("{error}{code}"), ERROR),
        ));
    }
    if item.is_torrent() || item.info_hash.is_some() {
        lines.push(Line::default());
        lines.push(kv("Info hash", LABEL, or_dash(item.info_hash.as_deref())));
        lines.push(kv(
            "Seeders",
            LABEL,
            item.num_seeders
                .map_or_else(|| "-".into(), |n| n.to_string()),
        ));
        if item.is_metadata_only {
            lines.push(kv("Followed by", LABEL, item.followed_by.join(", ")));
        }
        if let Some(parent) = &item.belongs_to {
            lines.push(kv("Part of", LABEL, parent.clone()));
        }
    }
    if let Some(plan) = app.plan(&item.gid).filter(|plan| plan.phases.len() > 1) {
        const SHOWN: usize = 6;
        lines.push(Line::default());
        lines.push(Line::from(Span::styled("What to expect", BOLD)));
        lines.extend(
            plan.phases
                .iter()
                .take(SHOWN)
                .map(|phase| phase_line(now, phase)),
        );
        if plan.phase_count > SHOWN {
            lines.push(Line::from(Span::styled(
                format!("+{} more changes", plan.phase_count - SHOWN),
                DIM,
            )));
        }
    }
    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

/// A moment some seconds from now, with the day if it isn't today.
/// When it will be done and what that depends on.
pub(super) fn forecast_lines(
    now: DateTime<Local>,
    forecast: &Forecast,
    label: usize,
) -> Vec<Line<'static>> {
    let mut lines = vec![
        kv("Time left", label, format_eta(Some(forecast.likely))),
        kv(
            "Done around",
            label,
            format!(
                "{}, between {} and {}",
                clock(now, forecast.likely),
                clock(now, forecast.early),
                clock(now, forecast.late)
            ),
        ),
    ];
    if let Some(starts) = forecast.starts.filter(|starts| *starts > 5) {
        lines.push(kv("Starts around", label, clock(now, starts)));
    }
    lines.push(kv("Waits for", label, forecast.holds_back.reason()));
    lines
}

fn phase_line(now: DateTime<Local>, phase: &Phase) -> Line<'static> {
    let start = match phase.start {
        0 => "now".to_string(),
        seconds => clock(now, seconds),
    };
    let why = match (phase.end.as_str(), &phase.finished_peer) {
        ("done", _) => "until it's done".to_string(),
        ("peer", Some(name)) => format!("until {name} is done"),
        ("schedule", _) => "until the limit changes".to_string(),
        _ => "as the line usually goes".to_string(),
    };
    let speed = match phase.speed {
        0 => "waiting".to_string(),
        speed => format_bytes_per_sec(speed),
    };
    Line::from(vec![
        Span::styled(format!("{start:<10} "), DIM),
        Span::raw(format!("{speed:>12}  ")),
        Span::styled(why, DIM),
    ])
}
