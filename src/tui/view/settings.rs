//! The Torrents, Routing, Webhooks, and Web UI tabs.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::Style,
    text::{Line, Span, Text},
    widgets::{Cell, Paragraph, Row, Wrap},
};

use crate::{
    api::{ClientKind, TorrentDownloadSnapshot, WebUiStatus},
    routing,
    tui::{
        app::App,
        forms::torrent_mode_label,
        keys::Tab,
        widgets::{
            ACCENT, BOLD, DIM, ERROR, OK, WARN, kv, list_or_dash, or_dash, panel, render_table,
            yes_no,
        },
    },
    units::{format_ago, format_bytes, format_bytes_per_sec, format_percent, fraction},
    webhook::PingMode,
};

pub fn torrents(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let torrents = &app.snapshot.torrents;
    let selected = app.selected_torrent();
    let detail_height = if selected.is_some() { 14 } else { 0 };
    let [settings, list, detail] = Layout::vertical([
        Constraint::Length(5),
        Constraint::Min(4),
        Constraint::Length(detail_height),
    ])
    .areas(area);

    let lines = vec![
        kv(
            "Streaming mode",
            24,
            Span::styled(torrent_mode_label(torrents.mode), BOLD),
        ),
        kv(
            "Sequential buffer",
            24,
            format!("{} MiB", torrents.head_size_mib),
        ),
        kv(
            "End-first size",
            24,
            format!("{} MiB", torrents.tail_size_mib),
        ),
    ];
    frame.render_widget(
        Paragraph::new(Text::from(lines)).block(panel(" Streaming ").title_bottom(Line::from(
            Span::styled(" applies to new magnet and .torrent downloads ", DIM),
        ))),
        settings,
    );

    let rows = torrents
        .downloads
        .iter()
        .map(|t| {
            Row::new(vec![
                Cell::from(t.status.as_str()),
                Cell::from(t.name.clone()),
                Cell::from(format_percent(fraction(t.completed_bytes, t.total_bytes))),
                Cell::from(format_bytes(t.total_bytes)),
                Cell::from(format_bytes_per_sec(t.download_speed_bps)),
                Cell::from(format_bytes_per_sec(t.upload_speed_bps)),
                Cell::from(format!("{}/{}", t.live_peers, t.seen_peers)),
                Cell::from(if t.sequential_download { "yes" } else { "-" }),
            ])
        })
        .collect();
    render_table(
        frame,
        list,
        panel(format!(" Torrents ({}) ", torrents.downloads.len())),
        &["Status", "Name", "Done", "Size", "↓", "↑", "Peers", "Seq"],
        &[
            Constraint::Length(9),
            Constraint::Fill(1),
            Constraint::Length(4),
            Constraint::Length(10),
            Constraint::Length(12),
            Constraint::Length(12),
            Constraint::Length(7),
            Constraint::Length(3),
        ],
        rows,
        Some(app.selected(Tab::Torrents)),
    );
    if let Some(torrent) = selected {
        torrent_detail(frame, detail, torrent);
    }
}

fn torrent_detail(frame: &mut Frame<'_>, area: Rect, t: &TorrentDownloadSnapshot) {
    let [info, files] =
        Layout::horizontal([Constraint::Percentage(45), Constraint::Percentage(55)]).areas(area);
    let lines = vec![
        kv("Info hash", 10, t.info_hash.clone()),
        kv("Folder", 10, t.output_folder.clone()),
        kv(
            "Peers",
            10,
            format!(
                "{} live, {} seen, {} queued",
                t.live_peers, t.seen_peers, t.queued_peers
            ),
        ),
        kv("Peer IPs", 10, list_or_dash(&t.peer_ips)),
        Line::from(Span::styled("Pieces", DIM)),
        Line::from(Span::styled(t.piece_map.clone(), Style::new().fg(ACCENT))),
    ];
    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .block(panel(format!(" {} ", t.name)))
            .wrap(Wrap { trim: false }),
        info,
    );
    let rows = t
        .files
        .iter()
        .map(|file| {
            let style = if file.included { Style::new() } else { DIM };
            Row::new(vec![
                Cell::from(file.name.clone()),
                Cell::from(format_bytes(file.length)),
                Cell::from(if file.included {
                    format_percent(fraction(file.completed_bytes, file.length))
                } else {
                    "skip".into()
                }),
            ])
            .style(style)
        })
        .collect();
    render_table(
        frame,
        files,
        panel(format!(" Files ({}) ", t.files.len())),
        &["Name", "Size", "Done"],
        &[
            Constraint::Fill(1),
            Constraint::Length(10),
            Constraint::Length(4),
        ],
        rows,
        None,
    );
}

pub fn routing(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let routing = &app.snapshot.routing;
    let [rules, tester, result] = Layout::vertical([
        Constraint::Min(5),
        Constraint::Length(3),
        Constraint::Length(3),
    ])
    .areas(area);

    let rows = routing
        .rules
        .iter()
        .enumerate()
        .map(|(index, rule)| {
            Row::new(vec![
                Cell::from((index + 1).to_string()),
                Cell::from(rule.pattern.clone()),
                Cell::from(rule.directory.clone()),
            ])
        })
        .chain(std::iter::once(
            Row::new(vec![
                Cell::from("-"),
                Cell::from("(default)"),
                Cell::from(routing.default_download_dir.clone()),
            ])
            .style(DIM),
        ))
        .collect();
    render_table(
        frame,
        rules,
        panel(" Folder rules ").title_bottom(Line::from(Span::styled(" first match wins ", DIM))),
        &["#", "Pattern", "Folder"],
        &[
            Constraint::Length(3),
            Constraint::Percentage(35),
            Constraint::Fill(1),
        ],
        rows,
        Some(app.selected(Tab::Routing)),
    );

    let editing = app.editing_routing_test;
    let mut block = panel(" Test a file name ");
    if editing {
        block = block.border_style(Style::new().fg(ACCENT));
    }
    let inner = block.inner(tester);
    frame.render_widget(block, tester);
    let placeholder = if editing {
        "example-release.iso"
    } else {
        "press t to type a file name"
    };
    app.routing_test.render(frame, inner, editing, placeholder);

    let name = app.routing_test.trimmed();
    let message = if name.is_empty() {
        Line::from(Span::styled(
            "Shows which rule a file name matches and where it would be saved.",
            DIM,
        ))
    } else {
        let route = routing::route(&routing.default_download_dir, &routing.rules, name);
        let rule = match route.rule {
            Some(index) => format!("Rule {} ({})", index + 1, routing.rules[index].pattern),
            None => "No rule matches; default folder".to_string(),
        };
        Line::from(vec![
            Span::raw(rule),
            Span::styled(" → ", DIM),
            Span::styled(route.directory.join(name).display().to_string(), OK),
        ])
    };
    frame.render_widget(Paragraph::new(message).block(panel(" Result ")), result);
}

pub fn webhooks(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let hook = &app.snapshot.webhooks;
    let ping = match hook.ping_mode {
        PingMode::None => "no ping".to_string(),
        PingMode::Everyone => "@everyone".to_string(),
        PingMode::SpecificId => format!("<@{}>", or_dash(hook.ping_id.as_deref())),
    };
    let lines = vec![
        kv("Enabled", 12, yes_no(hook.enabled)),
        kv("URL", 12, or_dash(Some(&hook.discord_webhook_url))),
        kv("Ping", 12, ping),
        kv("Events", 12, "completed, failed, removed, aria2 restarted"),
        Line::default(),
        Line::from(Span::styled(
            "Press e to edit, t to send a test notification.",
            DIM,
        )),
    ];
    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .block(panel(" Discord webhook "))
            .wrap(Wrap { trim: false }),
        area,
    );
}

pub fn web_ui(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let web = &app.snapshot.web_ui;
    let [top, bottom] = Layout::vertical([Constraint::Length(8), Constraint::Min(5)]).areas(area);
    let [listener, tailnet] =
        Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(top);
    let [access, clients] =
        Layout::horizontal([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(bottom);

    let status = match web.status {
        WebUiStatus::Disabled => Span::styled("disabled", DIM),
        WebUiStatus::Starting => Span::styled("starting", WARN),
        WebUiStatus::Listening => Span::styled("listening", OK),
        WebUiStatus::Failed => Span::styled("failed", ERROR),
    };
    let mut lines = vec![
        kv("Enabled", 9, yes_no(web.enabled)),
        kv("Status", 9, status),
        kv("Listen on", 9, format!("{}:{}", web.bind_address, web.port)),
        kv(
            "Open",
            9,
            Span::styled(or_dash(Some(&web.url)), Style::new().fg(ACCENT)),
        ),
    ];
    if let Some(error) = &web.last_error {
        lines.push(kv("Error", 9, Span::styled(error.clone(), ERROR)));
    }
    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .block(panel(" Listener "))
            .wrap(Wrap { trim: false }),
        listener,
    );

    let ts = &web.tailscale;
    let ts_state = if ts.running {
        Span::styled(ts.state.clone(), OK)
    } else {
        Span::styled(or_dash(Some(&ts.state)), DIM)
    };
    let lines = vec![
        kv(
            "Let in",
            9,
            if web.allow_tailnet {
                Span::styled("verified tailnet devices", OK)
            } else {
                Span::styled("no tailnet devices", DIM)
            },
        ),
        kv("Tailscale", 9, ts_state),
        kv("Name", 9, or_dash(ts.dns_name.as_deref())),
        kv("IPs", 9, list_or_dash(&ts.ips)),
        kv(
            "Open",
            9,
            Span::styled(or_dash(ts.url.as_deref()), Style::new().fg(ACCENT)),
        ),
    ];
    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .block(panel(" Tailscale "))
            .wrap(Wrap { trim: false }),
        tailnet,
    );

    let entries: Vec<Row> = web
        .trusted_networks
        .iter()
        .map(|network| Row::new(vec![Cell::from("network"), Cell::from(network.clone())]))
        .chain(
            web.allowed_hosts
                .iter()
                .map(|host| Row::new(vec![Cell::from("host"), Cell::from(host.clone())])),
        )
        .collect();
    let block = panel(" Also let in ")
        .title_bottom(Line::from(Span::styled(" this machine always is ", DIM)));
    if entries.is_empty() {
        let hint = "No trusted networks or extra hosts.\n\na  trust a network, like your LAN\nA  allow a host name (reverse proxy)";
        frame.render_widget(
            Paragraph::new(Text::styled(hint, DIM))
                .block(block)
                .wrap(Wrap { trim: false }),
            access,
        );
    } else {
        render_table(
            frame,
            access,
            block,
            &["Kind", "Value"],
            &[Constraint::Length(8), Constraint::Fill(1)],
            entries,
            Some(app.selected(Tab::WebUi)),
        );
    }

    let now = chrono::Utc::now().timestamp();
    let rows = web
        .recent_clients
        .iter()
        .map(|client| {
            let kind = match client.kind {
                ClientKind::Local => "this machine",
                ClientKind::Tailnet => "tailnet",
                ClientKind::Trusted => "trusted network",
            };
            Row::new(vec![
                Cell::from(or_dash(client.device.as_deref())),
                Cell::from(or_dash(client.user.as_deref())),
                Cell::from(client.ip.clone()),
                Cell::from(kind),
                Cell::from(format_ago(now - client.last_seen_unix)),
            ])
        })
        .collect();
    render_table(
        frame,
        clients,
        panel(" Recent clients "),
        &["Device", "User", "IP", "Via", "Seen"],
        &[
            Constraint::Fill(1),
            Constraint::Fill(1),
            Constraint::Length(16),
            Constraint::Length(15),
            Constraint::Length(9),
        ],
        rows,
        None,
    );
}
