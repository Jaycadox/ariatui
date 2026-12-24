//! The Starlink tab.

use chrono::{DateTime, Local};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    symbols::Marker,
    text::{Line, Span, Text},
    widgets::{
        Axis, Cell, Chart, Dataset, GraphType, Paragraph, Row, Wrap,
        canvas::{Canvas, Circle, Points},
    },
};

use crate::{
    starlink::{
        model::{History, Starlink},
        words::{
            aim_advice, bars, event_title, format_bits, format_lasted, format_ms, speeds, verdict,
        },
    },
    tui::{
        app::App,
        keys::Tab,
        starlink::StarPane,
        widgets::{BOLD, DIM, ERROR, OK, WARN, kv, panel, render_table},
    },
    units::{format_bytes, format_eta},
};

const DOWN: Color = Color::Green;
const UP: Color = Color::Blue;

fn severity(severity: &str) -> Style {
    match severity {
        "critical" => ERROR,
        "warning" => WARN,
        _ => DIM,
    }
}

fn state_style(star: &Starlink) -> Style {
    match star.state {
        state if state.is_fine() => OK,
        state if state.is_down() => ERROR,
        _ => WARN,
    }
}

pub fn draw(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let star = &app.snapshot.starlink;
    if !star.present {
        return draw_missing(frame, area, star);
    }
    let notes = star
        .alerts
        .iter()
        .map(|alert| (severity(&alert.severity), alert.text.clone()))
        .chain(star.restricted.iter().map(|text| (DIM, text.clone())))
        .chain(star.update.iter().map(|text| (DIM, text.clone())))
        .take(4)
        .map(|(style, text)| Line::from(Span::styled(format!(" ! {text}"), style)))
        .collect::<Vec<_>>();
    let [head, facts, alerts, main] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(notes.len() as u16),
        Constraint::Min(0),
    ])
    .areas(area);
    frame.render_widget(headline(star), head);
    frame.render_widget(facts_line(star), facts);
    frame.render_widget(Text::from(notes), alerts);

    let [charts, pane] = if main.width >= 130 {
        Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).areas(main)
    } else {
        Layout::vertical([Constraint::Percentage(45), Constraint::Min(6)]).areas(main)
    };
    draw_charts(frame, charts, app);
    match app.star.pane {
        StarPane::Devices => draw_devices(frame, pane, app),
        StarPane::Events => draw_events(frame, pane, app),
        StarPane::Sky => draw_sky(frame, pane, app),
    }
}

fn draw_missing(frame: &mut Frame<'_>, area: Rect, star: &Starlink) {
    let lines = if star.settings.enabled {
        vec![
            Line::from(Span::styled("No Starlink here", BOLD)),
            Line::from("This machine looks for a dish every minute or so."),
            Line::from("If yours has another address: ariatui starlink set --dish <address>"),
        ]
    } else {
        vec![
            Line::from(Span::styled("Starlink is turned off", BOLD)),
            Line::from("Press m to turn it on."),
        ]
    };
    let text = Paragraph::new(lines).wrap(Wrap { trim: true });
    frame.render_widget(text.block(panel(" Starlink ")), area);
}

fn headline(star: &Starlink) -> Line<'static> {
    let style = state_style(star);
    Line::from(vec![
        Span::styled(" ● ", style),
        Span::styled(star.summary.clone(), BOLD),
        Span::styled("  ↓ ", DIM),
        Span::styled(format_bits(star.download_bps), BOLD),
        Span::styled("  ↑ ", DIM),
        Span::styled(format_bits(star.upload_bps), BOLD),
        Span::styled(
            format!(
                "   {}, up {}",
                star.model,
                format_eta(Some(star.uptime_seconds))
            ),
            DIM,
        ),
    ])
}

fn facts_line(star: &Starlink) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    let mut fact = |label: &str, value: String, bad: bool| {
        spans.push(Span::styled(format!("{label} "), DIM));
        let style = if bad { WARN } else { Style::new() };
        spans.push(Span::styled(format!("{value}  "), style));
    };
    let latency = star.latency_ms;
    fact(
        "ping",
        format_ms(latency),
        latency.is_some_and(|ms| ms > 150.0),
    );
    fact(
        "lost",
        format!("{:.1}%", star.loss * 100.0),
        star.loss > 0.05,
    );
    let outages = &star.outages;
    fact(
        "outages",
        match outages.count {
            0 => "none today".into(),
            count => format!("{count} today ({})", format_lasted(outages.seconds as f64)),
        },
        false,
    );
    fact(
        "sky",
        format!(
            "{}, {:.2}% blocked",
            verdict(star.obstructed),
            star.obstructed * 100.0
        ),
        star.obstructed > 0.04 || star.obstructed_now,
    );
    if let Some(watts) = star.power_watts {
        fact("power", format!("{watts:.0} W"), false);
    }
    Line::from(spans)
}

/* ------------------------------------------------------------------------ */
/* Charts                                                                   */
/* ------------------------------------------------------------------------ */

fn draw_charts(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let window = app.star.window;
    let Some(history) = &app.star.history else {
        let text = Paragraph::new(Span::styled(" Loading…", DIM));
        let title = format!(" Speed, last {} ", window.label());
        return frame.render_widget(text.block(panel(title)), area);
    };
    let count = if area.height >= 30 {
        3
    } else if area.height >= 18 {
        2
    } else {
        1
    };
    let mut rows = vec![
        Constraint::Fill(3),
        Constraint::Fill(2),
        Constraint::Fill(2),
    ];
    rows.truncate(count);
    let areas = Layout::vertical(rows).split(area);
    let whole = |values: &[Option<u64>]| {
        let values = values.iter().enumerate();
        let known = values.filter_map(|(at, value)| Some((at as f64, (*value)? as f64)));
        known.collect::<Vec<_>>()
    };
    let small = |values: &[Option<f32>]| {
        let values = values.iter().enumerate();
        let known = values.filter_map(|(at, value)| Some((at as f64, f64::from((*value)?))));
        known.collect::<Vec<_>>()
    };
    let totals = &history.totals;
    let title = Line::from(vec![
        Span::raw(format!(" Speed, last {}  ", window.label())),
        Span::styled("↓ ", Style::new().fg(DOWN)),
        Span::styled(format!("{}  ", format_bytes(totals.downloaded)), DIM),
        Span::styled("↑ ", Style::new().fg(UP)),
        Span::styled(format!("{} ", format_bytes(totals.uploaded)), DIM),
    ]);
    chart(
        frame,
        areas[0],
        history,
        title,
        &[
            (DOWN, whole(&history.download_bps)),
            (UP, whole(&history.upload_bps)),
        ],
        1e6,
        |value| format_bits(value as u64),
    );
    if count > 1 {
        let average = totals.average_latency_ms.map(f64::from);
        chart(
            frame,
            areas[1],
            history,
            Line::from(format!(
                " Highest ping ({} on average) ",
                format_ms(average)
            )),
            &[(Color::Magenta, small(&history.latency_ms))],
            50.0,
            |value| format!("{value:.0} ms"),
        );
    }
    if count > 2 {
        let through = totals.success.unwrap_or(1.0) * 100.0;
        chart(
            frame,
            areas[2],
            history,
            Line::from(format!(" Lost pings ({through:.2}% got through) ")),
            &[(Color::Yellow, small(&history.loss))],
            0.05,
            |value| format!("{:.0}%", value * 100.0),
        );
    }
}

fn chart(
    frame: &mut Frame<'_>,
    area: Rect,
    history: &History,
    title: Line<'static>,
    lines: &[(Color, Vec<(f64, f64)>)],
    floor: f64,
    format: impl Fn(f64) -> String,
) {
    let highest = lines
        .iter()
        .flat_map(|(_, points)| points)
        .fold(floor, |top, (_, value)| top.max(*value));
    let count = history.download_bps.len().max(2);
    let datasets = lines
        .iter()
        .map(|(color, points)| {
            Dataset::default()
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::new().fg(*color))
                .data(points)
        })
        .collect();
    let pattern = if history.step >= 3600 {
        "%a %d"
    } else {
        "%H:%M"
    };
    let time = |place: usize| {
        let at = history.start + (place as u64 * history.step) as i64;
        DateTime::from_timestamp(at, 0).map_or_else(String::new, |at| {
            at.with_timezone(&Local).format(pattern).to_string()
        })
    };
    let chart = Chart::new(datasets)
        .block(panel(title))
        .legend_position(None)
        .x_axis(
            Axis::default()
                .bounds([0.0, count as f64 - 1.0])
                .labels([time(0), time(count / 2), "now".into()])
                .style(DIM),
        )
        .y_axis(
            Axis::default()
                .bounds([0.0, highest])
                .labels(["0".to_string(), format(highest / 2.0), format(highest)])
                .style(DIM),
        );
    frame.render_widget(chart, area);
}

/* ------------------------------------------------------------------------ */
/* Panes                                                                    */
/* ------------------------------------------------------------------------ */

/// The names of the panes with the current one lit.
fn pane_title(app: &App) -> Line<'static> {
    let mut spans = vec![Span::raw(" ")];
    for pane in StarPane::ALL {
        let style = if pane == app.star.pane { BOLD } else { DIM };
        spans.push(Span::styled(format!("{} ", pane.title()), style));
    }
    Line::from(spans)
}

fn nothing(frame: &mut Frame<'_>, area: Rect, app: &App, text: &str) {
    let text = match &app.star.error {
        Some(error) => Span::styled(format!(" {error}"), WARN),
        None => Span::styled(format!(" {text}"), DIM),
    };
    let text = Paragraph::new(text).wrap(Wrap { trim: true });
    frame.render_widget(text.block(panel(pane_title(app))), area);
}

fn draw_devices(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let Some(network) = &app.star.network else {
        return nothing(frame, area, app, "Asking the router…");
    };
    let nodes = network
        .nodes
        .iter()
        .map(|node| {
            let link = match (node.online, node.main, node.link.as_str()) {
                (false, ..) => "not connected".to_string(),
                (_, true, _) => format!("{} devices", node.devices),
                (_, _, "wired") => format!("wired, {} devices", node.devices),
                (_, _, link) => format!("over {link}, {} devices", node.devices),
            };
            Line::from(vec![
                Span::styled(if node.main { " ◆ " } else { "  └ ◇ " }, DIM),
                Span::styled(node.name.clone(), BOLD),
                Span::styled(format!("  {}, {link}", node.hardware), DIM),
            ])
        })
        .collect::<Vec<_>>();
    let [mesh, list] = Layout::vertical([
        Constraint::Length((nodes.len() as u16 + 2).min(area.height / 2)),
        Constraint::Min(0),
    ])
    .areas(area);
    frame.render_widget(Paragraph::new(nodes).block(panel(" Mesh ")), mesh);
    // Names matter more than addresses where there isn't room for both.
    let roomy = list.width >= 90;
    let rows = network
        .devices
        .iter()
        .map(|device| {
            let (down, up) = speeds(device);
            let name = if device.this_machine {
                format!("{} (here)", device.name)
            } else {
                device.name.clone()
            };
            let weak = device.bars.is_some_and(|bars| bars <= 1);
            let mut cells = vec![
                Cell::from(bars(device.bars)).style(if weak { WARN } else { OK }),
                Cell::from(name),
                Cell::from(down),
                Cell::from(up),
                Cell::from(device.link.clone()).style(DIM),
                Cell::from(device.node.clone()).style(DIM),
            ];
            if roomy {
                cells.push(Cell::from(device.ip.clone()).style(DIM));
            }
            Row::new(cells)
        })
        .collect();
    let columns = if roomy { 7 } else { 6 };
    render_table(
        frame,
        list,
        panel(pane_title(app)),
        &["", "Name", "↓", "↑", "Link", "Node", "Address"][..columns],
        &[
            Constraint::Length(4),
            Constraint::Fill(2),
            Constraint::Length(10),
            Constraint::Length(10),
            Constraint::Length(7),
            Constraint::Fill(1),
            Constraint::Length(15),
        ][..columns],
        rows,
        Some(app.selected(Tab::Starlink)),
    );
}

fn draw_events(frame: &mut Frame<'_>, area: Rect, app: &App) {
    if app.star.events.is_none() {
        return nothing(frame, area, app, "Asking the dish and router…");
    }
    let rows = app
        .star
        .shown_events()
        .map(|event| {
            let at = DateTime::from_timestamp(event.at, 0).unwrap_or_default();
            let at = at.with_timezone(&Local).format("%a %d %b %H:%M");
            let lasted = event
                .seconds
                .filter(|seconds| event.outage || *seconds > 1.0);
            Row::new(vec![
                Cell::from(at.to_string()).style(DIM),
                Cell::from(event_title(event)).style(severity_text(&event.severity)),
                Cell::from(lasted.map_or_else(String::new, format_lasted)),
            ])
        })
        .collect::<Vec<_>>();
    if rows.is_empty() {
        return nothing(frame, area, app, "Nothing to report");
    }
    render_table(
        frame,
        area,
        panel(pane_title(app)),
        &["When", "What", "Lasted"],
        &[
            Constraint::Length(16),
            Constraint::Fill(1),
            Constraint::Length(9),
        ],
        rows,
        Some(app.selected(Tab::Starlink)),
    );
}

fn severity_text(name: &str) -> Style {
    match name {
        "info" => Style::new(),
        other => severity(other),
    }
}

fn draw_sky(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let star = &app.snapshot.starlink;
    let Some(sky) = &app.star.sky else {
        return nothing(frame, area, app, "Asking the dish…");
    };
    let block = panel(pane_title(app));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [map, text] = Layout::vertical([Constraint::Min(4), Constraint::Length(5)]).areas(inner);

    let middle = (f64::from(sky.size) - 1.0) / 2.0;
    let (mut clear, mut blocked) = (Vec::new(), Vec::new());
    for (at, cell) in sky.cells.bytes().enumerate() {
        let size = sky.size as usize;
        let x = ((at % size) as f64 - middle) / middle;
        let y = (middle - (at / size) as f64) / middle;
        match cell {
            b'.' => {}
            b'0'..=b'4' => blocked.push((x, y)),
            _ => clear.push((x, y)),
        }
    }
    let aim = &star.alignment;
    let turn = if sky.north_up { 0.0 } else { aim.azimuth };
    let spot = |azimuth: f64, elevation: f64| {
        let angle = (azimuth - turn).to_radians();
        let radius = ((90.0 - elevation) / sky.reach).min(1.0);
        (angle.sin() * radius, angle.cos() * radius)
    };
    // Terminal cells are about twice as tall as wide.
    let ratio = f64::from(map.width) / (f64::from(map.height) * 2.0).max(1.0);
    let (across, up) = if ratio >= 1.0 {
        (1.15 * ratio, 1.15)
    } else {
        (1.15, 1.15 / ratio.max(0.01))
    };
    let canvas = Canvas::default()
        .marker(Marker::Braille)
        .x_bounds([-across, across])
        .y_bounds([-up, up])
        .paint(|context| {
            context.draw(&Points::new(&clear, Color::Blue));
            context.layer();
            context.draw(&Points::new(&blocked, Color::Red));
            context.draw(&Circle {
                x: 0.0,
                y: 0.0,
                radius: 1.0,
                color: Color::DarkGray,
            });
            context.layer();
            for (name, azimuth) in [("N", 0.0_f64), ("E", 90.0), ("S", 180.0), ("W", 270.0)] {
                let angle = (azimuth - turn).to_radians();
                context.print(angle.sin() * 1.08, angle.cos() * 1.08, name);
            }
            if aim.desired_elevation > 0.0 {
                let (x, y) = spot(aim.desired_azimuth, aim.desired_elevation);
                context.print(x, y, Span::styled("○", BOLD));
            }
            if aim.elevation > 0.0 {
                let (x, y) = spot(aim.azimuth, aim.elevation);
                context.print(x, y, Span::styled("●", BOLD));
            }
        });
    frame.render_widget(canvas, map);
    let lines = vec![
        Line::from(vec![
            Span::styled("⣿ ", Style::new().fg(Color::Blue)),
            Span::raw("clear  "),
            Span::styled("⣿ ", Style::new().fg(Color::Red)),
            Span::raw("blocked  "),
            Span::styled("● ", BOLD),
            Span::raw("points here  "),
            Span::styled("○ ", BOLD),
            Span::raw("best direction"),
        ]),
        kv(
            "Blocked",
            8,
            format!("{:.2}% of the time", star.obstructed * 100.0),
        ),
        kv("Aim", 8, aim_advice(aim)),
        kv(
            "Watched",
            8,
            format!("the sky for {}", format_eta(Some(star.obstruction_seconds))),
        ),
    ];
    let lines = Paragraph::new(lines).wrap(Wrap { trim: true });
    frame.render_widget(lines, text);
}
