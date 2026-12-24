//! Drawing the open dialog over the main view.

use ratatui::{
    Frame,
    layout::{Constraint, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Clear, Paragraph, Wrap},
};

use crate::{
    api::{FilenameSource, PairVia},
    routing,
    tui::{
        app::App,
        forms::{Form, Input},
        keys::{FORM_KEYS, GLOBAL_KEYS},
        modal::{CancelChoice, Confirm, Modal, ModalState, NameChoice, Search, SyncChoice},
        servers::{ServerList, ServerRow},
        widgets::{ACCENT, BOLD, DIM, ERROR, OK, WARN, key_hints, panel, popup},
    },
    units::format_bytes,
    web::pairing,
};

const WIDTH: u16 = 76;

pub fn draw(frame: &mut Frame<'_>, area: Rect, app: &App, state: &ModalState) {
    match &state.modal {
        Modal::Form(form) => draw_form(frame, area, app, state, form),
        Modal::ChooseName(choice) => draw_name_choice(frame, area, app, state, choice),
        Modal::Cancel(choice) => draw_cancel(frame, area, state, choice),
        Modal::Confirm(confirm) => draw_confirm(frame, area, confirm),
        Modal::Search(search) => draw_search(frame, area, search),
        Modal::Pair(via) => draw_pair(frame, area, app, *via),
        Modal::Sync(choice) => draw_sync(frame, area, app, state, choice),
        Modal::Servers(list) => draw_servers(frame, area, app, list),
        Modal::Files(choice) => super::torrents::draw_files(frame, area, app, choice),
        Modal::Preferences(list) => super::torrents::draw_preferences(frame, area, state, list),
        Modal::Remove {
            name, delete_files, ..
        } => draw_remove(frame, area, state, name, *delete_files),
        Modal::Help => draw_help(frame, area, app),
    }
}

/// Clear a popup, draw its frame, and return the padded inside.
fn frame_popup(frame: &mut Frame<'_>, area: Rect, title: String, height: u16) -> Rect {
    let rect = popup(area, WIDTH, height + 2);
    let block = panel(format!(" {title} ")).border_style(Style::new().fg(ACCENT));
    let inner = block.inner(rect).inner(Margin::new(1, 0));
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    inner
}

/// Rows a greedily word-wrapped `text` needs at `width` columns.
fn wrapped_height(text: &str, width: u16) -> u16 {
    let width = usize::from(width.max(1));
    let mut rows = 1;
    let mut column = 0;
    for word in text.split_whitespace() {
        let len = word.chars().count();
        if column > 0 && column + 1 + len > width {
            rows += 1;
            column = 0;
        }
        column += if column > 0 { 1 } else { 0 } + len;
    }
    rows
}

fn inner_width() -> u16 {
    WIDTH - 4
}

/// The busy marker, the daemon's error, or the dialog's keys.
fn footer<'a>(state: &ModalState, keys: &[(&'a str, &'a str)]) -> Line<'a> {
    if state.busy {
        Line::from(Span::styled("Working…", WARN))
    } else {
        Line::from(key_hints(keys)).style(DIM)
    }
}

fn error_height(state: &ModalState) -> u16 {
    state
        .error
        .as_deref()
        .map_or(0, |error| wrapped_height(error, inner_width()))
}

fn error_paragraph(state: &ModalState) -> Paragraph<'_> {
    Paragraph::new(Span::styled(state.error.clone().unwrap_or_default(), ERROR))
        .wrap(Wrap { trim: true })
}

fn draw_form(frame: &mut Frame<'_>, area: Rect, app: &App, state: &ModalState, form: &Form) {
    let width = inner_width();
    // Show a field's problem once it has text or the user tried to save.
    let invalid = form.submit(&app.snapshot).err();
    let problem = invalid
        .as_ref()
        .filter(|invalid| form.attempted || !form.text(invalid.field).is_empty());
    let preview = invalid.is_none().then(|| form.preview()).flatten();
    let message_height = |index: usize| match problem {
        Some(problem) if problem.field == index => wrapped_height(&problem.message, width - 2),
        _ => 1,
    };

    let mut constraints = vec![
        Constraint::Length(wrapped_height(form.intro(), width)),
        Constraint::Length(1),
    ];
    for index in 0..form.fields.len() {
        constraints.extend([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(message_height(index)),
        ]);
    }
    constraints.extend([
        Constraint::Length(preview.as_deref().map_or(1, |p| wrapped_height(p, width))),
        Constraint::Length(error_height(state)),
        Constraint::Length(1),
    ]);
    let height = constraints
        .iter()
        .map(|constraint| match constraint {
            Constraint::Length(rows) => *rows,
            _ => 0,
        })
        .sum();
    let inner = frame_popup(frame, area, form.title(), height);
    let rows = Layout::vertical(constraints).split(inner);

    frame.render_widget(
        Paragraph::new(Span::styled(form.intro(), DIM)).wrap(Wrap { trim: true }),
        rows[0],
    );
    for (index, field) in form.fields.iter().enumerate() {
        let [label, value, message] = [
            rows[2 + index * 3],
            rows[3 + index * 3],
            rows[4 + index * 3],
        ];
        let focused = index == form.focus && !state.busy;
        let active = Style::new().fg(ACCENT).add_modifier(Modifier::BOLD);
        frame.render_widget(
            Span::styled(field.label, if focused { active } else { DIM }),
            label,
        );
        let marker = if focused { "› " } else { "  " };
        frame.render_widget(Span::styled(marker, Style::new().fg(ACCENT)), value);
        let value = Rect {
            x: value.x + 2,
            width: value.width.saturating_sub(2),
            ..value
        };
        match &field.input {
            Input::Text(input) => input.render(frame, value, focused, field.placeholder),
            Input::Choice { options, selected } => {
                let spans: Vec<Span> = options
                    .iter()
                    .enumerate()
                    .map(|(option, name)| match option == *selected {
                        true => {
                            Span::styled(format!("[{name}]"), if focused { active } else { BOLD })
                        }
                        false => Span::styled(format!(" {name} "), DIM),
                    })
                    .collect();
                frame.render_widget(Line::from(spans), value);
            }
        }
        if let Some(problem) = problem.filter(|problem| problem.field == index) {
            let message = Rect {
                x: message.x + 2,
                width: message.width.saturating_sub(2),
                ..message
            };
            frame.render_widget(
                Paragraph::new(Span::styled(problem.message.clone(), ERROR))
                    .wrap(Wrap { trim: true }),
                message,
            );
        }
    }
    if let Some(preview) = preview {
        frame.render_widget(
            Paragraph::new(Span::styled(preview, OK)).wrap(Wrap { trim: true }),
            rows[rows.len() - 3],
        );
    }
    frame.render_widget(error_paragraph(state), rows[rows.len() - 2]);
    let keys: &[(&str, &str)] = if form.fields.len() > 1 {
        &[("enter", "save"), ("tab", "next field"), ("esc", "cancel")]
    } else {
        &[("enter", "save"), ("esc", "cancel")]
    };
    frame.render_widget(footer(state, keys), rows[rows.len() - 1]);
}

fn draw_name_choice(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    state: &ModalState,
    choice: &NameChoice,
) {
    let resolved = &choice.resolved;
    let candidates = resolved.candidates.len() as u16;
    let warning = resolved
        .warning
        .as_deref()
        .map_or(0, |w| wrapped_height(w, inner_width()));
    let error = error_height(state);
    let height = 2 + candidates + 1 + 1 + 2 + warning + error + 1;
    let inner = frame_popup(frame, area, "Choose a file name".into(), height);
    let rows = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(candidates + 1),
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(warning),
        Constraint::Length(error),
        Constraint::Length(1),
    ])
    .split(inner);

    frame.render_widget(
        Paragraph::new(Span::styled(
            "The server suggests a different name than the link. Pick one, or type your own.",
            DIM,
        ))
        .wrap(Wrap { trim: true }),
        rows[0],
    );
    let radio = |selected: bool| {
        if selected {
            Span::styled("(•) ", Style::new().fg(ACCENT))
        } else {
            Span::styled("( ) ", DIM)
        }
    };
    let list =
        Layout::vertical(vec![Constraint::Length(1); usize::from(candidates) + 1]).split(rows[1]);
    for (index, candidate) in resolved.candidates.iter().enumerate() {
        let source = match candidate.source {
            FilenameSource::Server => "from the server",
            FilenameSource::Redirect => "after redirects",
            FilenameSource::Url => "from the link",
            FilenameSource::Magnet => "magnet name",
        };
        let selected = index == choice.selected;
        frame.render_widget(
            Line::from(vec![
                radio(selected),
                Span::styled(
                    candidate.name.clone(),
                    if selected { BOLD } else { Style::new() },
                ),
                Span::styled(format!("  {source}"), DIM),
            ]),
            list[index],
        );
    }
    let custom_row = list[list.len() - 1];
    frame.render_widget(
        Line::from(vec![radio(choice.is_custom()), Span::raw("Custom: ")]),
        custom_row,
    );
    let input = Rect {
        x: custom_row.x + 12,
        width: custom_row.width.saturating_sub(12),
        ..custom_row
    };
    choice.custom.render(
        frame,
        input,
        choice.is_custom() && !state.busy,
        resolved.suggested_name(),
    );

    let routing = &app.snapshot.routing;
    let mut destination = match choice.filename() {
        Ok(name) => {
            let route = routing::route(&routing.default_download_dir, &routing.rules, name);
            vec![Line::from(vec![
                Span::styled("Saves to ", DIM),
                Span::styled(route.directory.join(name).display().to_string(), OK),
            ])]
        }
        Err(_) if choice.custom.value().is_empty() => {
            vec![Line::from(Span::styled("Type a file name", DIM))]
        }
        Err(message) => vec![Line::from(Span::styled(message, ERROR))],
    };
    let mut details = Vec::new();
    if let Some(bytes) = resolved.total_bytes {
        details.push(format!("Size {}", format_bytes(bytes)));
    }
    if let Some(batch) = choice.add.batch {
        details.push(format!("batch {batch}"));
    }
    if !details.is_empty() {
        destination.push(Line::from(Span::styled(details.join(" · "), DIM)));
    }
    frame.render_widget(Paragraph::new(Text::from(destination)), rows[3]);
    if let Some(warning) = &resolved.warning {
        frame.render_widget(
            Paragraph::new(Span::styled(warning.clone(), WARN)).wrap(Wrap { trim: true }),
            rows[4],
        );
    }
    frame.render_widget(error_paragraph(state), rows[5]);
    frame.render_widget(
        footer(
            state,
            &[("↑/↓", "choose"), ("enter", "add"), ("esc", "back")],
        ),
        rows[6],
    );
}

fn draw_cancel(frame: &mut Frame<'_>, area: Rect, state: &ModalState, choice: &CancelChoice) {
    let error = error_height(state);
    let inner = frame_popup(frame, area, "Cancel download".into(), 7 + error);
    let option = |selected: bool, text: &'static str| {
        Line::from(vec![
            if selected {
                Span::styled("(•) ", Style::new().fg(ACCENT))
            } else {
                Span::styled("( ) ", DIM)
            },
            Span::styled(text, if selected { BOLD } else { Style::new() }),
        ])
    };
    let lines = vec![
        Line::from(vec![
            Span::raw("Stop "),
            Span::styled(choice.name.clone(), BOLD),
            Span::raw("?"),
        ]),
        Line::default(),
        option(!choice.delete_files, "Keep the partial file"),
        option(choice.delete_files, "Delete the partial file"),
        Line::from(vec![
            Span::styled(
                if choice.remember { "[x] " } else { "[ ] " },
                Style::new().fg(ACCENT),
            ),
            Span::raw("Remember this choice"),
        ]),
        Line::default(),
    ];
    let [body, error_area, keys] = Layout::vertical([
        Constraint::Length(6),
        Constraint::Length(error),
        Constraint::Length(1),
    ])
    .areas(inner);
    frame.render_widget(Paragraph::new(Text::from(lines)), body);
    frame.render_widget(error_paragraph(state), error_area);
    frame.render_widget(
        footer(
            state,
            &[
                ("↑/↓", "choose"),
                ("space", "remember"),
                ("enter", "cancel download"),
                ("esc", "back"),
            ],
        ),
        keys,
    );
}

fn draw_servers(frame: &mut Frame<'_>, area: Rect, app: &App, list: &ServerList) {
    let rows = app.server_rows(list);
    let inner = frame_popup(frame, area, "Servers".into(), rows.len() as u16 + 5);
    let mut lines = vec![
        Line::from(Span::styled("Manage another AriaTUI from here.", DIM)),
        Line::default(),
    ];
    for (index, row) in rows.iter().enumerate() {
        let (name, note, open) = match row {
            ServerRow::ThisMachine => (
                "This machine".to_string(),
                String::new(),
                app.server().is_none(),
            ),
            ServerRow::Saved(server) => (
                server.name.clone(),
                server.url.clone(),
                app.server() == Some(server),
            ),
            ServerRow::Found(server) => (
                server.name.clone(),
                "found on your tailnet".to_string(),
                false,
            ),
        };
        let selected = index == list.selected;
        lines.push(Line::from(vec![
            Span::styled(if selected { "› " } else { "  " }, Style::new().fg(ACCENT)),
            Span::styled(if open { "● " } else { "  " }, OK),
            Span::styled(
                format!("{name:<24} "),
                if selected { BOLD } else { Style::new() },
            ),
            Span::styled(note, DIM),
        ]));
    }
    lines.push(Line::from(Span::styled(
        if list.found.is_none() {
            "  Looking for others…"
        } else {
            ""
        },
        DIM,
    )));
    let mut keys = vec![("enter", "open"), ("a", "add")];
    if matches!(rows.get(list.selected), Some(ServerRow::Saved(_))) {
        keys.push(("x", "remove"));
    }
    keys.push(("esc", "close"));
    lines.push(Line::default());
    lines.push(Line::from(key_hints(&keys)).style(DIM));
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

fn draw_remove(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &ModalState,
    name: &str,
    delete_files: bool,
) {
    let error = error_height(state);
    let inner = frame_popup(frame, area, "Remove torrent".into(), 6 + error);
    let option = |selected: bool, text: &'static str| {
        Line::from(vec![
            Span::styled(
                if selected { "(•) " } else { "( ) " },
                if selected {
                    Style::new().fg(ACCENT)
                } else {
                    DIM
                },
            ),
            Span::styled(text, if selected { BOLD } else { Style::new() }),
        ])
    };
    let [body, error_area, keys] = Layout::vertical([
        Constraint::Length(5),
        Constraint::Length(error),
        Constraint::Length(1),
    ])
    .areas(inner);
    let lines = vec![
        Line::from(Span::styled(name.to_string(), BOLD)),
        Line::default(),
        option(!delete_files, "Keep the files"),
        option(delete_files, "Delete the files too; this can't be undone"),
    ];
    frame.render_widget(Paragraph::new(Text::from(lines)), body);
    frame.render_widget(error_paragraph(state), error_area);
    frame.render_widget(
        footer(
            state,
            &[("↑/↓", "choose"), ("enter", "remove"), ("esc", "back")],
        ),
        keys,
    );
}

fn draw_confirm(frame: &mut Frame<'_>, area: Rect, confirm: &Confirm) {
    let message = wrapped_height(&confirm.message, inner_width());
    let inner = frame_popup(frame, area, confirm.title.into(), message + 2);
    let [body, _, keys] = Layout::vertical([
        Constraint::Length(message),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    frame.render_widget(
        Paragraph::new(confirm.message.as_str()).wrap(Wrap { trim: true }),
        body,
    );
    frame.render_widget(
        Line::from(key_hints(&[("y/enter", "yes"), ("n/esc", "no")])).style(DIM),
        keys,
    );
}

fn draw_search(frame: &mut Frame<'_>, area: Rect, search: &Search) {
    let width = WIDTH.min(area.width.saturating_sub(2));
    let rect = Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.bottom().saturating_sub(5),
        width,
        height: 3.min(area.height),
    };
    let block = panel(format!(" Search {} ", search.tab.title()))
        .border_style(Style::new().fg(ACCENT))
        .title_bottom(Line::from(Span::styled(" enter keep · esc clear ", DIM)));
    let inner = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.render_widget(block, rect);
    search
        .input
        .render(frame, inner, true, "name, path, link, hash, or error");
}

fn draw_pair(frame: &mut Frame<'_>, area: Rect, app: &App, via: PairVia) {
    let route = pairing::route(&app.snapshot.web_ui, via);
    let mut lines = vec![Line::from(
        PairVia::ALL
            .iter()
            .flat_map(|each| {
                let style = if *each == via {
                    Style::new().fg(ACCENT).add_modifier(Modifier::BOLD)
                } else {
                    DIM
                };
                let label = match *each == via {
                    true => format!("[{}]", each.label()),
                    false => format!(" {} ", each.label()),
                };
                [Span::styled(label, style), Span::raw("  ")]
            })
            .collect::<Vec<_>>(),
    )];
    let mut keys = vec![("←/→", "change"), ("esc", "close")];
    let code = route
        .link
        .as_deref()
        .and_then(|link| pairing::qr(link).ok());
    if let Some(modules) = code {
        let rows = pairing::qr_text(&modules);
        // Tabs, address, keys, and the frame around them.
        if rows.len() + 5 > usize::from(area.height) {
            let text = "Make the terminal taller to fit the QR code.";
            lines.push(Line::from(Span::styled(text, WARN)));
        } else {
            let style = Style::new().fg(Color::Black).bg(Color::Rgb(255, 255, 255));
            lines.extend(
                rows.into_iter()
                    .map(|row| Line::from(Span::styled(row, style)).centered()),
            );
        }
        lines.push(Line::from(vec![
            Span::styled("Scan with your phone  ", DIM),
            Span::raw(route.url.clone().unwrap_or_default()),
        ]));
    } else {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            route.problem.clone().unwrap_or_default(),
            WARN,
        )));
        if let Some(fix) = &route.fix {
            lines.push(Line::from(vec![
                Span::styled("f", Style::new().fg(ACCENT)),
                Span::raw(format!("  {}", fix.label)),
            ]));
            keys.insert(1, ("f", "fix"));
        }
        lines.push(Line::default());
    }
    lines.push(Line::from(key_hints(&keys)).style(DIM));
    let height = lines
        .iter()
        .map(|line| match line.width() as u16 > inner_width() {
            true => wrapped_height(&line.to_string(), inner_width()),
            false => 1,
        })
        .sum();
    let inner = frame_popup(frame, area, "Pair a phone".into(), height);
    frame.render_widget(
        Paragraph::new(Text::from(lines)).wrap(Wrap { trim: false }),
        inner,
    );
}

fn draw_sync(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    state: &ModalState,
    choice: &SyncChoice,
) {
    let source = app.snapshot.scheduler.source.as_ref();
    let tab = |label: &str, on: bool| match on {
        true => Span::styled(
            format!("[{label}]  "),
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
        ),
        false => Span::styled(format!(" {label}   "), DIM),
    };
    let mut lines = vec![
        Line::from(vec![
            tab("Take from", !choice.push),
            tab("Send to", choice.push),
        ]),
        Line::default(),
    ];
    for (index, machine) in choice.machines.iter().enumerate() {
        let selected = index == choice.selected;
        let note = if source.is_some_and(|source| source.device_id == machine.device_id) {
            "  this machine follows it"
        } else if machine.follows_this {
            "  follows this machine"
        } else {
            ""
        };
        lines.push(Line::from(vec![
            Span::styled(if selected { "› " } else { "  " }, Style::new().fg(ACCENT)),
            Span::styled(
                machine.name.clone(),
                if selected { BOLD } else { Style::new() },
            ),
            Span::styled(note, DIM),
        ]));
    }
    if choice.machines.is_empty() {
        let text = match state.busy {
            true => "Looking for your machines on the tailnet…",
            false => "None found on your tailnet. Press a to enter an address.",
        };
        lines.push(Line::from(Span::styled(text, DIM)));
    }
    lines.push(Line::default());
    let error = error_height(state);
    let height = lines.len() as u16 + error + 1;
    let inner = frame_popup(frame, area, "Sync schedule".into(), height);
    let [body, error_area, keys] = Layout::vertical([
        Constraint::Length(lines.len() as u16),
        Constraint::Length(error),
        Constraint::Length(1),
    ])
    .areas(inner);
    frame.render_widget(Paragraph::new(Text::from(lines)), body);
    frame.render_widget(error_paragraph(state), error_area);
    let mut hints = vec![
        ("enter", "keep in sync"),
        ("c", "copy once"),
        ("←/→", "direction"),
    ];
    if source.is_some() {
        hints.push(("x", "stop"));
    }
    hints.push(("a", "address"));
    frame.render_widget(footer(state, &hints), keys);
}

fn draw_help(frame: &mut Frame<'_>, area: Rect, app: &App) {
    fn section(title: String, keys: &[(&'static str, &'static str)]) -> Vec<Line<'static>> {
        let mut lines = vec![Line::from(Span::styled(
            title,
            Style::new().fg(ACCENT).add_modifier(Modifier::BOLD),
        ))];
        lines.extend(keys.iter().map(|(key, what)| {
            Line::from(vec![
                Span::styled(format!("  {key:<26}"), BOLD),
                Span::raw(*what),
            ])
        }));
        lines.push(Line::default());
        lines
    }
    let mut lines = section(format!("{} tab", app.tab.title()), app.keys());
    lines.extend(section("Everywhere".into(), GLOBAL_KEYS));
    lines.extend(section("In dialogs".into(), FORM_KEYS));
    lines.pop();
    let inner = frame_popup(frame, area, "Keys".into(), lines.len() as u16);
    frame.render_widget(Paragraph::new(Text::from(lines)), inner);
}

#[cfg(test)]
mod tests {
    use super::wrapped_height;

    #[test]
    fn wraps_on_word_boundaries() {
        assert_eq!(wrapped_height("", 10), 1);
        assert_eq!(wrapped_height("one two three", 13), 1);
        assert_eq!(wrapped_height("one two three", 12), 2);
        assert_eq!(wrapped_height("a b c d e f", 3), 3);
    }
}
