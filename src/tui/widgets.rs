//! Small shared pieces for drawing: colours, panels, key/value lines,
//! scrolling tables, and popups.

use ratatui::{
    Frame,
    layout::{Constraint, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Row, Table, TableState},
};

use crate::api::{DownloadItem, DownloadStatus};

pub const ACCENT: Color = Color::Cyan;
pub const DIM: Style = Style::new().fg(Color::DarkGray);
pub const OK: Style = Style::new().fg(Color::Green);
pub const WARN: Style = Style::new().fg(Color::Yellow);
pub const ERROR: Style = Style::new().fg(Color::Red);
pub const BOLD: Style = Style::new().add_modifier(Modifier::BOLD);
pub const SELECTED: Style = Style::new()
    .bg(Color::DarkGray)
    .add_modifier(Modifier::BOLD);
pub const HEADER: Style = Style::new().fg(ACCENT).add_modifier(Modifier::BOLD);

pub fn panel<'a>(title: impl Into<Line<'a>>) -> Block<'a> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(DIM)
        .title(title.into().style(BOLD))
}

/// A dimmed label followed by a value, labels padded to `width`.
pub fn kv<'a>(label: &str, width: usize, value: impl Into<Span<'a>>) -> Line<'a> {
    Line::from(vec![
        Span::styled(format!("{label:<width$} "), DIM),
        value.into(),
    ])
}

pub fn or_dash(value: Option<&str>) -> String {
    match value.map(str::trim) {
        Some(value) if !value.is_empty() => value.to_string(),
        _ => "-".into(),
    }
}

pub fn list_or_dash(values: &[String]) -> String {
    if values.is_empty() {
        "-".into()
    } else {
        values.join(", ")
    }
}

pub fn yes_no(value: bool) -> Span<'static> {
    if value {
        Span::styled("yes", OK)
    } else {
        Span::styled("no", DIM)
    }
}

/// A table that scrolls to keep `selected` visible.
pub fn render_table<'a>(
    frame: &mut Frame<'_>,
    area: Rect,
    block: Block<'a>,
    header: &[&'a str],
    widths: &[Constraint],
    rows: Vec<Row<'a>>,
    selected: Option<usize>,
) {
    let empty = rows.is_empty();
    let table = Table::new(rows, widths.to_vec())
        .header(Row::new(header.to_vec()).style(HEADER))
        .row_highlight_style(SELECTED)
        .block(block);
    let mut state = TableState::default().with_selected(selected.filter(|_| !empty));
    frame.render_stateful_widget(table, area, &mut state);
}

/// A rectangle of at most `width`×`height`, centred in `area`.
pub fn popup(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width.saturating_sub(2));
    let height = height.min(area.height.saturating_sub(2));
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

/// `key description` pairs for the footer and help.
pub fn key_hints<'a>(keys: &[(&'a str, &'a str)]) -> Vec<Span<'a>> {
    keys.iter()
        .flat_map(|(key, what)| {
            [
                Span::styled(*key, Style::new().fg(ACCENT)),
                Span::raw(format!(" {what}  ")),
            ]
        })
        .collect()
}

/// What the queue calls a download: `held` when the batch scheduler paused it.
pub fn status_word(item: &DownloadItem) -> &'static str {
    if item.queue_held {
        "held"
    } else {
        item.status.as_str()
    }
}

pub fn status_style(item: &DownloadItem) -> Style {
    if item.queue_held {
        return DIM;
    }
    match item.status {
        DownloadStatus::Active => OK,
        DownloadStatus::Waiting => Style::new().fg(ACCENT),
        DownloadStatus::Paused => WARN,
        DownloadStatus::Complete => OK,
        DownloadStatus::Error => ERROR,
        DownloadStatus::Removed | DownloadStatus::Unknown => DIM,
    }
}

pub fn batch_label(batch: Option<u32>) -> String {
    batch.map_or_else(|| "-".into(), |batch| batch.to_string())
}
