//! The Torrents tab while qBittorrent is in use: its list, the live details of
//! the selected torrent, and the file and settings dialogs.

use std::{
    collections::HashSet,
    time::{Duration, Instant},
};

use crossterm::event::{KeyCode, KeyEvent};
use serde_json::{Map, Value, json};

use super::{
    app::{App, Outgoing, ReplyTo},
    forms::FormKind,
    input::TextInput,
    keys::{QBT_KEYS, Tab},
    modal::{Confirm, Modal, ModalState},
};
use crate::{
    api::{Payload, QbtPatch, Request, SettingsPatch},
    qbt::model::{
        Preference, PreferenceGroup, QbtLink, QueuePlace, Torrent, TorrentAction, TorrentDetails,
        TorrentFile, TorrentState,
    },
    state::Limit,
};

const REFRESH: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Downloading,
    Seeding,
    Stopped,
    Active,
    Problems,
}

impl Filter {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Downloading,
        Self::Seeding,
        Self::Stopped,
        Self::Active,
        Self::Problems,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Downloading => "downloading",
            Self::Seeding => "seeding",
            Self::Stopped => "stopped",
            Self::Active => "active",
            Self::Problems => "problems",
        }
    }

    fn matches(self, torrent: &Torrent) -> bool {
        match self {
            Self::All => true,
            Self::Downloading => {
                torrent.state.wants_download() || torrent.state == TorrentState::Queued
            }
            Self::Seeding => matches!(
                torrent.state,
                TorrentState::Seeding | TorrentState::Idle | TorrentState::QueuedSeed
            ),
            Self::Stopped => torrent.state.is_stopped(),
            Self::Active => is_moving(torrent),
            Self::Problems => torrent.state.is_problem(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Activity,
    Newest,
    Name,
    Size,
    Speed,
    Ratio,
}

impl Sort {
    const ALL: [Self; 6] = [
        Self::Activity,
        Self::Newest,
        Self::Name,
        Self::Size,
        Self::Speed,
        Self::Ratio,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Activity => "activity",
            Self::Newest => "newest",
            Self::Name => "name",
            Self::Size => "size",
            Self::Speed => "speed",
            Self::Ratio => "ratio",
        }
    }
}

fn next<T: PartialEq + Copy>(all: &[T], now: T) -> T {
    let index = all.iter().position(|each| *each == now).unwrap_or(0);
    all[(index + 1) % all.len()]
}

fn is_moving(torrent: &Torrent) -> bool {
    torrent.download_speed_bps + torrent.upload_speed_bps > 0
}

/// The part of the details pane that is showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pane {
    Info,
    Files,
    Trackers,
    Peers,
}

impl Pane {
    pub const ALL: [Self; 4] = [Self::Info, Self::Files, Self::Trackers, Self::Peers];

    pub fn title(self) -> &'static str {
        match self {
            Self::Info => "Info",
            Self::Files => "Files",
            Self::Trackers => "Trackers",
            Self::Peers => "Peers",
        }
    }
}

#[derive(Debug)]
pub struct TorrentsView {
    pub search: String,
    pub filter: Filter,
    pub sort: Sort,
    pub pane: Pane,
    details: Option<TorrentDetails>,
    asked: Option<(String, Instant)>,
}

impl TorrentsView {
    /// Drop what belonged to one server; how the list looks stays.
    pub fn forget(&mut self) {
        self.details = None;
        self.asked = None;
    }
}

impl Default for TorrentsView {
    fn default() -> Self {
        Self {
            search: String::new(),
            filter: Filter::All,
            sort: Sort::Activity,
            pane: Pane::Info,
            details: None,
            asked: None,
        }
    }
}

/// One line of the file dialog: a folder, or a file by its index.
#[derive(Debug, Clone, PartialEq)]
pub struct FileRow {
    pub name: String,
    pub depth: usize,
    pub folder: Option<String>,
    /// Places in the details' file list.
    pub files: Vec<usize>,
}

#[derive(Debug)]
pub struct FileChoice {
    pub hash: String,
    pub name: String,
    pub selected: usize,
    pub closed: HashSet<String>,
}

#[derive(Debug)]
pub struct PreferenceList {
    pub groups: Vec<PreferenceGroup>,
    pub selected: usize,
    pub editing: Option<TextInput>,
}

impl PreferenceList {
    pub fn field(&self) -> Option<&Preference> {
        self.groups
            .iter()
            .flat_map(|group| &group.fields)
            .nth(self.selected)
    }

    fn len(&self) -> usize {
        self.groups.iter().map(|group| group.fields.len()).sum()
    }
}

/// How a setting reads in the list.
pub fn preference_text(field: &Preference) -> String {
    match field.kind.as_str() {
        "switch" if field.value == json!(true) => "on".into(),
        "switch" => "off".into(),
        "speed" => crate::units::format_limit(field.value.as_u64().filter(|bytes| *bytes > 0)),
        "choice" => field
            .options
            .iter()
            .find(|option| option.value == field.value)
            .map_or_else(|| field.value.to_string(), |option| option.label.clone()),
        _ if field.unlimited.is_some() && field.value.as_i64() == field.unlimited => {
            "no limit".into()
        }
        _ => {
            let value = match &field.value {
                Value::String(text) => text.replace('\n', ", "),
                other => other.to_string(),
            };
            format!("{value} {}", field.unit).trim_end().to_string()
        }
    }
}

/// The files as an indented tree, leaving out what's in closed folders.
pub fn file_rows(files: &[TorrentFile], closed: &HashSet<String>) -> Vec<FileRow> {
    let mut order = (0..files.len()).collect::<Vec<_>>();
    order.sort_by(|a, b| files[*a].path.cmp(&files[*b].path));
    let mut rows: Vec<FileRow> = Vec::new();
    let mut open: Vec<String> = Vec::new();
    for place in order {
        let path = &files[place].path;
        let mut parts = path.split('/').collect::<Vec<_>>();
        let name = parts.pop().unwrap_or_default();
        let shared = open
            .iter()
            .zip(&parts)
            .take_while(|(open, part)| open.as_str() == **part)
            .count();
        open.truncate(shared);
        for part in &parts[shared..] {
            open.push((*part).to_string());
            rows.push(FileRow {
                name: (*part).to_string(),
                depth: open.len() - 1,
                folder: Some(open.join("/")),
                files: Vec::new(),
            });
        }
        // Every folder above counts the file.
        for depth in 1..=open.len() {
            let folder = open[..depth].join("/");
            if let Some(row) = rows
                .iter_mut()
                .rev()
                .find(|row| row.folder.as_deref() == Some(&folder))
            {
                row.files.push(place);
            }
        }
        rows.push(FileRow {
            name: name.to_string(),
            depth: open.len(),
            folder: None,
            files: vec![place],
        });
    }
    let hidden = |row: &FileRow| {
        let parent = match &row.folder {
            Some(folder) => folder
                .rsplit_once('/')
                .map(|(parent, _)| parent.to_string()),
            None => files[row.files[0]]
                .path
                .rsplit_once('/')
                .map(|(parent, _)| parent.to_string()),
        };
        parent.is_some_and(|parent| {
            closed
                .iter()
                .any(|shut| parent == *shut || parent.starts_with(&format!("{shut}/")))
        })
    };
    rows.retain(|row| !hidden(row));
    rows
}

impl App {
    /// Whether the Torrents tab is about qBittorrent rather than the built-in
    /// engine.
    pub fn uses_qbt(&self) -> bool {
        !matches!(
            self.snapshot.qbittorrent.link,
            QbtLink::Off | QbtLink::Searching
        )
    }

    /// The key bindings that apply on the open tab.
    pub fn keys(&self) -> &'static [(&'static str, &'static str)] {
        if self.tab == Tab::Torrents && self.uses_qbt() {
            QBT_KEYS
        } else {
            self.tab.keys()
        }
    }

    pub fn visible_torrents(&self) -> Vec<&Torrent> {
        let view = &self.torrents;
        let needle = view.search.to_lowercase();
        let mut torrents = self
            .snapshot
            .qbt_torrents
            .iter()
            .filter(|torrent| view.filter.matches(torrent))
            .filter(|torrent| {
                needle.is_empty()
                    || [&torrent.name, &torrent.category, &torrent.tracker]
                        .into_iter()
                        .chain(&torrent.tags)
                        .any(|text| text.to_lowercase().contains(&needle))
            })
            .collect::<Vec<_>>();
        let speed = |torrent: &Torrent| torrent.download_speed_bps + torrent.upload_speed_bps;
        // The list arrives newest first, and sorting keeps that among equals.
        match view.sort {
            Sort::Newest => {}
            Sort::Activity => torrents.sort_by_key(|torrent| {
                if is_moving(torrent) {
                    0
                } else if Filter::Downloading.matches(torrent) {
                    1
                } else {
                    2
                }
            }),
            Sort::Name => torrents.sort_by_key(|torrent| torrent.name.to_lowercase()),
            Sort::Size => torrents.sort_by_key(|torrent| std::cmp::Reverse(torrent.total_bytes)),
            Sort::Speed => torrents.sort_by_key(|torrent| std::cmp::Reverse(speed(torrent))),
            Sort::Ratio => torrents.sort_by(|a, b| b.ratio.total_cmp(&a.ratio)),
        }
        torrents
    }

    pub fn selected_qbt(&self) -> Option<&Torrent> {
        self.visible_torrents()
            .get(self.selected(Tab::Torrents))
            .copied()
    }

    /// The details of the selected torrent, once they have arrived.
    pub fn qbt_details(&self) -> Option<&TorrentDetails> {
        let selected = self.selected_qbt()?;
        self.torrents
            .details
            .as_ref()
            .filter(|details| details.hash == selected.hash)
    }

    /// Ask for the selected torrent's details now and then while they show.
    pub(super) fn refresh_details(&mut self, now: Instant) {
        if self.tab != Tab::Torrents || !self.uses_qbt() {
            return;
        }
        let open = matches!(
            self.modal.as_ref().map(|state| &state.modal),
            Some(Modal::Files(_))
        );
        if !self.show_details && !open {
            return;
        }
        let Some(hash) = self.selected_qbt().map(|torrent| torrent.hash.clone()) else {
            return;
        };
        let fresh = self
            .torrents
            .asked
            .as_ref()
            .is_some_and(|(asked, at)| *asked == hash && now.duration_since(*at) < REFRESH);
        if !fresh {
            self.torrents.asked = Some((hash.clone(), now));
            self.push(Outgoing {
                request: Request::TorrentDetails { hash },
                reply: ReplyTo::Details,
            });
        }
    }

    pub(super) fn got_details(&mut self, payload: Option<Payload>) {
        if let Some(Payload::TorrentDetails(details)) = payload {
            self.torrents.details = Some(details);
        }
    }

    fn act(&mut self, hash: &str, action: TorrentAction, done: Option<String>) {
        self.torrents.asked = None;
        self.send(
            Request::Torrents {
                hashes: vec![hash.to_string()],
                action,
            },
            done,
        );
    }

    /// Returns false for keys that aren't about qBittorrent.
    pub(super) fn qbt_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('/') => {
                let search = self.torrents.search.clone();
                self.open(Modal::search(Tab::Torrents, &search));
            }
            KeyCode::Char('f') => self.torrents.filter = next(&Filter::ALL, self.torrents.filter),
            KeyCode::Char('s') => self.torrents.sort = next(&Sort::ALL, self.torrents.sort),
            KeyCode::Char('d') => self.torrents.pane = next(&Pane::ALL, self.torrents.pane),
            KeyCode::Enter => self.show_details = !self.show_details,
            KeyCode::Char('a') => self.open_form(FormKind::AddLink),
            KeyCode::Char('C') => self.open_form(FormKind::Qbittorrent),
            KeyCode::Char('S') => self.open_preferences(),
            KeyCode::Char('T') => {
                let enabled = !self.snapshot.qbittorrent.stats.alternative_limits;
                let which = if enabled { "alternative" } else { "normal" };
                self.send(
                    Request::AlternativeLimits { enabled },
                    Some(format!("qBittorrent uses its {which} limits")),
                );
            }
            KeyCode::Char('Y') => {
                let sync = !self.snapshot.qbittorrent.speed.sync;
                self.send(
                    Request::UpdateSettings(SettingsPatch {
                        qbittorrent: Some(QbtPatch {
                            sync_speed: Some(sync),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    Some(if sync {
                        "The speed limit now covers qBittorrent too".into()
                    } else {
                        "qBittorrent keeps its own speed limit".into()
                    }),
                );
            }
            _ => {
                let Some(torrent) = self.selected_qbt().cloned() else {
                    return false;
                };
                return self.torrent_key(key, &torrent);
            }
        }
        self.sync_selections();
        true
    }

    fn torrent_key(&mut self, key: KeyEvent, torrent: &Torrent) -> bool {
        let hash = torrent.hash.as_str();
        let name = &torrent.name;
        match key.code {
            KeyCode::Char(' ') if torrent.state.is_stopped() => {
                self.act(hash, TorrentAction::Start, Some(format!("Started {name}")));
            }
            KeyCode::Char(' ') => {
                self.act(hash, TorrentAction::Stop, Some(format!("Stopped {name}")));
            }
            KeyCode::Char('F') => self.open(Modal::Files(FileChoice {
                hash: hash.into(),
                name: name.clone(),
                selected: 0,
                closed: HashSet::new(),
            })),
            KeyCode::Char('x' | 'c') => self.open(Modal::Remove {
                hash: hash.into(),
                name: name.clone(),
                delete_files: false,
            }),
            KeyCode::Char('t') => self.open_form(FormKind::TorrentLabels { hash: hash.into() }),
            KeyCode::Char('L') => self.open_form(FormKind::TorrentLimits { hash: hash.into() }),
            KeyCode::Char('m') => self.open_form(FormKind::TorrentMove { hash: hash.into() }),
            KeyCode::Char('n') => self.open_form(FormKind::TorrentRename { hash: hash.into() }),
            KeyCode::Char('o') => {
                let enabled = !torrent.sequential;
                let how = if enabled { "in order" } else { "in any order" };
                self.act(
                    hash,
                    TorrentAction::Sequential { enabled },
                    Some(format!("{name} downloads {how}")),
                );
            }
            KeyCode::Char('!') => {
                let enabled = !torrent.forced;
                let how = if enabled { "ignores" } else { "follows" };
                self.act(
                    hash,
                    TorrentAction::ForceStart { enabled },
                    Some(format!("{name} {how} the queue")),
                );
            }
            KeyCode::Char('r') => self.act(
                hash,
                TorrentAction::Reannounce,
                Some("Asked the trackers for more peers".into()),
            ),
            KeyCode::Char('v') => self.open(Modal::Confirm(Confirm {
                title: "Check files?",
                message: format!("Read all of {name} from disk and compare it with the torrent?"),
                request: Request::Torrents {
                    hashes: vec![hash.into()],
                    action: TorrentAction::Recheck,
                },
                done: format!("Checking {name}"),
            })),
            KeyCode::Char(direction @ ('J' | 'K')) => {
                let to = if direction == 'J' {
                    QueuePlace::Down
                } else {
                    QueuePlace::Up
                };
                self.act(hash, TorrentAction::Queue { to }, None);
            }
            _ => return false,
        }
        true
    }

    /* -------------------------------------------------------------------- */
    /* Files                                                                */
    /* -------------------------------------------------------------------- */

    pub(super) fn files_key(&mut self, key: KeyEvent) {
        let files = match self.qbt_details() {
            Some(details) => details.files.clone(),
            None => Vec::new(),
        };
        let Some(ModalState {
            modal: Modal::Files(choice),
            ..
        }) = &mut self.modal
        else {
            return;
        };
        let rows = file_rows(&files, &choice.closed);
        let last = rows.len().saturating_sub(1);
        let row = rows.get(choice.selected).cloned();
        let hash = choice.hash.clone();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'F') => self.modal = None,
            KeyCode::Down | KeyCode::Char('j') => choice.selected = (choice.selected + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => {
                choice.selected = choice.selected.saturating_sub(1);
            }
            KeyCode::PageDown => choice.selected = (choice.selected + 10).min(last),
            KeyCode::PageUp => choice.selected = choice.selected.saturating_sub(10),
            KeyCode::Home | KeyCode::Char('g') => choice.selected = 0,
            KeyCode::End | KeyCode::Char('G') => choice.selected = last,
            KeyCode::Enter | KeyCode::Left | KeyCode::Right => {
                if let Some(folder) = row.and_then(|row| row.folder)
                    && !choice.closed.remove(&folder)
                {
                    choice.closed.insert(folder);
                }
            }
            KeyCode::Char(' ') => {
                if let Some(row) = row {
                    let wanted = row.files.iter().all(|place| files[*place].priority != 0);
                    self.prioritise(&hash, &files, &row.files, u8::from(!wanted));
                }
            }
            KeyCode::Char(pick @ ('0' | '1' | '2' | '3')) => {
                if let Some(row) = row {
                    let priority = [0, 1, 6, 7][pick as usize - '0' as usize];
                    self.prioritise(&hash, &files, &row.files, priority);
                }
            }
            KeyCode::Char(all @ ('a' | 'u')) => {
                let every = (0..files.len()).collect::<Vec<_>>();
                self.prioritise(&hash, &files, &every, u8::from(all == 'a'));
            }
            KeyCode::Char('n') => {
                if let Some(file) = row
                    .filter(|row| row.folder.is_none())
                    .and_then(|row| files.get(row.files[0]))
                {
                    let from = file.path.clone();
                    self.open_form(FormKind::FileRename { hash, from });
                }
            }
            _ => {}
        }
        // Folders may have closed over the cursor.
        if let Some(ModalState {
            modal: Modal::Files(choice),
            ..
        }) = &mut self.modal
        {
            let rows = file_rows(&files, &choice.closed).len();
            choice.selected = choice.selected.min(rows.saturating_sub(1));
        }
    }

    fn prioritise(&mut self, hash: &str, files: &[TorrentFile], places: &[usize], priority: u8) {
        let changed = places
            .iter()
            .filter(|place| files[**place].priority != priority)
            .map(|place| files[*place].index)
            .collect::<Vec<_>>();
        if changed.is_empty() {
            return;
        }
        // Show it at once; the next look confirms it.
        if let Some(details) = &mut self.torrents.details {
            for file in &mut details.files {
                if changed.contains(&file.index) {
                    file.priority = priority;
                }
            }
        }
        let action = TorrentAction::FilePriority {
            files: changed,
            priority,
        };
        self.act(hash, action, None);
    }

    /* -------------------------------------------------------------------- */
    /* qBittorrent's settings                                               */
    /* -------------------------------------------------------------------- */

    fn open_preferences(&mut self) {
        self.open(Modal::Preferences(PreferenceList {
            groups: Vec::new(),
            selected: 0,
            editing: None,
        }));
        self.load_preferences();
    }

    fn load_preferences(&mut self) {
        if let Some(modal) = &mut self.modal {
            modal.busy = true;
            let id = modal.id;
            self.push(Outgoing {
                request: Request::TorrentPreferences,
                reply: ReplyTo::Preferences { id },
            });
        }
    }

    pub(super) fn got_preferences(&mut self, id: u64, payload: Option<Payload>) {
        if let Some(state) = self.modal.as_mut().filter(|modal| modal.id == id)
            && let Modal::Preferences(list) = &mut state.modal
            && let Some(Payload::TorrentPreferences(groups)) = payload
        {
            state.busy = false;
            list.groups = groups;
        }
    }

    /// A setting was saved: show what qBittorrent made of it.
    pub(super) fn saved_preference(&mut self, id: u64) {
        if self.modal.as_ref().is_some_and(|modal| modal.id == id) {
            self.load_preferences();
        }
    }

    pub(super) fn preferences_key(&mut self, key: KeyEvent) {
        let Some(state) = &mut self.modal else { return };
        let Modal::Preferences(list) = &mut state.modal else {
            return;
        };
        if let Some(input) = &mut list.editing {
            match key.code {
                KeyCode::Esc => {
                    list.editing = None;
                    state.error = None;
                }
                KeyCode::Enter => {
                    let text = input.trimmed().to_string();
                    let parsed = list.field().ok_or_else(String::new).and_then(|field| {
                        parse_preference(field, &text).map(|value| (field.key.clone(), value))
                    });
                    match parsed {
                        Ok((key, value)) => {
                            list.editing = None;
                            self.save_preference(key, value);
                        }
                        Err(message) => state.error = Some(message),
                    }
                }
                _ => {
                    input.handle_key(key);
                    state.error = None;
                }
            }
            return;
        }
        let last = list.len().saturating_sub(1);
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'S') => self.modal = None,
            KeyCode::Down | KeyCode::Char('j') => list.selected = (list.selected + 1).min(last),
            KeyCode::Up | KeyCode::Char('k') => list.selected = list.selected.saturating_sub(1),
            KeyCode::PageDown => list.selected = (list.selected + 10).min(last),
            KeyCode::PageUp => list.selected = list.selected.saturating_sub(10),
            KeyCode::Home | KeyCode::Char('g') => list.selected = 0,
            KeyCode::End | KeyCode::Char('G') => list.selected = last,
            KeyCode::Enter | KeyCode::Char(' ' | 'e') => {
                let Some(field) = list.field().cloned() else {
                    return;
                };
                state.error = None;
                if let Some(reason) = field.locked {
                    state.error = Some(reason);
                    return;
                }
                match field.kind.as_str() {
                    "switch" => {
                        let on = field.value != json!(true);
                        self.save_preference(field.key, json!(on));
                    }
                    "choice" => {
                        let values = field.options.iter().map(|option| &option.value);
                        let now = values.clone().position(|value| *value == field.value);
                        let after = now.map_or(0, |index| (index + 1) % field.options.len());
                        if let Some(option) = field.options.get(after) {
                            self.save_preference(field.key, option.value.clone());
                        }
                    }
                    _ => {
                        let text = match &field.value {
                            Value::String(text) => text.replace('\n', ", "),
                            _ => preference_text(&Preference {
                                unit: String::new(),
                                ..field
                            }),
                        };
                        list.editing = Some(TextInput::new(text));
                    }
                }
            }
            _ => {}
        }
    }

    fn save_preference(&mut self, key: String, value: Value) {
        let Some(modal) = &mut self.modal else { return };
        modal.busy = true;
        modal.error = None;
        let id = modal.id;
        self.push(Outgoing {
            request: Request::SetTorrentPreferences {
                values: Map::from_iter([(key, value)]),
            },
            reply: ReplyTo::SavedPreference { id },
        });
    }
}

/// Turns typed text into a setting's value; the daemon checks the bounds.
pub fn parse_preference(field: &Preference, text: &str) -> Result<Value, String> {
    if let Some(unlimited) = field.unlimited
        && field.kind != "speed"
        && matches!(text, "" | "no limit" | "unlimited" | "none")
    {
        return Ok(json!(unlimited));
    }
    match field.kind.as_str() {
        "speed" => Limit::parse(text)
            .map(|limit| json!(limit.bps()))
            .map_err(|error| error.to_string()),
        "number" => text
            .parse::<i64>()
            .map(|number| json!(number))
            .map_err(|_| "type a whole number".into()),
        "decimal" => text
            .parse::<f64>()
            .map(|number| json!(number))
            .map_err(|_| "type a number".into()),
        "switch" => match text {
            "on" | "true" | "yes" => Ok(json!(true)),
            "off" | "false" | "no" => Ok(json!(false)),
            _ => Err("use on or off".into()),
        },
        "choice" => field
            .options
            .iter()
            .find(|option| {
                option.label.eq_ignore_ascii_case(text)
                    || option.value.as_str() == Some(text)
                    || option
                        .value
                        .as_i64()
                        .is_some_and(|number| text == number.to_string())
            })
            .map(|option| option.value.clone())
            .ok_or_else(|| {
                let labels = field.options.iter().map(|option| option.label.as_str());
                format!("use one of: {}", labels.collect::<Vec<_>>().join(", "))
            }),
        _ if field.key.ends_with("_names") || field.key == "add_trackers" => {
            let lines = text.split(',').map(str::trim).collect::<Vec<_>>();
            Ok(json!(lines.join("\n")))
        }
        _ => Ok(json!(text)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> TorrentFile {
        TorrentFile {
            path: path.into(),
            ..Default::default()
        }
    }

    #[test]
    fn files_become_a_tree_that_folds() {
        let files = [
            file("Show/b.mkv"),
            file("Show/Subs/en.srt"),
            file("Show/Subs/fr.srt"),
        ];
        let names = |closed: &[&str]| {
            let closed = closed.iter().map(ToString::to_string).collect();
            file_rows(&files, &closed)
                .into_iter()
                .map(|row| (row.name, row.depth, row.files.len()))
                .collect::<Vec<_>>()
        };
        let row = |name: &str, depth, files| (name.to_string(), depth, files);
        assert_eq!(
            names(&[]),
            [
                row("Show", 0, 3),
                row("Subs", 1, 2),
                row("en.srt", 2, 1),
                row("fr.srt", 2, 1),
                row("b.mkv", 1, 1),
            ]
        );
        assert_eq!(names(&["Show/Subs"]).len(), 3);
        assert_eq!(names(&["Show"]), [row("Show", 0, 3)]);
    }

    #[test]
    fn typed_settings_are_understood() {
        let field = |kind: &str, unlimited| Preference {
            key: "x".into(),
            label: String::new(),
            help: String::new(),
            kind: kind.into(),
            unit: String::new(),
            unlimited,
            options: Vec::new(),
            value: json!(null),
            locked: None,
        };
        let number = field("number", Some(-1));
        assert_eq!(parse_preference(&number, "none"), Ok(json!(-1)));
        assert_eq!(parse_preference(&number, "40"), Ok(json!(40)));
        assert!(parse_preference(&number, "lots").is_err());
        let speed = field("speed", Some(0));
        assert_eq!(parse_preference(&speed, "1M"), Ok(json!(1024 * 1024)));
        assert_eq!(parse_preference(&speed, "unlimited"), Ok(json!(null)));
        assert_eq!(
            parse_preference(&field("switch", None), "on"),
            Ok(json!(true))
        );
    }
}
