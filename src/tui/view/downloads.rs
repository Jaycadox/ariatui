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
    api::{DownloadItem, Snapshot},
    eta::{ProjectionPhaseEnd, ScheduledEtaPhase, project_scheduled_eta},
    tui::{
        app::App,
        keys::Tab,
        widgets::{
            BOLD, DIM, ERROR, batch_label, kv, or_dash, panel, render_table, status_style,
            status_word,
        },
    },
    units::{format_bytes, format_bytes_per_sec, format_eta, format_percent},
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

    let now = Local::now();
    let rows = items
        .iter()
        .map(|item| {
            let eta = project_scheduled_eta(now, &app.snapshot, item)
                .map(|projection| projection.eta_seconds)
                .or(item.eta_seconds);
            Row::new(vec![
                Cell::from(status_word(item)).style(status_style(item)),
                Cell::from(batch_label(item.batch)),
                Cell::from(item.name.clone()),
                Cell::from(format_percent(item.progress())),
                Cell::from(sizes(item)),
                Cell::from(format_bytes_per_sec(item.download_speed_bps)),
                Cell::from(format_eta(eta)),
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
        panel(format!(" Current ({}) ", items.len())),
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
        details(frame, area, app.selected_download(), &app.snapshot);
    }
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
        details(frame, area, app.selected_download(), &app.snapshot);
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

fn details(frame: &mut Frame<'_>, area: Rect, item: Option<&DownloadItem>, snapshot: &Snapshot) {
    let block = panel(" Details ");
    let Some(item) = item else {
        frame.render_widget(
            Paragraph::new(Span::styled("Nothing selected", DIM)).block(block),
            area,
        );
        return;
    };
    let now = Local::now();
    let projection = project_scheduled_eta(now, snapshot, item);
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
    lines.push(kv("ETA", LABEL, format_eta(item.eta_seconds)));
    if let Some(projection) = &projection {
        lines.push(kv(
            "Scheduled ETA",
            LABEL,
            format_eta(Some(projection.eta_seconds)),
        ));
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
    if let Some(projection) = projection.filter(|p| !p.phases.is_empty()) {
        const SHOWN: usize = 4;
        lines.push(Line::default());
        lines.push(Line::from(Span::styled("Bandwidth phases", BOLD)));
        for phase in projection.phases.iter().take(SHOWN) {
            lines.push(Line::from(vec![
                Span::styled(format!("{:<13} ", phase_range(now, phase)), DIM),
                Span::raw(format!(
                    "{:>12}  ",
                    format_bytes_per_sec(phase.projected_item_speed_bps)
                )),
                Span::styled(phase_summary(phase), DIM),
            ]));
        }
        if projection.phase_count > SHOWN {
            lines.push(Line::from(Span::styled(
                format!("+{} more phases", projection.phase_count - SHOWN),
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

fn phase_range(now: DateTime<Local>, phase: &ScheduledEtaPhase) -> String {
    let clock = |offset: u64| {
        let at = now + chrono::Duration::seconds(offset as i64);
        if at.date_naive() == now.date_naive() {
            at.format("%H:%M").to_string()
        } else {
            at.format("%a %H:%M").to_string()
        }
    };
    let start = match phase.start_offset_seconds {
        0 => "now".to_string(),
        offset => clock(offset),
    };
    let end = match phase.end {
        ProjectionPhaseEnd::SelectedCompleted => "done".to_string(),
        _ => clock(phase.start_offset_seconds + phase.duration_seconds),
    };
    format!("{start}–{end}")
}

fn phase_summary(phase: &ScheduledEtaPhase) -> String {
    let names = {
        let shown = phase.peer_names.iter().take(2).cloned().collect::<Vec<_>>();
        let more = phase.peer_count.saturating_sub(shown.len());
        let mut names = shown.join(", ");
        if more > 0 {
            names.push_str(&format!(
                "{}+{more} more",
                if names.is_empty() { "" } else { ", " }
            ));
        }
        names
    };
    let sharing = match (phase.projected_item_speed_bps, phase.peer_count) {
        (0, 0) => "waiting for its batch".to_string(),
        (0, _) => format!("queued behind {names}"),
        (_, 0) => "full share".to_string(),
        _ => format!("shared with {names}"),
    };
    match &phase.end {
        ProjectionPhaseEnd::HourBoundary => format!("{sharing}, until the limit changes"),
        ProjectionPhaseEnd::PeerCompleted { name } => format!("{sharing}, until {name} finishes"),
        ProjectionPhaseEnd::SelectedCompleted => sharing,
    }
}
