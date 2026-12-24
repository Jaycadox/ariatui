//! TUI state and the reducer every input goes through. Nothing here does
//! I/O: handlers queue `Effect`s and the runtime in `mod.rs` performs them,
//! feeding results back in as `on_reply` calls.

use std::time::{Duration, Instant};

use crossterm::event::{Event, KeyEventKind};

use super::{
    connection::Connection,
    forms::{Form, FormKind},
    input::TextInput,
    keys::Tab,
    modal::{Modal, ModalState, SyncChoice},
    plan,
    servers::ServerJob,
    starlink::{StarPane, StarView},
    torrents::TorrentsView,
};
use crate::{
    api::{
        AddDownload, ApiError, DownloadItem, Payload, Request, Snapshot, TorrentDownloadSnapshot,
    },
    client::Reply,
    eta::Plan,
    list_view::{self, CurrentFilter, CurrentSort, HistoryFilter, HistorySort},
    servers::{Server, ServerBook},
};

const INFO_TOAST: Duration = Duration::from_secs(4);
const ERROR_TOAST: Duration = Duration::from_secs(10);

/// A request for the runtime to send.
#[derive(Debug)]
pub struct Outgoing {
    pub request: Request,
    pub reply: ReplyTo,
}

/// What to do with a request's result.
#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)] // short-lived
pub enum ReplyTo {
    /// Report errors (and `done`, if set) in the status line.
    Toast {
        done: Option<String>,
    },
    /// A modal's submit: close it on success, keep it open with the error on
    /// failure.
    Modal {
        id: u64,
    },
    /// The add dialog probed a link; offer a filename choice or add it.
    Resolve {
        id: u64,
        add: AddDownload,
    },
    /// Fill the open schedule sync dialog with the machines found.
    Machines {
        id: u64,
    },
    /// Details of the selected torrent, asked for in the background.
    Details,
    /// The expected future of a download, likewise.
    Plan {
        gid: String,
    },
    /// Something for the Starlink tab.
    Starlink,
    /// Fill the open settings dialog.
    Preferences {
        id: u64,
    },
    SavedPreference {
        id: u64,
    },
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub text: String,
    pub error: bool,
    expires: Instant,
}

#[derive(Debug, Clone)]
pub struct ListView<F, S> {
    pub search: String,
    pub filter: F,
    pub sort: S,
}

/// A cursor that follows its row by key when the list changes underneath it.
#[derive(Debug, Clone, Default)]
pub struct Selection {
    index: usize,
    key: Option<String>,
}

impl Selection {
    pub fn index(&self) -> usize {
        self.index
    }

    pub fn set(&mut self, index: usize, keys: &[String]) {
        self.index = index.min(keys.len().saturating_sub(1));
        self.key = keys.get(self.index).cloned();
    }

    /// Re-find the selected row after the list changed, or stay at the same
    /// position when it is gone.
    pub fn sync(&mut self, keys: &[String]) {
        let found = self
            .key
            .as_ref()
            .and_then(|key| keys.iter().position(|candidate| candidate == key));
        self.set(found.unwrap_or(self.index), keys);
    }
}

pub struct App {
    pub snapshot: Snapshot,
    pub conn: Connection,
    /// When the shown snapshot arrived; `None` until the first one.
    pub updated_at: Option<Instant>,
    pub tab: Tab,
    pub show_details: bool,
    pub current: ListView<CurrentFilter, CurrentSort>,
    pub history: ListView<HistoryFilter, HistorySort>,
    pub torrents: TorrentsView,
    pub star: StarView,
    plan: Option<(String, Plan)>,
    plan_asked: Option<(String, Instant)>,
    selections: [Selection; Tab::ALL.len()],
    pub routing_test: TextInput,
    pub editing_routing_test: bool,
    /// The other server on screen, if it isn't this machine.
    pub(super) server: Option<Server>,
    pub(super) servers: ServerBook,
    pub(super) server_jobs: Vec<ServerJob>,
    pub modal: Option<ModalState>,
    pub toast: Option<Toast>,
    next_modal_id: u64,
    outgoing: Vec<Outgoing>,
    quitting: bool,
}

impl App {
    pub fn new(show_details: bool, now: Instant) -> Self {
        Self {
            snapshot: Snapshot::default(),
            conn: Connection::new(now),
            updated_at: None,
            tab: Tab::Current,
            show_details,
            current: ListView {
                search: String::new(),
                filter: CurrentFilter::All,
                sort: CurrentSort::Queue,
            },
            history: ListView {
                search: String::new(),
                filter: HistoryFilter::All,
                sort: HistorySort::Recent,
            },
            torrents: TorrentsView::default(),
            star: StarView::default(),
            plan: None,
            plan_asked: None,
            selections: Default::default(),
            routing_test: TextInput::default(),
            editing_routing_test: false,
            server: None,
            servers: ServerBook::default(),
            server_jobs: Vec::new(),
            modal: None,
            toast: None,
            next_modal_id: 1,
            outgoing: Vec::new(),
            quitting: false,
        }
    }

    pub fn take_outgoing(&mut self) -> Vec<Outgoing> {
        std::mem::take(&mut self.outgoing)
    }

    pub fn quitting(&self) -> bool {
        self.quitting
    }

    /* -------------------------------------------------------------------- */
    /* Inputs                                                               */
    /* -------------------------------------------------------------------- */

    pub fn on_event(&mut self, event: Event) {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => self.on_key(key),
            Event::Paste(text) => self.on_paste(&text),
            _ => {}
        }
    }

    pub fn on_snapshot(&mut self, snapshot: Snapshot, now: Instant) {
        self.conn.connected();
        self.updated_at = Some(now);
        self.apply_snapshot(snapshot);
    }

    pub fn on_disconnect(&mut self, error: impl Into<String>, now: Instant) {
        self.conn.failed(now, error);
    }

    pub fn with_servers(mut self, servers: ServerBook) -> Self {
        self.servers = servers;
        self
    }

    /// The runtime now talks to another daemon: start over with its state.
    pub fn switched(&mut self, server: Option<Server>, now: Instant) {
        self.server = server;
        self.snapshot = Snapshot::default();
        self.updated_at = None;
        self.conn = Connection::new(now);
        self.modal = None;
        self.toast = None;
        self.torrents.forget();
        self.star = StarView::default();
        self.plan = None;
        self.plan_asked = None;
        self.outgoing.clear();
        self.sync_selections();
    }

    pub fn on_tick(&mut self, now: Instant) {
        if self
            .toast
            .as_ref()
            .is_some_and(|toast| now >= toast.expires)
        {
            self.toast = None;
        }
        self.refresh_details(now);
        self.refresh_plan(now);
        self.refresh_starlink(now);
    }

    pub fn on_reply(&mut self, to: ReplyTo, result: Result<Reply, ApiError>) {
        let result = result.map(|reply| {
            if let Some(snapshot) = reply.snapshot {
                self.apply_snapshot(snapshot);
            }
            reply.payload
        });
        match to {
            ReplyTo::Toast { done } => match result {
                Ok(payload) => {
                    if let Some(text) = done.or_else(|| added_message(payload.as_ref())) {
                        self.info(text);
                    }
                }
                Err(error) => self.error(error.message),
            },
            ReplyTo::Modal { id } => match result {
                Ok(payload) => {
                    if self.modal_id() == Some(id) {
                        self.modal = None;
                    }
                    if let Some(text) = added_message(payload.as_ref()) {
                        self.info(text);
                    }
                }
                Err(error) => self.fail_modal(id, error),
            },
            ReplyTo::Machines { id } => match result {
                Ok(payload) => {
                    if let Some(state) = self.modal.as_mut().filter(|modal| modal.id == id)
                        && let Modal::Sync(choice) = &mut state.modal
                        && let Some(Payload::Machines(machines)) = payload
                    {
                        state.busy = false;
                        choice.machines = machines;
                    }
                }
                Err(error) => self.fail_modal(id, error),
            },
            // Only a background look; the list says when something is wrong.
            ReplyTo::Plan { gid } => {
                self.plan = match result {
                    Ok(Some(Payload::Forecast(plan))) => Some((gid, plan)),
                    _ => None,
                };
            }
            ReplyTo::Starlink => self.got_starlink(result),
            ReplyTo::Details => self.got_details(result.ok().flatten()),
            ReplyTo::Preferences { id } => match result {
                Ok(payload) => self.got_preferences(id, payload),
                Err(error) => self.fail_modal(id, error),
            },
            ReplyTo::SavedPreference { id } => match result {
                Ok(_) => self.saved_preference(id),
                Err(error) => self.fail_modal(id, error),
            },
            ReplyTo::Resolve { id, add } => {
                if self.modal_id() != Some(id) {
                    return; // the dialog was closed while the link was probed
                }
                match result {
                    Ok(Some(Payload::Resolved(resolved))) if resolved.has_choice() => {
                        self.modal = Some(ModalState::new(id, Modal::choose_name(add, resolved)));
                    }
                    Ok(_) => self.send_for_modal(id, Request::AddDownload(add)),
                    Err(error) => self.fail_modal(id, error),
                }
            }
        }
    }

    /// What is expected of a download, if that is the one asked about.
    pub fn plan(&self, gid: &str) -> Option<&Plan> {
        self.plan
            .as_ref()
            .filter(|(known, _)| known == gid)
            .map(|(_, plan)| plan)
    }

    /// Ask now and then how the selected download is expected to go on.
    fn refresh_plan(&mut self, now: Instant) {
        const EVERY: Duration = Duration::from_secs(3);
        if self.tab != Tab::Current || !self.show_details {
            return;
        }
        let Some(gid) = self.selected_download().map(|item| item.gid.clone()) else {
            return;
        };
        let fresh = self
            .plan_asked
            .as_ref()
            .is_some_and(|(asked, at)| *asked == gid && now.duration_since(*at) < EVERY);
        if !fresh && self.snapshot.forecasts.contains_key(&gid) {
            self.plan_asked = Some((gid.clone(), now));
            self.push(Outgoing {
                request: Request::Forecast { gid: gid.clone() },
                reply: ReplyTo::Plan { gid },
            });
        }
    }

    pub(super) fn open_schedule_sync(&mut self) {
        self.open(Modal::Sync(SyncChoice::default()));
        let Some(modal) = self.modal.as_mut() else {
            return;
        };
        modal.busy = true;
        self.outgoing.push(Outgoing {
            request: Request::FindMachines,
            reply: ReplyTo::Machines { id: modal.id },
        });
    }

    fn apply_snapshot(&mut self, snapshot: Snapshot) {
        self.snapshot = snapshot;
        self.sync_selections();
    }

    /* -------------------------------------------------------------------- */
    /* Effects and feedback                                                 */
    /* -------------------------------------------------------------------- */

    pub(super) fn quit(&mut self) {
        self.quitting = true;
    }

    pub(super) fn push(&mut self, outgoing: Outgoing) {
        self.outgoing.push(outgoing);
    }

    pub(super) fn send(&mut self, request: Request, done: Option<String>) {
        self.outgoing.push(Outgoing {
            request,
            reply: ReplyTo::Toast { done },
        });
    }

    /// Send on behalf of the open modal, which shows a busy state until the
    /// reply arrives.
    pub(super) fn send_for_modal(&mut self, id: u64, request: Request) {
        if let Some(modal) = self.modal.as_mut().filter(|modal| modal.id == id) {
            modal.busy = true;
            modal.error = None;
        }
        self.outgoing.push(Outgoing {
            request,
            reply: ReplyTo::Modal { id },
        });
    }

    pub(super) fn resolve_for_modal(&mut self, id: u64, add: AddDownload) {
        if let Some(modal) = self.modal.as_mut().filter(|modal| modal.id == id) {
            modal.busy = true;
            modal.error = None;
        }
        self.outgoing.push(Outgoing {
            request: Request::ResolveUrl {
                url: add.url.clone(),
            },
            reply: ReplyTo::Resolve { id, add },
        });
    }

    fn fail_modal(&mut self, id: u64, error: ApiError) {
        match self.modal.as_mut().filter(|modal| modal.id == id) {
            Some(modal) => {
                modal.busy = false;
                modal.error = Some(error.message);
            }
            None => self.error(error.message),
        }
    }

    pub(super) fn info(&mut self, text: impl Into<String>) {
        self.toast(text.into(), false, INFO_TOAST);
    }

    pub(super) fn error(&mut self, text: impl Into<String>) {
        self.toast(text.into(), true, ERROR_TOAST);
    }

    fn toast(&mut self, text: String, error: bool, ttl: Duration) {
        self.toast = Some(Toast {
            text,
            error,
            expires: Instant::now() + ttl,
        });
    }

    pub(super) fn open(&mut self, modal: Modal) {
        let id = self.next_modal_id;
        self.next_modal_id += 1;
        self.modal = Some(ModalState::new(id, modal));
    }

    pub(super) fn open_form(&mut self, kind: FormKind) {
        let range = self.selected_range().unwrap_or(plan::Range::WHOLE_DAY);
        self.open(Modal::Form(Form::new(kind, &self.snapshot, range)));
    }

    fn modal_id(&self) -> Option<u64> {
        self.modal.as_ref().map(|modal| modal.id)
    }

    /* -------------------------------------------------------------------- */
    /* Lists and selection                                                  */
    /* -------------------------------------------------------------------- */

    pub fn current_items(&self) -> Vec<&DownloadItem> {
        let view = &self.current;
        list_view::current_visible_items(
            &self.snapshot.current_downloads,
            &view.search,
            view.filter,
            view.sort,
        )
    }

    pub fn history_items(&self) -> Vec<&DownloadItem> {
        let view = &self.history;
        list_view::history_visible_items(
            &self.snapshot.history_downloads,
            &view.search,
            view.filter,
            view.sort,
        )
    }

    pub fn selected(&self, tab: Tab) -> usize {
        self.selections[tab.index()].index()
    }

    pub fn selected_download(&self) -> Option<&DownloadItem> {
        match self.tab {
            Tab::Current => self
                .current_items()
                .get(self.selected(Tab::Current))
                .copied(),
            Tab::History => self
                .history_items()
                .get(self.selected(Tab::History))
                .copied(),
            _ => None,
        }
    }

    pub fn selected_torrent(&self) -> Option<&TorrentDownloadSnapshot> {
        self.snapshot
            .torrents
            .downloads
            .get(self.selected(Tab::Torrents))
    }

    pub fn schedule_ranges(&self) -> Vec<plan::Range> {
        plan::ranges(&self.snapshot.scheduler.today_limits_bps)
    }

    /// The scheduler tab lists the manual limit and usual speed first.
    pub fn selected_range(&self) -> Option<plan::Range> {
        let index = self.selected(Tab::Scheduler).checked_sub(2)?;
        self.schedule_ranges().get(index).copied()
    }

    /// The selected trusted network (`Ok`) or allowed host (`Err`).
    pub fn selected_access_entry(&self) -> Option<Result<&str, &str>> {
        let web = &self.snapshot.web_ui;
        let index = self.selected(Tab::WebUi);
        match web.trusted_networks.get(index) {
            Some(network) => Some(Ok(network)),
            None => web
                .allowed_hosts
                .get(index - web.trusted_networks.len())
                .map(|host| Err(host.as_str())),
        }
    }

    /// Stable identities for each tab's rows, so selections survive updates.
    fn row_keys(&self, tab: Tab) -> Vec<String> {
        let s = &self.snapshot;
        match tab {
            Tab::Current => self.current_items().iter().map(|i| i.gid.clone()).collect(),
            Tab::History => self.history_items().iter().map(|i| i.gid.clone()).collect(),
            Tab::Scheduler => ["manual".to_string(), "usual".to_string()]
                .into_iter()
                .chain(self.schedule_ranges().iter().map(|r| r.start.to_string()))
                .collect(),
            Tab::Torrents if self.uses_qbt() => self
                .visible_torrents()
                .iter()
                .map(|torrent| torrent.hash.clone())
                .collect(),
            Tab::Torrents => s.torrents.downloads.iter().map(|t| t.gid.clone()).collect(),
            Tab::Routing => s
                .routing
                .rules
                .iter()
                .map(|rule| format!("{}\0{}", rule.pattern, rule.directory))
                .chain(std::iter::once("\0default".to_string()))
                .collect(),
            Tab::Webhooks => Vec::new(),
            Tab::Starlink => match self.star.pane {
                StarPane::Devices => {
                    let devices = self.star.network.iter().flat_map(|n| &n.devices);
                    devices.map(|device| device.id.clone()).collect()
                }
                StarPane::Events => {
                    let events = self.star.shown_events();
                    events
                        .map(|event| format!("{}{}", event.at, event.title))
                        .collect()
                }
                StarPane::Sky => Vec::new(),
            },
            Tab::WebUi => s
                .web_ui
                .trusted_networks
                .iter()
                .map(|network| format!("net {network}"))
                .chain(
                    s.web_ui
                        .allowed_hosts
                        .iter()
                        .map(|host| format!("host {host}")),
                )
                .collect(),
        }
    }

    pub(super) fn sync_selections(&mut self) {
        for tab in Tab::ALL {
            let keys = self.row_keys(tab);
            self.selections[tab.index()].sync(&keys);
        }
    }

    pub(super) fn select(&mut self, index: usize) {
        let keys = self.row_keys(self.tab);
        self.selections[self.tab.index()].set(index, &keys);
    }

    pub(super) fn move_selection(&mut self, delta: isize) {
        let index = self.selected(self.tab).saturating_add_signed(delta);
        self.select(index);
    }

    pub(super) fn select_last(&mut self) {
        self.select(usize::MAX);
    }
}

fn added_message(payload: Option<&Payload>) -> Option<String> {
    match payload? {
        Payload::Added(added) if added.created => {
            Some(format!("Queued {} in {}", added.name, added.directory))
        }
        Payload::Added(added) => Some(format!("{} was already queued", added.name)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{AddedDownload, DownloadStatus, ErrorCode};

    fn download(gid: &str) -> DownloadItem {
        DownloadItem {
            gid: gid.into(),
            name: format!("{gid}.iso"),
            status: DownloadStatus::Waiting,
            ..Default::default()
        }
    }

    fn snapshot_with(gids: &[&str]) -> Snapshot {
        Snapshot {
            current_downloads: gids.iter().map(|gid| download(gid)).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn selection_follows_its_download_when_rows_shift() {
        let now = Instant::now();
        let mut app = App::new(true, now);
        app.on_snapshot(snapshot_with(&["a", "b", "c"]), now);
        app.move_selection(2);
        assert_eq!(app.selected_download().unwrap().gid, "c");

        app.on_snapshot(snapshot_with(&["b", "c"]), now);
        assert_eq!(app.selected_download().unwrap().gid, "c", "follows c up");

        app.on_snapshot(snapshot_with(&["b"]), now);
        assert_eq!(
            app.selected_download().unwrap().gid,
            "b",
            "clamps when c is gone"
        );
    }

    #[test]
    fn modal_errors_stay_in_the_modal_and_success_closes_it() {
        let now = Instant::now();
        let mut app = App::new(true, now);
        app.open_form(FormKind::Slots);
        let id = app.modal.as_ref().unwrap().id;
        app.send_for_modal(id, Request::PauseAll);
        assert!(app.modal.as_ref().unwrap().busy);
        assert_eq!(app.take_outgoing().len(), 1);

        app.on_reply(
            ReplyTo::Modal { id },
            Err(ApiError::new(ErrorCode::InvalidInput, "nope")),
        );
        let modal = app.modal.as_ref().expect("still open");
        assert!(!modal.busy);
        assert_eq!(modal.error.as_deref(), Some("nope"));
        assert!(app.toast.is_none());

        let added = Payload::Added(AddedDownload {
            gid: "g".into(),
            name: "x.iso".into(),
            directory: "/tmp".into(),
            created: true,
            download: None,
        });
        app.on_reply(
            ReplyTo::Modal { id },
            Ok(Reply {
                payload: Some(added),
                snapshot: None,
            }),
        );
        assert!(app.modal.is_none());
        assert_eq!(app.toast.as_ref().unwrap().text, "Queued x.iso in /tmp");
    }

    #[test]
    fn failed_background_requests_become_toasts() {
        let now = Instant::now();
        let mut app = App::new(true, now);
        app.on_reply(
            ReplyTo::Toast {
                done: Some("Paused".into()),
            },
            Err(ApiError::new(ErrorCode::NotFound, "no such download")),
        );
        let toast = app.toast.as_ref().unwrap();
        assert!(toast.error);
        assert_eq!(toast.text, "no such download");
        app.on_tick(now + ERROR_TOAST + Duration::from_secs(1));
        assert!(app.toast.is_none());
    }

    #[test]
    fn a_late_resolve_for_a_closed_dialog_is_ignored() {
        let now = Instant::now();
        let mut app = App::new(true, now);
        app.on_reply(
            ReplyTo::Resolve {
                id: 42,
                add: AddDownload::default(),
            },
            Err(ApiError::new(ErrorCode::Unavailable, "gone")),
        );
        assert!(app.take_outgoing().is_empty());
        assert!(app.toast.is_none());
    }
}
