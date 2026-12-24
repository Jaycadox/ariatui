//! Key handling for the main view (no dialog open). The bindings are
//! listed in `keys.rs`.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{
    app::App,
    forms::{self, Form, FormKind},
    keys::Tab,
    modal::{Confirm, Modal},
    plan,
};
use crate::{
    api::{
        BatchTarget, DownloadItem, DownloadStatus, Request, SettingsPatch, TorrentStreamingPatch,
        WebUiPatch,
    },
    state::{CancelBehavior, Limit, MAX_QUEUE_BATCH, SpeedMode, TorrentStreamingMode},
};

const PAGE: isize = 10;

impl App {
    pub(super) fn on_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return self.quit();
        }
        if self.modal.is_some() {
            return self.modal_key(key);
        }
        if self.editing_routing_test {
            if matches!(key.code, KeyCode::Esc | KeyCode::Enter) {
                self.editing_routing_test = false;
            } else {
                self.routing_test.handle_key(key);
            }
            return;
        }
        if self.global_key(key) {
            return;
        }
        match self.tab {
            Tab::Current => self.current_key(key),
            Tab::History => self.history_key(key),
            Tab::Scheduler => self.scheduler_key(key),
            Tab::Torrents => self.torrents_key(key),
            Tab::Routing => self.routing_key(key),
            Tab::Webhooks => self.webhooks_key(key),
            Tab::WebUi => self.web_ui_key(key),
            Tab::Starlink => self.starlink_key(key),
        }
    }

    /// Pasting a link outside a dialog opens the add dialog with it.
    pub(super) fn on_paste(&mut self, text: &str) {
        if self.modal.is_some() {
            self.modal_paste(text);
        } else if self.editing_routing_test {
            self.routing_test.insert_str(text);
        } else if matches!(self.tab, Tab::Current | Tab::History | Tab::Torrents) {
            self.open(Modal::Form(Form::add_link(text.trim(), None)));
        }
    }

    /// The next tab, leaving out Starlink where there is none.
    fn cycle_tab(&mut self, delta: isize) {
        self.tab = self.tab.cycle(delta);
        if self.tab == Tab::Starlink && !self.snapshot.starlink.present {
            self.tab = self.tab.cycle(delta);
        }
    }

    fn global_key(&mut self, key: KeyEvent) -> bool {
        match key.code {
            KeyCode::Char('q') => self.quit(),
            KeyCode::Char('?') => self.open(Modal::Help),
            KeyCode::Char('M') => self.open_servers(),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => self.cycle_tab(1),
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => self.cycle_tab(-1),
            KeyCode::Char(digit @ '1'..='8') => {
                self.tab = Tab::ALL[digit as usize - '1' as usize];
            }
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::PageDown => self.move_selection(PAGE),
            KeyCode::PageUp => self.move_selection(-PAGE),
            KeyCode::Home | KeyCode::Char('g') => self.select(0),
            KeyCode::End | KeyCode::Char('G') => self.select_last(),
            _ => return false,
        }
        true
    }

    /// Search, filter, sort, and details: shared by Current and History.
    fn list_key(&mut self, key: KeyEvent) -> bool {
        let history = self.tab == Tab::History;
        match key.code {
            KeyCode::Char('/') => {
                let search = if history {
                    &self.history.search
                } else {
                    &self.current.search
                };
                self.open(Modal::search(self.tab, &search.clone()));
            }
            KeyCode::Char('f') if history => self.history.filter = self.history.filter.cycle(),
            KeyCode::Char('f') => self.current.filter = self.current.filter.cycle(),
            KeyCode::Char('s') if history => self.history.sort = self.history.sort.cycle(),
            KeyCode::Char('s') => self.current.sort = self.current.sort.cycle(),
            KeyCode::Enter => self.show_details = !self.show_details,
            KeyCode::Char('a') => self.open_form(FormKind::AddLink),
            _ => return false,
        }
        self.sync_selections();
        true
    }

    fn current_key(&mut self, key: KeyEvent) {
        if self.list_key(key) {
            return;
        }
        match key.code {
            KeyCode::Char('P') => self.send(Request::PauseAll, Some("Paused all downloads".into())),
            KeyCode::Char('R') => {
                self.send(Request::ResumeAll, Some("Resumed all downloads".into()));
            }
            KeyCode::Char('Q') => self.open_form(FormKind::Slots),
            _ => {
                if let Some(item) = self.selected_download().cloned() {
                    self.download_key(key, &item);
                }
            }
        }
    }

    fn download_key(&mut self, key: KeyEvent, item: &DownloadItem) {
        let gid = item.gid.clone();
        let name = &item.name;
        let batch = BatchTarget::of(item.batch);
        let pause = Request::Pause {
            gid: gid.clone(),
            force: true,
        };
        let resume = Request::Resume { gid: gid.clone() };
        match key.code {
            KeyCode::Char('p') => self.send(pause, Some(format!("Paused {name}"))),
            KeyCode::Char('r') => self.send(resume, Some(format!("Resumed {name}"))),
            KeyCode::Char(' ') if item.status == DownloadStatus::Paused => {
                self.send(resume, Some(format!("Resumed {name}")));
            }
            KeyCode::Char(' ') => self.send(pause, Some(format!("Paused {name}"))),
            KeyCode::Char('c') => self.cancel(item, false),
            KeyCode::Char('C') => self.cancel(item, true),
            KeyCode::Char('b') => self.open_form(FormKind::Batch {
                gid,
                name: name.clone(),
            }),
            KeyCode::Char(bracket @ ('[' | ']')) => {
                let next = match item.batch {
                    Some(batch) if bracket == '[' => batch.saturating_sub(1),
                    Some(batch) => (batch + 1).min(MAX_QUEUE_BATCH),
                    None => 0,
                };
                self.send(
                    Request::SetBatch {
                        gid,
                        batch: Some(next),
                    },
                    Some(format!("Moved {name} to batch {next}")),
                );
            }
            KeyCode::Char('H') => self.send(
                Request::HoldBatch { target: batch },
                Some(format!("Holding batch {batch}")),
            ),
            KeyCode::Char('S') => self.send(
                Request::StartBatch { target: batch },
                Some(format!("Started batch {batch}")),
            ),
            KeyCode::Char(direction @ ('J' | 'K')) => {
                if matches!(
                    item.status,
                    DownloadStatus::Waiting | DownloadStatus::Paused
                ) {
                    let offset = if direction == 'J' { 1 } else { -1 };
                    self.send(Request::MoveDownload { gid, offset }, None);
                } else {
                    self.error("Only waiting or paused downloads can be reordered");
                }
            }
            _ => {}
        }
    }

    fn cancel(&mut self, item: &DownloadItem, always_ask: bool) {
        let remembered = self.snapshot.scheduler.remembered_cancel_behavior;
        let request = |delete_files| Request::Cancel {
            gid: item.gid.clone(),
            delete_files,
        };
        match remembered {
            _ if always_ask => self.open(Modal::cancel(item, remembered)),
            CancelBehavior::Ask => self.open(Modal::cancel(item, remembered)),
            CancelBehavior::KeepPartials => {
                self.send(request(false), Some(format!("Cancelled {}", item.name)));
            }
            CancelBehavior::DeletePartials => self.open(Modal::Confirm(Confirm {
                title: "Delete partial files?",
                message: format!(
                    "Cancel {} and delete its partial files? (Your saved choice; press C to choose differently.)",
                    item.name
                ),
                request: request(true),
                done: format!("Cancelled {} and deleted its files", item.name),
            })),
        }
    }

    fn history_key(&mut self, key: KeyEvent) {
        if self.list_key(key) {
            return;
        }
        match key.code {
            KeyCode::Char('x') => {
                if let Some(item) = self.selected_download() {
                    let done = format!("Forgot {}", item.name);
                    let request = Request::RemoveHistory {
                        gid: item.gid.clone(),
                    };
                    self.send(request, Some(done));
                }
            }
            KeyCode::Char('X') if !self.snapshot.history_downloads.is_empty() => {
                let count = self.snapshot.history_downloads.len();
                self.open(Modal::Confirm(Confirm {
                    title: "Clear history?",
                    message: format!(
                        "Forget all {count} finished downloads? Downloaded files stay on disk."
                    ),
                    request: Request::PurgeHistory,
                    done: "Cleared history".into(),
                }));
            }
            _ => {}
        }
    }

    fn scheduler_key(&mut self, key: KeyEvent) {
        let selected = self.selected(Tab::Scheduler);
        match key.code {
            KeyCode::Char('m' | ' ') => {
                let mode = match self.snapshot.scheduler.mode {
                    SpeedMode::Manual => SpeedMode::Scheduled,
                    SpeedMode::Scheduled => SpeedMode::Manual,
                };
                let done = format!("Speed limit is now {}", mode_label(mode));
                self.update(
                    SettingsPatch {
                        mode: Some(mode),
                        ..Default::default()
                    },
                    done,
                );
            }
            KeyCode::Enter | KeyCode::Char('e') => match selected {
                0 => self.open_form(FormKind::ManualLimit),
                1 => self.open_form(FormKind::UsualSpeed),
                _ => self.open_form(FormKind::Range),
            },
            KeyCode::Char('y') => self.open_schedule_sync(),
            KeyCode::Char('r') => self.open_form(FormKind::Range),
            KeyCode::Char('d' | 'u') => {
                let patch = match selected {
                    0 => SettingsPatch {
                        manual_limit: Some(Limit::UNLIMITED),
                        ..Default::default()
                    },
                    1 => SettingsPatch {
                        usual_internet_speed: Some(Limit::UNLIMITED),
                        ..Default::default()
                    },
                    _ => match self.selected_range() {
                        Some(range) => plan::patch_with(
                            &self.snapshot.scheduler,
                            plan::Range {
                                limit: None,
                                ..range
                            },
                        ),
                        None => return,
                    },
                };
                self.update(patch, "Set to unlimited".into());
            }
            _ => {}
        }
    }

    fn torrents_key(&mut self, key: KeyEvent) {
        if self.uses_qbt() {
            self.qbt_key(key);
            return;
        }
        let torrents = &self.snapshot.torrents;
        match key.code {
            KeyCode::Char('m' | ' ') => {
                let mode = match torrents.mode {
                    TorrentStreamingMode::Off => TorrentStreamingMode::StartFirst,
                    TorrentStreamingMode::StartFirst => TorrentStreamingMode::StartAndEndFirst,
                    TorrentStreamingMode::StartAndEndFirst => TorrentStreamingMode::Off,
                };
                let patch = SettingsPatch {
                    torrent_streaming: Some(TorrentStreamingPatch {
                        mode,
                        head_size_mib: torrents.head_size_mib,
                        tail_size_mib: torrents.tail_size_mib,
                    }),
                    ..Default::default()
                };
                let done = format!("Torrent streaming: {}", forms::torrent_mode_label(mode));
                self.update(patch, done);
            }
            KeyCode::Enter | KeyCode::Char('e') => self.open_form(FormKind::TorrentStreaming),
            KeyCode::Char('C') => self.open_form(FormKind::Qbittorrent),
            KeyCode::Char('a') => self.open_form(FormKind::AddLink),
            _ => {}
        }
    }

    fn routing_key(&mut self, key: KeyEvent) {
        let routing = &self.snapshot.routing;
        let selected = self.selected(Tab::Routing);
        let on_rule = selected < routing.rules.len();
        match key.code {
            KeyCode::Char('a') => self.open_form(FormKind::Rule { index: None }),
            KeyCode::Enter | KeyCode::Char('e') if on_rule => {
                self.open_form(FormKind::Rule {
                    index: Some(selected),
                });
            }
            KeyCode::Enter | KeyCode::Char('e') => self.open_form(FormKind::DefaultFolder),
            KeyCode::Char('d') if on_rule => {
                let mut rules = routing.rules.clone();
                rules.remove(selected);
                let patch = forms::routing_patch(&routing.default_download_dir, rules);
                self.update(patch, format!("Deleted rule {}", selected + 1));
            }
            KeyCode::Char('d') => self.error("The default folder stays; press Enter to change it"),
            KeyCode::Char(direction @ ('J' | 'K')) if on_rule => {
                let target = if direction == 'J' {
                    selected + 1
                } else {
                    selected.wrapping_sub(1)
                };
                if target < routing.rules.len() {
                    let mut rules = routing.rules.clone();
                    rules.swap(selected, target);
                    let patch = forms::routing_patch(&routing.default_download_dir, rules);
                    self.send(Request::UpdateSettings(patch), None);
                }
            }
            KeyCode::Char('t') => self.editing_routing_test = true,
            _ => {}
        }
    }

    fn webhooks_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Enter | KeyCode::Char('e') => self.open_form(FormKind::Webhook),
            KeyCode::Char('t') => {
                self.send(
                    Request::TestWebhook,
                    Some("Sent a test notification".into()),
                );
            }
            _ => {}
        }
    }

    fn web_ui_key(&mut self, key: KeyEvent) {
        let web = &self.snapshot.web_ui;
        match key.code {
            KeyCode::Char('m' | ' ') => {
                let enabled = !web.enabled;
                let done = format!("Web UI {}", if enabled { "enabled" } else { "disabled" });
                self.update_web(
                    WebUiPatch {
                        enabled: Some(enabled),
                        ..Default::default()
                    },
                    done,
                );
            }
            KeyCode::Char('t') => {
                let allow = !web.allow_tailnet;
                let done = format!(
                    "Tailnet devices are {}",
                    if allow { "let in" } else { "no longer let in" }
                );
                self.update_web(
                    WebUiPatch {
                        allow_tailnet: Some(allow),
                        ..Default::default()
                    },
                    done,
                );
            }
            KeyCode::Char('p') => self.open(Modal::pair(web)),
            KeyCode::Enter | KeyCode::Char('e') => self.open_form(FormKind::Listener),
            KeyCode::Char('a') => self.open_form(FormKind::TrustedNetwork),
            KeyCode::Char('A') => self.open_form(FormKind::AllowedHost),
            KeyCode::Char('d') => {
                let (patch, done) = match self.selected_access_entry() {
                    Some(Ok(network)) => (
                        WebUiPatch {
                            trusted_networks: Some(without(&web.trusted_networks, network)),
                            ..Default::default()
                        },
                        format!("Removed {network}"),
                    ),
                    Some(Err(host)) => (
                        WebUiPatch {
                            allowed_hosts: Some(without(&web.allowed_hosts, host)),
                            ..Default::default()
                        },
                        format!("Removed {host}"),
                    ),
                    None => return,
                };
                self.update_web(patch, done);
            }
            _ => {}
        }
    }

    fn update(&mut self, patch: SettingsPatch, done: String) {
        self.send(Request::UpdateSettings(patch), Some(done));
    }

    fn update_web(&mut self, patch: WebUiPatch, done: String) {
        self.update(forms::web_patch(patch), done);
    }
}

fn without(values: &[String], removed: &str) -> Vec<String> {
    values
        .iter()
        .filter(|value| *value != removed)
        .cloned()
        .collect()
}

pub fn mode_label(mode: SpeedMode) -> &'static str {
    match mode {
        SpeedMode::Manual => "manual",
        SpeedMode::Scheduled => "scheduled",
    }
}
