//! The Torrents tab while qBittorrent is in use, and its dialogs.

use std::collections::HashSet;

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Cell, Clear, Paragraph, Row, Wrap},
};

use chrono::Local;

use super::{downloads::forecast_lines, split_details};
use crate::{
    qbt::model::{QbtLink, Torrent, TorrentDetails, TorrentFile, TorrentState, gid},
    tui::{
        app::App,
        keys::Tab,
        modal::ModalState,
        torrents::{FileChoice, Pane, PreferenceList, file_rows, preference_text},
        widgets::{
            ACCENT, BOLD, DIM, ERROR, OK, SELECTED, WARN, key_hints, kv, panel, popup, render_table,
        },
    },
    units::{format_bytes, format_bytes_per_sec, format_eta, format_limit, format_percent},
};

const INFO: Style = Style::new().fg(Color::Blue);
const LABEL: usize = 10;

fn state_style(state: TorrentState) -> Style {
    match state {
        TorrentState::Downloading | TorrentState::Done => OK,
        TorrentState::Metadata | TorrentState::Stalled | TorrentState::Queued => WARN,
        TorrentState::Seeding => INFO,
        TorrentState::Checking | TorrentState::Moving => Style::new().fg(ACCENT),
        TorrentState::Error | TorrentState::MissingFiles => ERROR,
        _ => DIM,
    }
}

pub fn draw(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let qbt = &app.snapshot.qbittorrent;
    if qbt.link != QbtLink::Connected {
        return draw_unconnected(frame, area, app);
    }
    let torrents = app.visible_torrents();
    let [health, share, bar, main] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .areas(area);
    frame.render_widget(health_line(app), health);
    frame.render_widget(share_line(app, share.width), share);
    let view = &app.torrents;
    frame.render_widget(
        Line::from(vec![
            Span::styled(" search ", DIM),
            Span::raw(match view.search.as_str() {
                "" => "-".to_string(),
                search => format!("\"{search}\""),
            }),
            Span::styled("  filter ", DIM),
            Span::raw(view.filter.label()),
            Span::styled("  sort ", DIM),
            Span::raw(view.sort.label()),
            Span::styled(
                format!(
                    "  {} of {} shown",
                    torrents.len(),
                    app.snapshot.qbt_torrents.len()
                ),
                DIM,
            ),
        ]),
        bar,
    );

    let (list, details) = split_details(main, app.show_details);
    let wide = list.width >= 110;
    let rows = torrents
        .iter()
        .map(|torrent| {
            let speed = |bps: u64| match bps {
                0 => Cell::from("-").style(DIM),
                bps => Cell::from(format_bytes_per_sec(bps)),
            };
            let mut cells = vec![
                Cell::from(torrent.state.label()).style(state_style(torrent.state)),
                Cell::from(name_line(torrent)),
                Cell::from(format_percent(torrent.progress())),
                Cell::from(format_bytes(torrent.total_bytes)),
                speed(torrent.download_speed_bps),
                speed(torrent.upload_speed_bps),
            ];
            if wide {
                cells.extend([
                    Cell::from(if torrent.state.wants_download() {
                        format_eta(torrent.eta_seconds)
                    } else {
                        String::new()
                    }),
                    Cell::from(format!("{:.2}", torrent.ratio)),
                    Cell::from(format!("{}/{}", torrent.seeds, torrent.peers)),
                ]);
            }
            Row::new(cells)
        })
        .collect();
    let mut header = vec!["Status", "Name", "Done", "Size", "↓", "↑"];
    let mut widths = vec![
        Constraint::Length(13),
        Constraint::Fill(1),
        Constraint::Length(4),
        Constraint::Length(10),
        Constraint::Length(12),
        Constraint::Length(12),
    ];
    if wide {
        header.extend(["ETA", "Ratio", "Peers"]);
        widths.extend([
            Constraint::Length(8),
            Constraint::Length(5),
            Constraint::Length(7),
        ]);
    }
    render_table(
        frame,
        list,
        panel(format!(" Torrents ({}) ", torrents.len())),
        &header,
        &widths,
        rows,
        Some(app.selected(Tab::Torrents)),
    );
    if let Some(area) = details {
        draw_details(frame, area, app);
    }
}

fn name_line(torrent: &Torrent) -> Line<'static> {
    let mut spans = vec![Span::raw(torrent.name.clone())];
    if !torrent.category.is_empty() {
        spans.push(Span::styled(format!("  {}", torrent.category), INFO));
    }
    for tag in &torrent.tags {
        spans.push(Span::styled(format!(" #{tag}"), DIM));
    }
    Line::from(spans)
}

fn health_line(app: &App) -> Line<'static> {
    let qbt = &app.snapshot.qbittorrent;
    let network = &qbt.network;
    let (style, reach) = match network.status.as_str() {
        _ if !network.interface_up => (ERROR, "VPN is down"),
        "connected" => (OK, "reachable"),
        "firewalled" => (WARN, "not reachable"),
        _ => (ERROR, "no connection"),
    };
    let mut spans = vec![
        Span::styled(" ● ", style),
        Span::styled(format!("qBittorrent {} ", qbt.version), BOLD),
        Span::styled(reach, style),
        Span::styled(format!(" on port {}", network.listen_port), DIM),
    ];
    if !network.interface.is_empty() {
        let label = if network.vpn { "  VPN " } else { "  bound to " };
        spans.push(Span::styled(label, DIM));
        spans.push(Span::styled(
            network.interface.clone(),
            if network.vpn && network.interface_up {
                OK
            } else {
                Style::new()
            },
        ));
        if !network.external_ip.is_empty() {
            spans.push(Span::styled(
                format!(" exits at {}", network.external_ip),
                DIM,
            ));
        }
    }
    if let Some(free) = qbt.stats.free_space {
        spans.push(Span::styled("  free ", DIM));
        spans.push(Span::raw(format_bytes(free)));
    }
    if qbt.stats.alternative_limits {
        spans.push(Span::styled("  alternative limits", WARN));
    }
    Line::from(spans)
}

/// The shared limit as a bar: AriaTUI's part, qBittorrent's part, and the rest.
fn share_line(app: &App, width: u16) -> Line<'static> {
    let qbt = &app.snapshot.qbittorrent;
    let theirs = qbt.stats.download_speed_bps;
    let up = format!(
        "↓ {}  ↑ {} of {}",
        format_bytes_per_sec(theirs),
        format_bytes_per_sec(qbt.stats.upload_speed_bps),
        format_limit(qbt.stats.upload_limit_bps)
    );
    let whole = app.snapshot.scheduler.effective_limit_bps;
    let Some(whole) = whole.filter(|_| qbt.local && qbt.speed.sync) else {
        return Line::from(vec![
            Span::raw(format!("   {up}")),
            Span::styled(
                format!("  own limit {}", format_limit(qbt.speed.limit_bps)),
                DIM,
            ),
        ]);
    };
    let mine = app.snapshot.global.download_speed_bps;
    let size = usize::from(width / 5).clamp(8, 30);
    let cells = |bps: u64| (bps as f64 / whole.max(1) as f64 * size as f64).round() as usize;
    let a = cells(mine).min(size);
    let b = cells(theirs).min(size - a);
    Line::from(vec![
        Span::raw("   "),
        Span::styled("█".repeat(a), INFO),
        Span::styled("█".repeat(b), OK),
        Span::styled("░".repeat(size - a - b), DIM),
        Span::raw(format!(" shared limit {} ", format_bytes_per_sec(whole))),
        Span::styled("AriaTUI ", INFO),
        Span::raw(format_bytes_per_sec(mine)),
        Span::styled("  qBittorrent ", OK),
        Span::raw(up),
    ])
}

fn draw_unconnected(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let qbt = &app.snapshot.qbittorrent;
    let (title, text) = match qbt.link {
        QbtLink::NeedsLogin => (
            "qBittorrent needs a login",
            "AriaTUI found it. Press C to sign in; it stays connected after that.",
        ),
        _ => (
            "qBittorrent isn't answering",
            "New torrents wait until it's back, so nothing downloads outside its VPN. Press C to change its address.",
        ),
    };
    let mut lines = vec![
        Line::default(),
        Line::from(Span::styled(title, BOLD)),
        Line::from(text),
    ];
    if !qbt.url.is_empty() {
        lines.push(Line::from(Span::styled(qbt.url.clone(), DIM)));
    }
    if let Some(error) = &qbt.error {
        lines.push(Line::from(Span::styled(error.clone(), WARN)));
    }
    frame.render_widget(
        Paragraph::new(lines)
            .centered()
            .wrap(Wrap { trim: true })
            .block(panel(" Torrents ")),
        area,
    );
}

fn draw_details(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let pane = app.torrents.pane;
    let mut title = vec![Span::raw(" ")];
    for each in Pane::ALL {
        let style = if each == pane {
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
        } else {
            DIM.remove_modifier(Modifier::BOLD)
        };
        title.push(Span::styled(format!("{} ", each.title()), style));
    }
    let block = panel(Line::from(title)).title_bottom(Line::from(Span::styled(" d next ", DIM)));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let Some(torrent) = app.selected_qbt() else {
        return frame.render_widget(Span::styled("Nothing selected", DIM), inner);
    };
    let Some(details) = app.qbt_details() else {
        return frame.render_widget(Span::styled("Loading…", DIM), inner);
    };
    let lines = match pane {
        Pane::Info => info_lines(app, torrent, details, inner.width),
        Pane::Files => file_lines(&details.files, &HashSet::new(), None, inner.width),
        Pane::Trackers => details
            .trackers
            .iter()
            .filter(|tracker| !(torrent.private && tracker.builtin))
            .flat_map(|tracker| {
                let style = match tracker.status.as_str() {
                    "working" => OK,
                    "failing" => ERROR,
                    _ => DIM,
                };
                let mut lines = vec![Line::from(vec![
                    Span::styled(format!("{:<9}", tracker.status), style),
                    Span::raw(tracker.host.clone()),
                    Span::styled(
                        match tracker.seeds {
                            Some(seeds) if !tracker.builtin => {
                                format!("  {seeds} seeds, {} peers", tracker.peers.unwrap_or(0))
                            }
                            _ => String::new(),
                        },
                        DIM,
                    ),
                ])];
                if !tracker.message.is_empty() {
                    lines.push(Line::from(Span::styled(
                        format!("         {}", tracker.message),
                        DIM,
                    )));
                }
                lines
            })
            .collect(),
        Pane::Peers if details.peers.is_empty() => {
            vec![Line::from(Span::styled("No peers connected", DIM))]
        }
        Pane::Peers => details
            .peers
            .iter()
            .map(|peer| {
                Line::from(vec![
                    Span::styled(format!("{:<3}", peer.country.to_uppercase()), DIM),
                    Span::raw(format!("{:<22}", peer.address)),
                    Span::raw(format!("{:>5} ", format_percent(peer.progress))),
                    Span::styled(
                        format!("↓ {:<11}", format_bytes_per_sec(peer.download_speed_bps)),
                        if peer.download_speed_bps > 0 { OK } else { DIM },
                    ),
                    Span::styled(
                        format!("↑ {:<11}", format_bytes_per_sec(peer.upload_speed_bps)),
                        if peer.upload_speed_bps > 0 { INFO } else { DIM },
                    ),
                    Span::styled(peer.client.clone(), DIM),
                ])
            })
            .collect(),
    };
    frame.render_widget(Paragraph::new(lines), inner);
}

fn info_lines(
    app: &App,
    torrent: &Torrent,
    details: &TorrentDetails,
    width: u16,
) -> Vec<Line<'static>> {
    let share = match torrent.ratio_limit {
        -2.0 => "global setting".into(),
        limit if limit < 0.0 => "no limit".into(),
        limit => format!("ratio {limit}"),
    };
    let mut lines = vec![
        Line::from(Span::styled(torrent.name.clone(), BOLD)),
        piece_line(&details.pieces, width),
        kv(
            "Status",
            LABEL,
            Span::styled(torrent.state.label(), state_style(torrent.state)),
        ),
        kv(
            "Done",
            LABEL,
            format!(
                "{} of {} ({})",
                format_bytes(torrent.completed_bytes),
                format_bytes(torrent.total_bytes),
                format_percent(torrent.progress())
            ),
        ),
        kv(
            "Down",
            LABEL,
            format!(
                "{} · limit {}",
                format_bytes_per_sec(torrent.download_speed_bps),
                format_limit(torrent.download_limit_bps)
            ),
        ),
        kv(
            "Up",
            LABEL,
            format!(
                "{} · limit {}",
                format_bytes_per_sec(torrent.upload_speed_bps),
                format_limit(torrent.upload_limit_bps)
            ),
        ),
    ];
    if torrent.state.wants_download() {
        match app.snapshot.forecasts.get(&gid(&torrent.hash)) {
            Some(forecast) => lines.extend(forecast_lines(Local::now(), forecast, 13)),
            None => lines.push(kv("ETA", LABEL, format_eta(torrent.eta_seconds))),
        }
    }
    lines.extend([
        kv(
            "Ratio",
            LABEL,
            format!(
                "{:.2} · {} sent",
                torrent.ratio,
                format_bytes(torrent.uploaded_bytes)
            ),
        ),
        kv("Seeds till", LABEL, share),
        kv(
            "Peers",
            LABEL,
            format!(
                "{} of {} seeds · {} of {} peers",
                torrent.seeds, torrent.seeds_total, torrent.peers, torrent.peers_total
            ),
        ),
        kv("Folder", LABEL, torrent.save_path.clone()),
    ]);
    let mut how = Vec::new();
    for (on, text) in [
        (torrent.forced, "ignores the queue"),
        (torrent.sequential, "in order"),
        (torrent.first_last, "ends first"),
        (torrent.super_seeding, "super seeding"),
        (torrent.private, "private"),
    ] {
        if on {
            how.push(text);
        }
    }
    if !how.is_empty() {
        lines.push(kv("Mode", LABEL, how.join(", ")));
    }
    if let Some(position) = torrent.position {
        lines.push(kv("Queue", LABEL, format!("#{position}")));
    }
    lines.push(kv("Hash", LABEL, torrent.hash.clone()));
    lines
}

/// The pieces squeezed into one line of shades.
fn piece_line(pieces: &str, width: u16) -> Line<'static> {
    let pieces = pieces.chars().collect::<Vec<_>>();
    let width = usize::from(width).min(pieces.len()).max(1);
    let spans = (0..width.min(pieces.len())).map(|cell| {
        let part = &pieces[cell * pieces.len() / width..(cell + 1) * pieces.len() / width];
        if part.contains(&'*') {
            return Span::styled("▒", WARN);
        }
        let have = part.iter().filter_map(|c| c.to_digit(10)).sum::<u32>();
        match have as usize * 4 / (part.len() * 8) {
            4 => Span::styled("█", OK),
            0 => Span::styled("░", DIM),
            _ => Span::styled("▓", OK),
        }
    });
    Line::from(spans.collect::<Vec<_>>())
}

fn priority_label(priority: Option<u8>) -> (&'static str, Style) {
    match priority {
        Some(0) => ("skip", DIM),
        Some(6) => ("high", OK),
        Some(7) => ("first", WARN),
        Some(_) => ("normal", Style::new()),
        None => ("mixed", DIM),
    }
}

fn file_lines(
    files: &[TorrentFile],
    closed: &HashSet<String>,
    selected: Option<usize>,
    width: u16,
) -> Vec<Line<'static>> {
    if files.is_empty() {
        return vec![Line::from(Span::styled(
            "Waiting for a peer to send the file list",
            DIM,
        ))];
    }
    file_rows(files, closed)
        .into_iter()
        .enumerate()
        .map(|(index, row)| {
            let chosen = row.files.iter().map(|place| &files[*place]);
            let bytes = chosen.clone().map(|file| file.bytes).sum::<u64>();
            let done = chosen
                .clone()
                .map(|file| file.bytes as f64 * file.progress)
                .sum::<f64>();
            let wanted = chosen.clone().filter(|file| file.priority != 0).count();
            let mark = match wanted {
                0 => "[ ]",
                count if count == row.files.len() => "[x]",
                _ => "[-]",
            };
            let first = files[row.files[0]].priority;
            let same = chosen.clone().all(|file| file.priority == first);
            let (priority, style) = priority_label(same.then_some(first));
            let arrow = match &row.folder {
                Some(folder) if closed.contains(folder) => "▸ ",
                Some(_) => "▾ ",
                None => "",
            };
            let progress = if bytes == 0 { 1.0 } else { done / bytes as f64 };
            let end = format!(
                " {:>5} {:>10} {priority:<6}",
                format_percent(progress),
                format_bytes(bytes)
            );
            let start = format!("{}{mark} {arrow}{}", "  ".repeat(row.depth), row.name);
            let room = usize::from(width).saturating_sub(end.chars().count());
            let name = start.chars().take(room).collect::<String>();
            let line = Line::from(vec![
                Span::styled(
                    format!("{name:<room$}"),
                    if wanted == 0 { DIM } else { Style::new() },
                ),
                Span::styled(end, style),
            ]);
            if selected == Some(index) {
                line.style(SELECTED)
            } else {
                line
            }
        })
        .collect()
}

/// A dialog that uses most of the screen; returns its padded inside.
fn large(frame: &mut Frame<'_>, area: Rect, title: String) -> Rect {
    let rect = popup(area, 110, area.height.saturating_sub(4));
    let block = panel(format!(" {title} ")).border_style(Style::new().fg(ACCENT));
    let inner = block.inner(rect).inner(Margin::new(1, 0));
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    inner
}

/// How far to scroll so that `line` stays in view.
fn scroll(line: usize, height: u16, total: usize) -> u16 {
    let height = usize::from(height);
    let top = line.saturating_sub(height / 2);
    top.min(total.saturating_sub(height)) as u16
}

pub fn draw_files(frame: &mut Frame<'_>, area: Rect, app: &App, choice: &FileChoice) {
    let inner = large(frame, area, format!("Files in {}", choice.name));
    let [list, keys] = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).areas(inner);
    let lines = match app.qbt_details() {
        Some(details) => file_lines(
            &details.files,
            &choice.closed,
            Some(choice.selected),
            list.width,
        ),
        None => vec![Line::from(Span::styled("Loading…", DIM))],
    };
    let top = scroll(choice.selected, list.height, lines.len());
    frame.render_widget(Paragraph::new(lines).scroll((top, 0)), list);
    frame.render_widget(
        Line::from(key_hints(&[
            ("space", "download/skip"),
            ("1/2/3", "normal/high/first"),
            ("a/u", "all/none"),
            ("enter", "fold"),
            ("n", "rename"),
            ("esc", "done"),
        ]))
        .style(DIM),
        keys,
    );
}

pub fn draw_preferences(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &ModalState,
    list: &PreferenceList,
) {
    let inner = large(frame, area, "qBittorrent settings".into());
    let [body, note, keys] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .areas(inner);
    let mut lines = Vec::new();
    let mut cursor = 0;
    let mut index = 0;
    for group in &list.groups {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::from(Span::styled(
            group.title.clone(),
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
        )));
        for field in &group.fields {
            let selected = index == list.selected;
            let label = format!("  {:<46} ", field.label);
            if selected {
                cursor = lines.len();
            }
            let value = if selected && list.editing.is_some() {
                String::new()
            } else {
                preference_text(field)
            };
            let style = match (&field.locked, field.kind.as_str(), value.as_str()) {
                (Some(_), ..) | (_, "switch", "off") => DIM,
                (_, "switch", _) => OK,
                _ => Style::new(),
            };
            let line = Line::from(vec![Span::raw(label), Span::styled(value, style)]);
            lines.push(if selected { line.style(SELECTED) } else { line });
            index += 1;
        }
    }
    let top = scroll(cursor, body.height, lines.len());
    frame.render_widget(Paragraph::new(lines).scroll((top, 0)), body);
    if let Some(input) = &list.editing {
        let row = Rect {
            x: body.x + 49,
            y: body.y + (cursor as u16).saturating_sub(top),
            width: body.width.saturating_sub(49),
            height: 1,
        };
        frame.render_widget(Clear, row);
        input.render(frame, row, true, "no limit");
    }
    let help = list.field().map(|field| match &field.locked {
        Some(reason) => reason.clone(),
        None => field.help.clone(),
    });
    let message = match (&state.error, help) {
        (Some(error), _) => Span::styled(error.clone(), ERROR),
        (None, Some(help)) => Span::styled(help, DIM),
        (None, None) => Span::styled("Loading…", DIM),
    };
    frame.render_widget(
        Paragraph::new(Text::from(message)).wrap(Wrap { trim: true }),
        note,
    );
    let hints: &[(&str, &str)] = if list.editing.is_some() {
        &[("enter", "save"), ("esc", "cancel")]
    } else {
        &[("enter", "change"), ("j/k", "move"), ("esc", "close")]
    };
    frame.render_widget(Line::from(key_hints(hints)).style(DIM), keys);
}
