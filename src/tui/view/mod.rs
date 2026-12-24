//! Rendering. Pure functions of `App`; nothing here changes state.

mod downloads;
mod modal;
mod scheduler;
mod settings;
mod starlink;
mod torrents;

use std::time::Instant;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};

use super::{
    actions::mode_label,
    app::App,
    connection::Status,
    keys::Tab,
    widgets::{ACCENT, BOLD, DIM, ERROR, HEADER, OK, WARN, key_hints},
};
use crate::{
    api::{Aria2Lifecycle, QueueSnapshot},
    state::SpeedMode,
    units::{format_bytes_per_sec, format_limit},
};

pub fn draw(frame: &mut Frame<'_>, app: &App) {
    let banner = banner(app);
    let [tabs, status, banner_area, body, toast, hints] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(u16::from(banner.is_some())),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    frame.render_widget(tab_bar(app, tabs.width), tabs);
    frame.render_widget(status_line(app), status);
    if let Some(banner) = banner {
        frame.render_widget(banner, banner_area);
    }
    match app.tab {
        Tab::Current => downloads::current(frame, body, app),
        Tab::History => downloads::history(frame, body, app),
        Tab::Scheduler => scheduler::draw(frame, body, app),
        Tab::Torrents if app.uses_qbt() => torrents::draw(frame, body, app),
        Tab::Torrents => settings::torrents(frame, body, app),
        Tab::Routing => settings::routing(frame, body, app),
        Tab::Webhooks => settings::webhooks(frame, body, app),
        Tab::WebUi => settings::web_ui(frame, body, app),
        Tab::Starlink => starlink::draw(frame, body, app),
    }
    frame.render_widget(toast_line(app), toast);
    frame.render_widget(hint_line(app), hints);
    if let Some(state) = &app.modal {
        modal::draw(frame, frame.area(), app, state);
    }
}

/// Tab names with their number keys; the badge is dropped on narrow terminals.
fn tab_bar(app: &App, width: u16) -> Line<'static> {
    let mut spans = Vec::new();
    let selected = app.tab;
    if width >= 104 {
        let badge = Style::new()
            .fg(Color::Black)
            .bg(ACCENT)
            .add_modifier(Modifier::BOLD);
        spans.extend([Span::styled(" AriaTUI ", badge), Span::raw(" ")]);
    }
    // With every tab there, 80 columns take some squeezing.
    let (before, after) = if width >= 94 { (" ", " ") } else { ("", "") };
    for (index, tab) in Tab::ALL.into_iter().enumerate() {
        if tab == Tab::Starlink && tab != selected && !app.snapshot.starlink.present {
            continue;
        }
        let style = if tab == selected {
            Style::new()
                .fg(ACCENT)
                .add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else {
            Style::new()
        };
        spans.push(Span::styled(format!(" {}", index + 1), DIM));
        spans.push(Span::styled(
            format!("{before}{}{after}", tab.title()),
            style,
        ));
    }
    Line::from(spans)
}

fn status_line(app: &App) -> Line<'static> {
    let s = &app.snapshot;
    let (dot, label) = match app.conn.status() {
        Status::Live => (OK, "live"),
        Status::Connecting => (WARN, "connecting"),
        Status::Disconnected { .. } => (ERROR, "offline"),
    };
    let (aria2_style, aria2) = match s.aria2.lifecycle {
        Aria2Lifecycle::Ready => (OK, "ready"),
        Aria2Lifecycle::Starting => (WARN, "starting"),
        Aria2Lifecycle::Restarting => (WARN, "restarting"),
        Aria2Lifecycle::Failed => (ERROR, "failed"),
    };
    let scheduler = &s.scheduler;
    let mut limit = format!("limit {}", format_limit(scheduler.effective_limit_bps));
    if scheduler.mode == SpeedMode::Scheduled {
        limit.push_str(&format!(
            " ({}, next {})",
            mode_label(scheduler.mode),
            scheduler.next_change_at_local
        ));
    }
    let remote = app.server().is_some();
    let place = match app.server() {
        Some(server) => server.name.clone(),
        None if s.web_ui.host_name.is_empty() => "this machine".into(),
        None => s.web_ui.host_name.clone(),
    };
    let mut spans = vec![
        Span::styled(" ● ", dot),
        Span::styled(place, if remote { HEADER } else { BOLD }),
        Span::styled(if remote { " (remote) " } else { " " }, DIM),
        Span::styled(label, dot),
        Span::styled("  aria2 ", DIM),
        Span::styled(aria2, aria2_style),
        Span::styled("  ↓ ", DIM),
        Span::styled(
            format_bytes_per_sec(
                s.global.download_speed_bps + s.qbittorrent.stats.download_speed_bps,
            ),
            BOLD,
        ),
        Span::styled("  ↑ ", DIM),
        Span::raw(format_bytes_per_sec(
            s.global.upload_speed_bps + s.qbittorrent.stats.upload_speed_bps,
        )),
        Span::styled("  │ ", DIM),
        Span::raw(limit),
        Span::styled("  │ ", DIM),
        Span::raw(queue_summary(&s.queue)),
    ];
    // Without a live daemon these are the last known values.
    if app.conn.status() != &Status::Live {
        for span in &mut spans[4..] {
            span.style = DIM;
        }
    }
    Line::from(spans)
}

fn queue_summary(queue: &QueueSnapshot) -> String {
    let active = match queue.active_batch {
        Some(target) => format!("batch {target} running"),
        None => "queue idle".into(),
    };
    let slots = match queue.slots {
        1 => "1 slot".to_string(),
        n => format!("{n} slots"),
    };
    match queue.held_count {
        0 => format!("{active} · {slots}"),
        held => format!("{active} · {slots} · {held} held"),
    }
}

fn banner(app: &App) -> Option<Paragraph<'static>> {
    let now = Instant::now();
    let text = match app.conn.status() {
        Status::Live => return None,
        Status::Connecting => match app.server() {
            Some(server) => format!(" Connecting to {}…", server.name),
            None => " Connecting to the daemon…".to_string(),
        },
        Status::Disconnected { since, error } => {
            let down = now.duration_since(*since).as_secs();
            let what = app.server().map_or("Daemon", |server| server.name.as_str());
            let retry = match app.conn.next_attempt() {
                Some(at) if at > now => format!("retrying in {}s", (at - now).as_secs() + 1),
                _ => "retrying…".into(),
            };
            let stale = if app.updated_at.is_some() {
                " Showing the last known state."
            } else {
                ""
            };
            format!(" {what} unreachable for {down}s, {retry}.{stale} {error}")
        }
    };
    let style = match app.conn.status() {
        Status::Connecting => Style::new().fg(Color::Black).bg(Color::Yellow),
        _ => Style::new().fg(Color::White).bg(Color::Red),
    };
    Some(Paragraph::new(text).style(style))
}

fn toast_line(app: &App) -> Line<'_> {
    if let Some(toast) = &app.toast {
        let style = if toast.error { ERROR } else { OK };
        return Line::from(Span::styled(format!(" {}", toast.text), style));
    }
    match app.snapshot.warnings.last() {
        Some(warning) => Line::from(Span::styled(format!(" ⚠ {warning}"), WARN)),
        None => Line::default(),
    }
}

fn hint_line(app: &App) -> Line<'static> {
    let keys: &[(&str, &str)] = if app.editing_routing_test {
        &[("enter/esc", "done editing")]
    } else {
        app.keys()
    };
    let mut spans = vec![Span::raw(" ")];
    spans.extend(key_hints(&[("?", "help"), ("q", "quit"), ("M", "servers")]));
    spans.extend(key_hints(keys));
    Line::from(spans).style(DIM.remove_modifier(Modifier::all()))
}

/// Split off a details pane: to the right on wide terminals, below otherwise.
fn split_details(area: Rect, show: bool) -> (Rect, Option<Rect>) {
    if !show {
        return (area, None);
    }
    if area.width >= 120 {
        let [list, details] =
            Layout::horizontal([Constraint::Min(60), Constraint::Percentage(36)]).areas(area);
        (list, Some(details))
    } else {
        let [list, details] =
            Layout::vertical([Constraint::Min(5), Constraint::Length(14)]).areas(area);
        (list, Some(details))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::{
        api::{
            DownloadItem, DownloadStatus, RoutingSnapshot, Snapshot, TorrentDownloadSnapshot,
            TorrentSettingsSnapshot,
        },
        tui::{forms::FormKind, modal::Modal},
    };

    fn render(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        let buffer = terminal.backend().buffer();
        (0..buffer.area.height)
            .map(|y| {
                (0..buffer.area.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn sample() -> Snapshot {
        Snapshot {
            current_downloads: vec![DownloadItem {
                gid: "abc123".into(),
                name: "ubuntu.iso".into(),
                status: DownloadStatus::Active,
                total_bytes: 4 << 30,
                completed_bytes: 1 << 30,
                download_speed_bps: 5 << 20,
                eta_seconds: Some(600),
                batch: Some(2),
                ..Default::default()
            }],
            torrents: TorrentSettingsSnapshot {
                downloads: vec![TorrentDownloadSnapshot {
                    gid: "t1".into(),
                    name: "debian.torrent".into(),
                    ..Default::default()
                }],
                ..Default::default()
            },
            routing: RoutingSnapshot {
                default_download_dir: "/tmp".into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn every_tab_renders_at_small_and_large_sizes() {
        let now = Instant::now();
        let mut app = App::new(true, now);
        app.on_snapshot(sample(), now);
        for tab in Tab::ALL {
            app.tab = tab;
            for (width, height) in [(80, 24), (160, 50), (20, 6)] {
                let screen = render(&app, width, height);
                if width >= 80 {
                    assert!(screen.contains(tab.title()), "{tab:?} at {width}x{height}");
                }
            }
        }
    }

    #[test]
    fn current_tab_shows_downloads_and_the_disconnect_banner() {
        let now = Instant::now();
        let mut app = App::new(true, now);
        app.on_snapshot(sample(), now);
        let screen = render(&app, 140, 30);
        assert!(screen.contains("ubuntu.iso"));
        assert!(screen.contains("25%"));
        assert!(screen.contains("live"));
        assert!(!screen.contains("unreachable"));

        app.on_disconnect("connection refused", now);
        let screen = render(&app, 140, 30);
        assert!(screen.contains("Daemon unreachable"));
        assert!(screen.contains("connection refused"));
        assert!(
            screen.contains("ubuntu.iso"),
            "keeps showing the last state"
        );
    }

    #[test]
    fn forms_show_inline_validation() {
        let now = Instant::now();
        let mut app = App::new(true, now);
        app.on_snapshot(sample(), now);
        app.open_form(FormKind::Slots);
        if let Some(state) = app.modal.as_mut()
            && let Modal::Form(form) = &mut state.modal
        {
            form.paste("99");
        }
        let screen = render(&app, 100, 30);
        assert!(screen.contains("Download slots"));
        assert!(screen.contains("enter a whole number from 1 to 16"));
    }
}
