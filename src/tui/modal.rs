//! Dialogs. Only one is open at a time; it owns the keyboard until closed.

use crossterm::event::{KeyCode, KeyEvent};

use super::{
    app::App,
    forms::{Form, FormEvent, FormKind, Submit},
    input::TextInput,
    keys::Tab,
    plan,
    servers::{ServerJob, ServerList},
    torrents::{FileChoice, PreferenceList},
};
use crate::{
    api::{
        AddDownload, DownloadItem, Machine, PairVia, Request, ResolvedUrl, ScheduleSync,
        SettingsPatch, Snapshot, SyncDirection, WebUiSnapshot,
    },
    links,
    qbt::model::{LabelChange, TorrentAction},
    state::CancelBehavior,
    web::pairing,
};

#[derive(Debug)]
pub struct ModalState {
    pub id: u64,
    /// A request for this dialog is in flight.
    pub busy: bool,
    /// The daemon rejected the last submit.
    pub error: Option<String>,
    pub modal: Modal,
}

impl ModalState {
    pub fn new(id: u64, modal: Modal) -> Self {
        Self {
            id,
            busy: false,
            error: None,
            modal,
        }
    }
}

#[derive(Debug)]
pub enum Modal {
    Form(Form),
    ChooseName(NameChoice),
    Cancel(CancelChoice),
    Confirm(Confirm),
    Search(Search),
    /// A QR code for the phone app, for the chosen way to connect.
    Pair(PairVia),
    Sync(SyncChoice),
    Servers(ServerList),
    /// Which files of a torrent to download, and in what order.
    Files(FileChoice),
    /// qBittorrent's settings.
    Preferences(PreferenceList),
    Remove {
        hash: String,
        name: String,
        delete_files: bool,
    },
    Help,
}

/// The server's filename disagrees with the link: pick one or type another.
#[derive(Debug)]
pub struct NameChoice {
    pub add: AddDownload,
    pub resolved: ResolvedUrl,
    /// A candidate index, or `candidates.len()` for the custom name.
    pub selected: usize,
    pub custom: TextInput,
}

impl NameChoice {
    pub fn is_custom(&self) -> bool {
        self.selected >= self.resolved.candidates.len()
    }

    pub fn filename(&self) -> Result<&str, String> {
        match self.resolved.candidates.get(self.selected) {
            Some(candidate) => Ok(&candidate.name),
            None => links::validate_filename(self.custom.value()).map_err(|e| e.to_string()),
        }
    }
}

#[derive(Debug)]
pub struct CancelChoice {
    pub gid: String,
    pub name: String,
    pub delete_files: bool,
    pub remember: bool,
    pub remembered: CancelBehavior,
}

/// Which machine to share the schedule with, and which way.
#[derive(Debug, Default)]
pub struct SyncChoice {
    pub machines: Vec<Machine>,
    pub selected: usize,
    pub push: bool,
}

#[derive(Debug)]
pub struct Confirm {
    pub title: &'static str,
    pub message: String,
    pub request: Request,
    pub done: String,
}

#[derive(Debug)]
pub struct Search {
    pub tab: Tab,
    pub input: TextInput,
    previous: String,
}

impl Modal {
    pub fn choose_name(add: AddDownload, resolved: ResolvedUrl) -> Self {
        Self::ChooseName(NameChoice {
            add,
            resolved,
            selected: 0,
            custom: TextInput::default(),
        })
    }

    pub fn cancel(item: &DownloadItem, remembered: CancelBehavior) -> Self {
        Self::Cancel(CancelChoice {
            gid: item.gid.clone(),
            name: item.name.clone(),
            delete_files: remembered == CancelBehavior::DeletePartials,
            remember: remembered != CancelBehavior::Ask,
            remembered,
        })
    }

    pub fn pair(web: &WebUiSnapshot) -> Self {
        let ready = pairing::routes(web)
            .into_iter()
            .find(|route| route.link.is_some());
        Self::Pair(ready.map_or(PairVia::Lan, |route| route.via))
    }

    pub fn search(tab: Tab, current: &str) -> Self {
        Self::Search(Search {
            tab,
            input: TextInput::new(current),
            previous: current.to_string(),
        })
    }
}

/// What a key did to the open dialog, applied once the dialog is no longer
/// borrowed.
#[allow(clippy::large_enum_variant)] // lives for one key press, never stored
enum Outcome {
    Stay,
    Close,
    /// Send on the dialog's behalf; `first` goes out beforehand, unattended.
    Send {
        request: Request,
        first: Option<Request>,
    },
    Resolve(AddDownload),
    /// Send all but the last unattended.
    Many(Vec<Request>),
    Server {
        address: String,
        name: String,
    },
    /// Send and keep the dialog open.
    Request(Request),
    /// Close the dialog and report the result in the status line.
    Background {
        request: Request,
        done: String,
    },
    Replace(Modal),
    Search {
        tab: Tab,
        text: String,
        close: bool,
    },
}

impl App {
    pub(super) fn modal_key(&mut self, key: KeyEvent) {
        // These two work with more than the dialog itself.
        if let Some(state) = self.modal.as_ref().filter(|state| !state.busy) {
            match state.modal {
                Modal::Servers(_) => return self.servers_key(key),
                Modal::Files(_) => return self.files_key(key),
                Modal::Preferences(_) => return self.preferences_key(key),
                _ => {}
            }
        }
        let snapshot = &self.snapshot;
        let Some(state) = self.modal.as_mut() else {
            return;
        };
        let id = state.id;
        if state.busy {
            // Closing does not cancel the request; its error still shows.
            if key.code == KeyCode::Esc {
                self.modal = None;
            }
            return;
        }
        let outcome = match &mut state.modal {
            Modal::Form(form) => match form.handle_key(key) {
                FormEvent::Close => Outcome::Close,
                FormEvent::None => {
                    state.error = None;
                    Outcome::Stay
                }
                FormEvent::Submit => match form.submit(snapshot) {
                    Ok(Submit::Send(request)) => Outcome::Send {
                        request,
                        first: None,
                    },
                    Ok(Submit::Resolve(add)) => Outcome::Resolve(add),
                    Ok(Submit::Server { address, name }) => Outcome::Server { address, name },
                    Ok(Submit::Many(requests)) => Outcome::Many(requests),
                    Ok(Submit::Labels {
                        hash,
                        category,
                        tags,
                    }) => Outcome::Many(label_requests(snapshot, &hash, category, tags)),
                    Err(invalid) => {
                        form.attempted = true;
                        form.focus = invalid.field;
                        Outcome::Stay
                    }
                },
            },
            Modal::ChooseName(choice) => name_choice_key(choice, key, &mut state.error),
            Modal::Cancel(choice) => cancel_key(choice, key),
            Modal::Confirm(confirm) => match key.code {
                KeyCode::Char('y') | KeyCode::Enter => Outcome::Background {
                    request: confirm.request.clone(),
                    done: confirm.done.clone(),
                },
                KeyCode::Char('n') | KeyCode::Esc | KeyCode::Char('q') => Outcome::Close,
                _ => Outcome::Stay,
            },
            Modal::Search(search) => match key.code {
                KeyCode::Enter => Outcome::Search {
                    tab: search.tab,
                    text: search.input.trimmed().to_string(),
                    close: true,
                },
                KeyCode::Esc => Outcome::Search {
                    tab: search.tab,
                    text: search.previous.clone(),
                    close: true,
                },
                _ if search.input.handle_key(key) => Outcome::Search {
                    tab: search.tab,
                    text: search.input.trimmed().to_string(),
                    close: false,
                },
                _ => Outcome::Stay,
            },
            Modal::Pair(via) => pair_key(via, key, &snapshot.web_ui),
            Modal::Sync(choice) => match key.code {
                KeyCode::Char('a') => {
                    let kind = FormKind::SyncAddress { push: choice.push };
                    let form = Form::new(kind, snapshot, plan::Range::WHOLE_DAY);
                    Outcome::Replace(Modal::Form(form))
                }
                KeyCode::Char('x') if snapshot.scheduler.source.is_some() => Outcome::Background {
                    request: Request::StopScheduleSync,
                    done: "The schedule is this machine's own again".into(),
                },
                _ => sync_key(choice, key),
            },
            Modal::Servers(_) | Modal::Files(_) | Modal::Preferences(_) => Outcome::Stay,
            Modal::Remove {
                hash, delete_files, ..
            } => match key.code {
                KeyCode::Esc | KeyCode::Char('q') => Outcome::Close,
                KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::Char('j' | 'k') => {
                    *delete_files = !*delete_files;
                    Outcome::Stay
                }
                KeyCode::Enter => Outcome::Send {
                    request: Request::Torrents {
                        hashes: vec![hash.clone()],
                        action: TorrentAction::Delete {
                            delete_files: *delete_files,
                        },
                    },
                    first: None,
                },
                _ => Outcome::Stay,
            },
            Modal::Help => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | '?') => Outcome::Close,
                _ => Outcome::Stay,
            },
        };
        self.apply_outcome(id, outcome);
    }

    pub(super) fn modal_paste(&mut self, text: &str) {
        let Some(state) = self.modal.as_mut().filter(|state| !state.busy) else {
            return;
        };
        let outcome = match &mut state.modal {
            Modal::Form(form) => {
                form.paste(text);
                Outcome::Stay
            }
            Modal::ChooseName(choice) => {
                choice.selected = choice.resolved.candidates.len();
                choice.custom.insert_str(text);
                Outcome::Stay
            }
            Modal::Preferences(PreferenceList {
                editing: Some(input),
                ..
            }) => {
                input.insert_str(text);
                Outcome::Stay
            }
            Modal::Search(search) => {
                search.input.insert_str(text);
                Outcome::Search {
                    tab: search.tab,
                    text: search.input.trimmed().to_string(),
                    close: false,
                }
            }
            _ => Outcome::Stay,
        };
        let id = state.id;
        self.apply_outcome(id, outcome);
    }

    fn apply_outcome(&mut self, id: u64, outcome: Outcome) {
        match outcome {
            Outcome::Stay => {}
            Outcome::Close => self.modal = None,
            Outcome::Send { request, first } => {
                if let Some(first) = first {
                    self.send(first, None);
                }
                self.send_for_modal(id, request);
            }
            Outcome::Server { address, name } => {
                if let Some(modal) = &mut self.modal {
                    modal.busy = true;
                    modal.error = None;
                }
                self.server_jobs.push(ServerJob::Add { address, name });
            }
            Outcome::Many(mut requests) => {
                let last = requests.pop();
                for request in requests {
                    self.send(request, None);
                }
                match last {
                    Some(last) => self.send_for_modal(id, last),
                    None => self.modal = None,
                }
            }
            Outcome::Request(request) => self.send(request, None),
            Outcome::Resolve(add) => self.resolve_for_modal(id, add),
            Outcome::Background { request, done } => {
                self.modal = None;
                self.send(request, Some(done));
            }
            Outcome::Replace(modal) => self.open(modal),
            Outcome::Search { tab, text, close } => {
                match tab {
                    Tab::History => self.history.search = text,
                    Tab::Torrents => self.torrents.search = text,
                    _ => self.current.search = text,
                }
                self.sync_selections();
                if close {
                    self.modal = None;
                }
            }
        }
    }
}

/// What it takes to give a torrent exactly this category and these tags.
fn label_requests(
    snapshot: &Snapshot,
    hash: &str,
    category: String,
    tags: Vec<String>,
) -> Vec<Request> {
    let qbt = &snapshot.qbittorrent;
    let found = snapshot.qbt_torrents.iter().find(|t| t.hash == hash);
    let Some(torrent) = found else {
        return Vec::new();
    };
    let on = |action| Request::Torrents {
        hashes: vec![hash.to_string()],
        action,
    };
    let mut requests = Vec::new();
    if category != torrent.category {
        let known = qbt.categories.iter().any(|each| each.name == category);
        if !category.is_empty() && !known {
            requests.push(Request::TorrentLabels(LabelChange::SaveCategory {
                name: category.clone(),
                save_path: String::new(),
            }));
        }
        requests.push(on(TorrentAction::SetCategory { category }));
    }
    let only_in = |a: &[String], b: &[String]| {
        a.iter()
            .filter(|tag| !b.contains(tag))
            .cloned()
            .collect::<Vec<_>>()
    };
    let (add, remove) = (only_in(&tags, &torrent.tags), only_in(&torrent.tags, &tags));
    if !remove.is_empty() {
        requests.push(on(TorrentAction::RemoveTags { tags: remove }));
    }
    if !add.is_empty() {
        requests.push(on(TorrentAction::AddTags { tags: add }));
    }
    requests
}

fn name_choice_key(choice: &mut NameChoice, key: KeyEvent, error: &mut Option<String>) -> Outcome {
    let rows = choice.resolved.candidates.len() + 1;
    match key.code {
        KeyCode::Esc => {
            // Back to the add dialog with the link still filled in.
            Outcome::Replace(Modal::Form(Form::add_link(
                &choice.add.url,
                choice.add.batch,
            )))
        }
        KeyCode::Up | KeyCode::BackTab => {
            choice.selected = (choice.selected + rows - 1) % rows;
            Outcome::Stay
        }
        KeyCode::Down | KeyCode::Tab => {
            choice.selected = (choice.selected + 1) % rows;
            Outcome::Stay
        }
        KeyCode::Enter => match choice.filename() {
            Ok(name) => Outcome::Send {
                request: Request::AddDownload(AddDownload {
                    filename: Some(name.to_string()),
                    ..choice.add.clone()
                }),
                first: None,
            },
            Err(message) => {
                *error = Some(message);
                Outcome::Stay
            }
        },
        _ => {
            if !choice.is_custom() && matches!(key.code, KeyCode::Char(_)) {
                choice.selected = rows - 1;
            }
            if choice.is_custom() {
                choice.custom.handle_key(key);
                *error = None;
            }
            Outcome::Stay
        }
    }
}

fn pair_key(via: &mut PairVia, key: KeyEvent, web: &WebUiSnapshot) -> Outcome {
    let step = match key.code {
        KeyCode::Right | KeyCode::Tab | KeyCode::Char('l') => 1,
        KeyCode::Left | KeyCode::BackTab | KeyCode::Char('h') => PairVia::ALL.len() - 1,
        KeyCode::Char('f') => {
            return match pairing::route(web, *via).fix {
                Some(fix) => Outcome::Request(fix.request),
                None => Outcome::Stay,
            };
        }
        KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => return Outcome::Close,
        _ => return Outcome::Stay,
    };
    let index = PairVia::ALL
        .iter()
        .position(|each| each == via)
        .unwrap_or(0);
    *via = PairVia::ALL[(index + step) % PairVia::ALL.len()];
    Outcome::Stay
}

fn sync_key(choice: &mut SyncChoice, key: KeyEvent) -> Outcome {
    let count = choice.machines.len().max(1);
    let keep = match key.code {
        KeyCode::Enter => true,
        KeyCode::Char('c') => false,
        KeyCode::Down | KeyCode::Char('j') => {
            choice.selected = (choice.selected + 1) % count;
            return Outcome::Stay;
        }
        KeyCode::Up | KeyCode::Char('k') => {
            choice.selected = (choice.selected + count - 1) % count;
            return Outcome::Stay;
        }
        KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::Char('h' | 'l') => {
            choice.push = !choice.push;
            return Outcome::Stay;
        }
        KeyCode::Esc | KeyCode::Char('q') => return Outcome::Close,
        _ => return Outcome::Stay,
    };
    match choice.machines.get(choice.selected) {
        Some(machine) => Outcome::Send {
            request: Request::SyncSchedule(ScheduleSync {
                machine: machine.url.clone(),
                direction: match choice.push {
                    true => SyncDirection::Push,
                    false => SyncDirection::Pull,
                },
                keep,
            }),
            first: None,
        },
        None => Outcome::Stay,
    }
}

fn cancel_key(choice: &mut CancelChoice, key: KeyEvent) -> Outcome {
    match key.code {
        KeyCode::Esc | KeyCode::Char('q') => Outcome::Close,
        KeyCode::Up
        | KeyCode::Down
        | KeyCode::Char('j' | 'k')
        | KeyCode::Tab
        | KeyCode::BackTab => {
            choice.delete_files = !choice.delete_files;
            Outcome::Stay
        }
        KeyCode::Char(' ') => {
            choice.remember = !choice.remember;
            Outcome::Stay
        }
        KeyCode::Enter => {
            let behavior = match (choice.remember, choice.delete_files) {
                (false, _) => CancelBehavior::Ask,
                (true, false) => CancelBehavior::KeepPartials,
                (true, true) => CancelBehavior::DeletePartials,
            };
            let first = (behavior != choice.remembered).then(|| {
                Request::UpdateSettings(SettingsPatch {
                    remembered_cancel_behavior: Some(behavior),
                    ..Default::default()
                })
            });
            Outcome::Send {
                request: Request::Cancel {
                    gid: choice.gid.clone(),
                    delete_files: choice.delete_files,
                },
                first,
            }
        }
        _ => Outcome::Stay,
    }
}
