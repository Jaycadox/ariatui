//! The engine: one task that owns every piece of mutable daemon state.
//!
//! Requests arrive over a channel and are handled one at a time, so there
//! are no locks to order and no request can observe another half-applied.
//! After each request and on every poll tick the engine reconciles with
//! aria2 and the torrent engine and publishes a fresh [`Snapshot`].

use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{Local, Utc};
use color_eyre::eyre::{Result, bail};
use serde_json::{Map, json};
use tokio::sync::{mpsc, oneshot, watch};
use tracing::{debug, info, warn};

use super::{
    AppContext,
    aria2::{Aria2, Rpc},
    fleet::ScheduleChange,
    notify::{self, Notifier},
    queue::{self, QueueAction, QueueBook},
    retry::RetryBook,
};
use crate::{
    api::{
        AddDownload, AddedDownload, ApiError, BatchTarget, DaemonInfo, DownloadItem,
        DownloadStatus, GlobalStats, LinkKind, Payload, QueueSnapshot, Request, ResolvedUrl,
        RoutingSnapshot, Snapshot, TorrentDownloadSnapshot, TorrentSettingsSnapshot, WebUiSnapshot,
        WebhookSnapshot,
    },
    eta::{Forecaster, Learned, QbtSide, View},
    history::{self, HistoryFile},
    links::{self, Scheme},
    persist::{self, JsonFile, load_json},
    qbt::{self, EngineView, Qbt, QbtView, model::Torrent},
    routing, schedule,
    speed::RollingSpeedTracker,
    starlink::{self, model::StarlinkSettings},
    state::{Settings, TorrentStreamingMode, validate_queue_batch},
    torrent_engine::{self, TorrentEngine, is_torrent_gid},
    units::format_eta,
    web::{WebRuntime, pairing},
    webhook::Webhook,
};

pub type Reply = Result<Option<Payload>, ApiError>;

#[allow(clippy::large_enum_variant)] // short-lived channel messages
pub enum Command {
    Request {
        request: Request,
        /// The link lookup for `AddDownload`, done before queueing the
        /// command so a slow server never stalls the engine.
        resolved: Option<ResolvedUrl>,
        reply: oneshot::Sender<Reply>,
    },
    AddTorrentFile {
        bytes: Vec<u8>,
        directory: Option<String>,
        sequential: Option<bool>,
        reply: oneshot::Sender<Reply>,
    },
    SetSequential {
        info_hash: String,
        enabled: bool,
    },
    Schedule {
        change: ScheduleChange,
        reply: oneshot::Sender<Reply>,
    },
    Shutdown {
        done: oneshot::Sender<()>,
    },
}

/// Shorter Starlink outages, in seconds, aren't worth an alert.
const MIN_OUTAGE: f64 = 30.0;

pub struct Engine {
    app: Arc<AppContext>,
    settings: Settings,
    /// Why the schedule couldn't be synced the last time.
    sync_error: Option<String>,
    aria2: Aria2,
    torrents: TorrentEngine,
    queue: JsonFile<QueueBook>,
    retries: JsonFile<RetryBook>,
    history: JsonFile<HistoryFile>,
    speed: RollingSpeedTracker,
    forecaster: Forecaster,
    forecast_at: Option<Instant>,
    notifier: Notifier,
    idempotency: HashMap<String, String>,
    warnings: Warnings,
    web: watch::Receiver<WebRuntime>,
    published: watch::Sender<Arc<Snapshot>>,
    qbt: Qbt,
    qbt_view: watch::Receiver<Arc<QbtView>>,
    /// How many finished torrents were announced.
    qbt_announced: usize,
    starlink: starlink::Watcher,
    starlink_view: watch::Receiver<Arc<starlink::View>>,
    /// How many Starlink outages were announced.
    starlink_announced: usize,
    /// The latest reconciled view, used to answer requests.
    current: Vec<DownloadItem>,
    torrent_list: Vec<TorrentDownloadSnapshot>,
    /// The limit last given to the torrent engine.
    torrent_limit: Option<Option<u64>>,
    global: GlobalStats,
    queue_summary: QueueSnapshot,
}

impl Engine {
    pub async fn new(
        app: Arc<AppContext>,
        settings: Settings,
        web: watch::Receiver<WebRuntime>,
        qbt: Qbt,
        starlink: starlink::Watcher,
    ) -> Result<(Self, watch::Receiver<Arc<Snapshot>>)> {
        let paths = &app.paths;
        let torrents =
            TorrentEngine::new(paths, routing::expand_home(&app.config.daemon.download_dir))
                .await?;
        let mut history = JsonFile::<HistoryFile>::load(paths.history_file.clone());
        history.edit(HistoryFile::repair);
        let (published, snapshots) = watch::channel(Arc::new(Snapshot::default()));
        let engine = Self {
            aria2: Aria2::new(app.config.daemon.clone(), paths.aria2_session_file.clone()),
            torrents,
            queue: JsonFile::load(paths.queue_state_file.clone()),
            retries: JsonFile::load(paths.retry_state_file.clone()),
            history,
            speed: RollingSpeedTracker::default(),
            forecaster: Forecaster::new(load_json::<Learned>(&paths.eta_file)),
            forecast_at: None,
            notifier: Notifier::default(),
            idempotency: HashMap::new(),
            warnings: Warnings::default(),
            web,
            published,
            qbt_view: qbt.subscribe(),
            qbt,
            qbt_announced: 0,
            starlink_view: starlink.subscribe(),
            starlink,
            starlink_announced: 0,
            current: Vec::new(),
            torrent_list: Vec::new(),
            torrent_limit: None,
            global: GlobalStats::default(),
            queue_summary: QueueSnapshot::default(),
            settings,
            sync_error: None,
            app,
        };
        Ok((engine, snapshots))
    }

    pub async fn run(mut self, mut commands: mpsc::Receiver<Command>) {
        let mut ticker = tokio::time::interval(Duration::from_millis(
            self.app.config.daemon.poll_interval_ms.max(100),
        ));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut web_open = true;
        loop {
            tokio::select! {
                command = commands.recv() => match command {
                    Some(Command::Shutdown { done }) => {
                        self.shutdown().await;
                        let _ = done.send(());
                        return;
                    }
                    Some(command) => self.handle(command).await,
                    None => {
                        self.shutdown().await;
                        return;
                    }
                },
                _ = ticker.tick() => self.reconcile().await,
                changed = self.web.changed(), if web_open => match changed {
                    Ok(()) => self.publish(),
                    Err(_) => web_open = false,
                },
                Ok(()) = self.qbt_view.changed() => {
                    self.announce_torrents();
                    self.publish();
                }
            }
        }
    }

    async fn handle(&mut self, command: Command) {
        let (result, reply) = match command {
            Command::Request {
                request,
                resolved,
                reply,
            } => (self.execute(request, resolved).await, reply),
            Command::AddTorrentFile {
                bytes,
                directory,
                sequential,
                reply,
            } => (
                self.add_torrent_file(bytes, directory, sequential).await,
                reply,
            ),
            Command::SetSequential { info_hash, enabled } => {
                self.torrents.set_sequential_by_hash(&info_hash, enabled);
                self.reconcile().await;
                return;
            }
            Command::Schedule { change, reply } => {
                (self.change_schedule(change).map(|()| None), reply)
            }
            Command::Shutdown { .. } => unreachable!("handled by the run loop"),
        };
        let mut result = result.map_err(|error| ApiError::from_report(&error));
        self.reconcile().await;
        if let Ok(Some(Payload::Added(added))) = &mut result {
            added.download = self.find(&added.gid).cloned();
        }
        let _ = reply.send(result);
    }

    async fn shutdown(&mut self) {
        info!("stopping aria2c");
        self.aria2.shutdown().await;
        self.flush();
    }

    /* -------------------------------------------------------------------- */
    /* Requests                                                             */
    /* -------------------------------------------------------------------- */

    async fn execute(
        &mut self,
        request: Request,
        resolved: Option<ResolvedUrl>,
    ) -> Result<Option<Payload>> {
        match request {
            Request::Ping | Request::GetSnapshot | Request::Subscribe => {}
            Request::Forecast { gid } => {
                let plan = self.forecaster.plan(&gid).ok_or_else(|| {
                    ApiError::not_found("nothing can be said about that download yet")
                })?;
                return Ok(Some(Payload::Forecast(plan)));
            }
            Request::ResolveUrl { .. }
            | Request::TestWebhook
            | Request::EnableHttps
            | Request::FindMachines
            | Request::SyncSchedule(_)
            | Request::StopScheduleSync
            | Request::StarlinkHistory { .. }
            | Request::StarlinkEvents
            | Request::StarlinkNetwork
            | Request::StarlinkSky
            | Request::ConnectQbittorrent(_)
            | Request::ForgetQbittorrent
            | Request::InspectTorrent { .. }
            | Request::TorrentDetails { .. }
            | Request::Torrents { .. }
            | Request::TorrentLabels(_)
            | Request::ExportTorrent { .. }
            | Request::AlternativeLimits { .. }
            | Request::TorrentPreferences
            | Request::SetTorrentPreferences { .. } => {
                unreachable!("answered by the daemon handle without the engine")
            }
            Request::AddDownload(add) => return self.add_download(add, resolved).await.map(Some),
            Request::Pause { gid, force } => {
                self.require_current(&gid)?;
                if is_torrent_gid(&gid) {
                    self.torrents.pause(&gid).await?;
                } else {
                    self.aria2.require()?.pause(&gid, force).await?;
                }
                // A manual pause is the user's, not the batch scheduler's.
                self.queue.edit(|queue| queue.set_held(&gid, false));
            }
            Request::Resume { gid } => {
                self.require_current(&gid)?;
                if self.queue.get().is_held(&gid) {
                    // Resuming a scheduler-held download asks for its whole
                    // batch now.
                    let target = BatchTarget::of(self.queue.get().batch(&gid));
                    self.apply_actions(queue::plan_start_batch(&self.current, target))
                        .await?;
                } else if is_torrent_gid(&gid) {
                    self.torrents.resume(&gid).await?;
                } else {
                    self.aria2.require()?.unpause(&gid).await?;
                }
            }
            Request::Cancel { gid, delete_files } => {
                self.require_current(&gid)?;
                self.cancel(&gid, delete_files).await?;
            }
            Request::RemoveHistory { gid } => self.remove_history(&gid).await?,
            Request::MoveDownload { gid, offset } => {
                self.require_current(&gid)?;
                if is_torrent_gid(&gid) {
                    bail!(ApiError::invalid("torrents have no queue position"));
                }
                self.aria2.require()?.change_position(&gid, offset).await?;
            }
            Request::SetBatch { gid, batch } => {
                let batch = validate_queue_batch(batch)?;
                self.require_current(&gid)?;
                self.queue.edit(|queue| queue.set_batch(&gid, batch));
            }
            Request::HoldBatch { target } => {
                validate_queue_batch(target.batch())?;
                self.apply_actions(queue::plan_hold_batch(&self.current, target))
                    .await?;
            }
            Request::StartBatch { target } => {
                validate_queue_batch(target.batch())?;
                self.apply_actions(queue::plan_start_batch(&self.current, target))
                    .await?;
            }
            Request::PauseAll => {
                if let Some(rpc) = self.aria2.rpc() {
                    rpc.pause_all().await?;
                }
                for item in self.current.iter().filter(|item| item.is_torrent()) {
                    if matches!(
                        item.status,
                        DownloadStatus::Active | DownloadStatus::Waiting
                    ) {
                        self.torrents.pause(&item.gid).await?;
                    }
                }
                self.queue.edit(QueueBook::clear_held);
            }
            Request::ResumeAll => {
                if let Some(rpc) = self.aria2.rpc() {
                    rpc.unpause_all().await?;
                }
                for item in self.current.iter().filter(|item| item.is_torrent()) {
                    if item.status == DownloadStatus::Paused {
                        self.torrents.resume(&item.gid).await?;
                    }
                }
            }
            Request::PurgeHistory => {
                if let Some(rpc) = self.aria2.rpc()
                    && let Err(error) = rpc.purge_results().await
                {
                    warn!("failed to purge aria2 results: {error:#}");
                }
                let gids = self.history.get().items.iter().map(|item| item.gid.clone());
                for gid in gids.collect::<Vec<_>>() {
                    self.forget_torrent(&gid).await;
                }
                self.history.edit(|history| {
                    let changed = !history.items.is_empty();
                    history.items.clear();
                    changed
                });
                self.retries.edit(RetryBook::clear);
            }
            Request::UpdateSettings(patch) => {
                let next = self.settings.patched(patch)?;
                self.save_settings(next)?;
            }
        }
        Ok(None)
    }

    fn save_settings(&mut self, next: Settings) -> Result<()> {
        if next != self.settings {
            next.save(&self.app.paths.state_file)?;
            self.settings = next;
        }
        Ok(())
    }

    fn change_schedule(&mut self, change: ScheduleChange) -> Result<()> {
        let next = match change {
            ScheduleChange::Take { shared, source } => {
                self.sync_error = None;
                self.settings.with_schedule(shared, source)?
            }
            ScheduleChange::Stop => {
                self.sync_error = None;
                Settings {
                    schedule_source: None,
                    ..self.settings.clone()
                }
            }
            ScheduleChange::Synced { url, result } => {
                // The answer may arrive after the source was changed.
                let Some(source) = self.settings.schedule_source.clone() else {
                    return Ok(());
                };
                if source.url != url {
                    return Ok(());
                }
                match result {
                    Ok(shared) => {
                        self.sync_error = None;
                        self.settings.with_schedule(shared, Some(source))?
                    }
                    Err(error) => {
                        warn!("schedule sync with {}: {error}", source.name);
                        self.sync_error = Some(error.message);
                        return Ok(());
                    }
                }
            }
        };
        self.save_settings(next)
    }

    async fn add_download(
        &mut self,
        add: AddDownload,
        resolved: Option<ResolvedUrl>,
    ) -> Result<Payload> {
        let batch = validate_queue_batch(add.batch)?;
        let key = add.idempotency_key.as_deref().map(str::trim);
        if let Some(key) = key {
            if key.is_empty() || key.len() > 200 {
                bail!(ApiError::invalid(
                    "idempotency key must contain 1 to 200 characters"
                ));
            }
            if let Some(gid) = self.idempotency.get(key)
                && let Some(item) = self.find(gid)
            {
                return Ok(Payload::Added(AddedDownload {
                    gid: item.gid.clone(),
                    name: item.name.clone(),
                    directory: item
                        .primary_path
                        .as_deref()
                        .and_then(|path| std::path::Path::new(path).parent())
                        .map(|dir| dir.display().to_string())
                        .unwrap_or_default(),
                    created: false,
                    download: Some(item.clone()),
                }));
            }
        }

        let url = add.url.trim().to_string();
        let kind = match links::classify(&url)? {
            Scheme::Magnet => LinkKind::Magnet,
            Scheme::Remote => resolved.as_ref().map_or(LinkKind::File, |r| r.kind),
        };
        let name = match add
            .filename
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
        {
            Some(name) => links::validate_filename(name)?.to_string(),
            None => resolved
                .as_ref()
                .map(|resolved| resolved.suggested_name().to_string())
                .unwrap_or_else(|| links::fallback_name(&url)),
        };
        let directory = match add
            .directory
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            Some(directory) => routing::validate_directory(directory)?,
            None => {
                routing::route(
                    &self.settings.default_download_dir,
                    &self.settings.download_rules,
                    &name,
                )
                .directory
            }
        };
        tokio::fs::create_dir_all(&directory)
            .await
            .map_err(|error| {
                ApiError::invalid(format!("cannot create {}: {error}", directory.display()))
            })?;

        let gid = match kind {
            LinkKind::Magnet | LinkKind::Torrent => {
                if !add.options.is_empty() {
                    bail!(ApiError::invalid(
                        "aria2 options do not apply to torrent downloads"
                    ));
                }
                let gid = self
                    .torrents
                    .add_url(&url, directory.clone(), self.sequential_default())
                    .await?;
                if add.paused {
                    self.torrents.pause(&gid).await?;
                }
                gid
            }
            LinkKind::File => {
                let mut options = Map::new();
                for (key, value) in add.options {
                    validate_option_name(&key)?;
                    options.insert(key, json!(value));
                }
                if let Some(probe) = resolved.as_ref().filter(|p| p.supports_ranges) {
                    let active = self
                        .current
                        .iter()
                        .filter(|item| item.status == DownloadStatus::Active);
                    let share =
                        schedule::effective_limit(Local::now(), &self.settings).map(|bps| {
                            bps / (active.clone().count() as u64 + 1)
                                .min(u64::from(self.settings.queue_slots.max(1)))
                        });
                    let origin = reqwest::Url::parse(&url)?.origin();
                    let rate = active
                        .filter_map(|item| {
                            let source = reqwest::Url::parse(item.source_uri.as_ref()?).ok()?;
                            (source.origin() == origin).then_some(
                                item.download_speed_bps / u64::from(item.connections?.max(1)),
                            )
                        })
                        .max()
                        .unwrap_or_default();
                    tune_http(
                        &mut options,
                        probe.total_bytes.unwrap_or_default(),
                        self.app.config.daemon.auto_connections,
                        share,
                        rate,
                    );
                }
                options.insert("dir".into(), json!(directory.display().to_string()));
                options.insert("out".into(), json!(name));
                if add.paused {
                    options.insert("pause".into(), json!("true"));
                }
                let rpc = self.aria2.require()?;
                let gid = rpc.add_uri(&url, options).await?;
                save_session(rpc).await;
                gid
            }
        };
        info!("added {name} as {gid}");
        let bytes = resolved.as_ref().filter(|_| kind == LinkKind::File);
        let bytes = bytes.and_then(|resolved| resolved.total_bytes);
        self.queue
            .edit(|queue| queue.set_batch(&gid, batch) | queue.set_bytes(&gid, bytes));
        if let Some(key) = key {
            self.idempotency.insert(key.to_string(), gid.clone());
        }
        Ok(Payload::Added(AddedDownload {
            gid,
            name,
            directory: directory.display().to_string(),
            created: true,
            download: None,
        }))
    }

    async fn add_torrent_file(
        &mut self,
        bytes: Vec<u8>,
        directory: Option<String>,
        sequential: Option<bool>,
    ) -> Result<Option<Payload>> {
        let directory = match directory {
            Some(directory) => routing::validate_directory(&directory)?,
            None => routing::expand_home(&self.settings.default_download_dir),
        };
        let sequential = sequential.unwrap_or_else(|| self.sequential_default());
        let gid = self
            .torrents
            .add_bytes(bytes, directory.clone(), sequential)
            .await?;
        Ok(Some(Payload::Added(AddedDownload {
            name: gid.clone(),
            gid,
            directory: directory.display().to_string(),
            created: true,
            download: None,
        })))
    }

    fn sequential_default(&self) -> bool {
        self.settings.torrent_streaming_mode != TorrentStreamingMode::Off
    }

    async fn cancel(&mut self, gid: &str, delete_files: bool) -> Result<()> {
        if is_torrent_gid(gid) {
            self.torrents.cancel(gid, delete_files).await?;
        } else {
            let rpc = self.aria2.require()?;
            let files = if delete_files {
                rpc.files(gid).await?
            } else {
                Vec::new()
            };
            rpc.force_remove(gid).await?;
            save_session(rpc).await;
            for path in files.into_iter().filter_map(|file| file.path) {
                for path in [path.clone(), format!("{path}.aria2")] {
                    if let Err(error) = tokio::fs::remove_file(&path).await
                        && error.kind() != std::io::ErrorKind::NotFound
                    {
                        self.warnings
                            .push(format!("failed to delete {path}: {error}"));
                    }
                }
            }
        }
        self.retries.edit(|retries| retries.forget_gid(gid));
        self.queue.edit(|queue| queue.forget(gid));
        Ok(())
    }

    async fn remove_history(&mut self, gid: &str) -> Result<()> {
        if !self
            .history
            .edit(|history| history::remove(&mut history.items, gid))
        {
            bail!(ApiError::not_found(format!("{gid} is not in history")));
        }
        if is_torrent_gid(gid) {
            self.forget_torrent(gid).await;
        } else if let Some(rpc) = self.aria2.rpc() {
            // aria2 may already have forgotten it; that is fine.
            let _ = rpc.remove_result(gid).await;
        }
        self.retries.edit(|retries| retries.forget_gid(gid));
        self.queue.edit(|queue| queue.forget(gid));
        Ok(())
    }

    /// Drop a finished torrent from the session (keeping its files) so it
    /// does not come back into history on the next pass.
    async fn forget_torrent(&mut self, gid: &str) {
        if is_torrent_gid(gid)
            && self.torrent_list.iter().any(|torrent| torrent.gid == gid)
            && let Err(error) = self.torrents.cancel(gid, false).await
        {
            warn!("failed to drop finished torrent {gid}: {error:#}");
        }
    }

    /// Carry out batch scheduler decisions, returning `(gid, held)` for the
    /// ones that took effect. Failures are collected rather than aborting.
    async fn run_actions(
        &mut self,
        actions: Vec<QueueAction>,
    ) -> (Vec<(String, bool)>, Vec<String>) {
        let mut applied = Vec::new();
        let mut failures = Vec::new();
        for action in actions {
            let (gid, held, result) = match action {
                QueueAction::KeepPausedByUser { gid } => (gid, false, Ok(())),
                QueueAction::Hold { gid } => {
                    let result = self.pause_any(&gid).await;
                    (gid, true, result)
                }
                QueueAction::HoldByUser { gid } => {
                    let result = self.pause_any(&gid).await;
                    (gid, false, result)
                }
                QueueAction::Release { gid } => {
                    let result = self.resume_any(&gid).await;
                    (gid, false, result)
                }
            };
            match result {
                Ok(()) => {
                    self.queue.edit(|queue| queue.set_held(&gid, held));
                    applied.push((gid, held));
                }
                Err(error) => failures.push(format!("{gid}: {error:#}")),
            }
        }
        (applied, failures)
    }

    async fn apply_actions(&mut self, actions: Vec<QueueAction>) -> Result<()> {
        let (_, failures) = self.run_actions(actions).await;
        if !failures.is_empty() {
            bail!(
                "some downloads could not be updated: {}",
                failures.join("; ")
            );
        }
        Ok(())
    }

    async fn pause_any(&self, gid: &str) -> Result<()> {
        if is_torrent_gid(gid) {
            self.torrents.pause(gid).await
        } else {
            self.aria2.require()?.pause(gid, true).await
        }
    }

    async fn resume_any(&self, gid: &str) -> Result<()> {
        if is_torrent_gid(gid) {
            self.torrents.resume(gid).await
        } else {
            self.aria2.require()?.unpause(gid).await
        }
    }

    fn find(&self, gid: &str) -> Option<&DownloadItem> {
        self.current
            .iter()
            .chain(&self.history.get().items)
            .find(|item| item.gid == gid)
    }

    fn require_current(&self, gid: &str) -> Result<()> {
        if self.current.iter().any(|item| item.gid == gid) {
            Ok(())
        } else {
            bail!(ApiError::not_found(format!(
                "no queued download has GID {gid}"
            )))
        }
    }

    /* -------------------------------------------------------------------- */
    /* Reconciliation                                                       */
    /* -------------------------------------------------------------------- */

    async fn reconcile(&mut self) {
        let started = Instant::now();
        let whole_limit = schedule::effective_limit(Local::now(), &self.settings);
        let limit = self.qbt_view.borrow().engine_limit(whole_limit);
        if self.torrent_limit != Some(limit) {
            self.torrents.apply_download_limit(limit);
            self.torrent_limit = Some(limit);
        }
        let rpc = self.aria2.poll(limit, self.settings.queue_slots).await;

        let mut fresh = false;
        let (mut current, stopped, global) = match &rpc {
            Some(rpc) => match fetch_aria2(rpc, &self.app.config.daemon).await {
                Ok(lists) => {
                    fresh = true;
                    lists
                }
                Err(error) => {
                    warn!("failed to read aria2 state: {error:#}");
                    self.aria2.note_error(format!("{error:#}"));
                    // aria2 stops answering while it allocates big files. Its
                    // downloads are still there, so keep showing them.
                    let known = self.current.iter().filter(|item| !item.is_torrent());
                    (known.cloned().collect(), Vec::new(), GlobalStats::default())
                }
            },
            None => Default::default(),
        };
        self.torrent_list = self.torrents.snapshot();
        current.extend(torrent_engine::current_items(&self.torrent_list));
        let finished = stopped
            .into_iter()
            .chain(torrent_engine::terminal_items(&self.torrent_list))
            .collect::<Vec<_>>();
        self.history.edit(|history| {
            let merged = history::merge_terminal_events(&history.items, finished);
            let changed = merged != history.items;
            history.items = merged;
            changed
        });

        queue::attach_metadata(self.queue.get(), &mut current);
        let (active_batch, actions) = queue::plan_batch_policy(&current);
        let (applied, failures) = self.run_actions(actions).await;
        for failure in failures {
            warn!("batch scheduler: {failure}");
        }
        for (gid, held) in applied {
            if let Some(item) = current.iter_mut().find(|item| item.gid == gid) {
                item.queue_held = held;
                item.status = if held {
                    DownloadStatus::Paused
                } else if item.status == DownloadStatus::Paused {
                    DownloadStatus::Waiting
                } else {
                    item.status
                };
            }
        }
        self.queue_summary =
            queue::summarize_queue(self.settings.queue_slots, active_batch, &current);
        self.speed.refresh(started, &mut current);
        // The sum of the smoothed rows is steadier than aria2's own total.
        self.global = GlobalStats {
            download_speed_bps: current
                .iter()
                .filter(|item| item.status == DownloadStatus::Active)
                .map(|item| item.download_speed_bps)
                .sum(),
            upload_speed_bps: global.upload_speed_bps
                + self
                    .torrent_list
                    .iter()
                    .map(|t| t.upload_speed_bps)
                    .sum::<u64>(),
            num_active: count(&current, DownloadStatus::Active),
            num_waiting: count(&current, DownloadStatus::Waiting),
            num_stopped: self.history.get().items.len() as u64,
        };
        self.current = current;
        self.forecast();
        self.qbt.update(EngineView {
            enabled: self.settings.qbittorrent_enabled,
            torrents_to: self.settings.qbittorrent_torrents_to,
            sync_speed: self.settings.qbittorrent_sync_speed,
            limit: whole_limit,
            downloading: self.global.num_active > 0,
            speed: self.global.download_speed_bps,
            web_port: self.settings.web_ui_port,
        });

        self.starlink.configure(self.starlink_settings());
        self.announce_outages();

        let daily_failures = self.process_retries(rpc.as_ref()).await;
        // Without an answer from aria2, a missing download isn't a gone one:
        // pruning then would lose every batch number and hold.
        if fresh {
            self.prune_queue();
        }
        self.notify(&daily_failures);
        self.flush();
        self.publish();
        debug!("reconciled in {:?}", started.elapsed());
    }

    /// Work out when everything will be done. Every other pass is plenty, and a
    /// change in the queue doesn't wait.
    fn forecast(&mut self) {
        const EVERY: Duration = Duration::from_millis(1_900);
        let known = self.forecaster.forecasts();
        let new = self
            .current
            .iter()
            .any(|item| item.status == DownloadStatus::Active && !known.contains_key(&item.gid));
        let due = self.forecast_at.is_none_or(|at| at.elapsed() >= EVERY);
        if due || new {
            self.forecast_at = Some(Instant::now());
            let now = Local::now();
            let qbt = self.qbt_view.borrow().clone();
            let status = &qbt.status;
            self.forecaster.update(&View {
                now,
                scheduler: &schedule::snapshot(now, &self.settings),
                slots: self.settings.queue_slots,
                active_batch: self.queue_summary.active_batch,
                downloads: &self.current,
                history: &self.history.get().items,
                torrents: &qbt.torrents,
                qbt: QbtSide {
                    local: status.local,
                    shares: status.local && status.speed.sync,
                    ceiling: status.speed.own_limit_bps,
                    slots: status.download_slots,
                },
                outages: self.starlink_view.borrow().outages,
            });
            if let Some(learned) = self.forecaster.take_learned()
                && let Err(error) = persist::save_json(&self.app.paths.eta_file, &learned)
            {
                warn!("failed to save what was learned about the line: {error:#}");
            }
        }
        // Everything that shows a time left shows this one.
        for item in &mut self.current {
            let forecast = self.forecaster.forecasts().get(&item.gid);
            item.eta_seconds = forecast
                .map(|forecast| forecast.likely)
                .or(item.eta_seconds);
        }
    }

    /// Resubmit failed downloads that are due, returning the GIDs that just
    /// switched to daily retries.
    async fn process_retries(&mut self, rpc: Option<&Rpc>) -> Vec<String> {
        let now = Utc::now();
        let history = &self.history.get().items;
        let scheduled = self.retries.edit(|retries| {
            let scheduled = retries.observe(history, now);
            (scheduled.changed, scheduled.went_daily)
        });
        let Some(rpc) = rpc else {
            return scheduled.1;
        };
        for (key, entry) in self.retries.get().due(now) {
            match rpc.add_uri(&entry.source_uri, entry.options()).await {
                Ok(gid) => {
                    info!("retrying {} as {gid}", entry.source_uri);
                    self.queue.edit(|queue| queue.set_batch(&gid, entry.batch));
                    self.retries.edit(|retries| retries.resubmitted(&key, gid));
                    let _ = rpc.remove_result(&entry.current_gid).await;
                }
                Err(error) => {
                    warn!("failed to retry {}: {error:#}", entry.source_uri);
                    let later = now + chrono::Duration::minutes(1);
                    self.retries.edit(|retries| retries.postpone(&key, later));
                }
            }
        }
        scheduled.1
    }

    /// Forget queue bookkeeping for downloads that no longer exist.
    fn prune_queue(&mut self) {
        let live = self
            .current
            .iter()
            .chain(&self.history.get().items)
            .flat_map(|item| [Some(item.gid.as_str()), item.belongs_to.as_deref()])
            .flatten()
            .map(str::to_string)
            .collect::<HashSet<_>>();
        self.queue
            .edit(|queue| queue.retain(|gid| live.contains(gid)));
    }

    /// Send alerts for torrents AriaTUI added that finished.
    fn announce_torrents(&mut self) {
        let view = self.qbt_view.borrow_and_update().clone();
        let finished = view.finished.iter().skip(self.qbt_announced);
        let messages = finished
            .filter_map(|hash| view.find(hash))
            .map(|torrent| notify::describe(&torrent.as_download()))
            .collect();
        self.qbt_announced = view.finished.len();
        self.post_alerts(messages);
    }

    fn starlink_settings(&self) -> StarlinkSettings {
        StarlinkSettings {
            enabled: self.settings.starlink_enabled,
            dish: self.settings.starlink_dish.clone(),
            router: self.settings.starlink_router.clone(),
            alerts: self.settings.starlink_alerts,
        }
    }

    /// Say that Starlink was down, once it is back: before that, nothing gets
    /// out.
    fn announce_outages(&mut self) {
        let view = self.starlink_view.borrow().clone();
        let ended = view.recovered.iter().skip(self.starlink_announced);
        let messages = ended
            .filter(|(seconds, _)| self.settings.starlink_alerts && *seconds >= MIN_OUTAGE)
            .map(|(seconds, why)| notify::Message {
                title: "Starlink is back".into(),
                body: format!(
                    "It was down for {}. Reason: {why}.",
                    format_eta(Some(seconds.round() as u64))
                ),
            })
            .collect();
        self.starlink_announced = view.recovered.len();
        self.post_alerts(messages);
    }

    fn notify(&mut self, daily_failures: &[String]) {
        let messages = self.notifier.observe(
            &self.history.get().items,
            self.aria2.status().restart_count,
            daily_failures,
        );
        self.post_alerts(messages);
    }

    fn post_alerts(&self, messages: Vec<notify::Message>) {
        let Some(hook) = Webhook::configured(
            &self.settings.discord_webhook_url,
            self.settings.webhook_ping_mode,
            &self.settings.webhook_ping_id,
        ) else {
            return;
        };
        for message in messages {
            let hook = hook.clone();
            tokio::spawn(async move {
                if let Err(error) = hook.post(&message.title, &message.body).await {
                    warn!("failed to send webhook notification: {error:#}");
                }
            });
        }
    }

    fn flush(&mut self) {
        self.queue.flush();
        self.retries.flush();
        self.history.flush();
    }

    fn publish(&mut self) {
        let snapshot = Arc::new(self.build_snapshot());
        self.published.send_replace(snapshot);
    }

    /// The torrents, with the forecast instead of qBittorrent's own guess, which
    /// knows neither the schedule nor what else is downloading.
    fn forecast_torrents(&self, torrents: &[Torrent]) -> Vec<Torrent> {
        let forecasts = self.forecaster.forecasts();
        let mut torrents = torrents.to_vec();
        for torrent in &mut torrents {
            if let Some(forecast) = forecasts.get(&qbt::model::gid(&torrent.hash)) {
                torrent.eta_seconds = Some(forecast.likely);
            }
        }
        torrents
    }

    fn build_snapshot(&mut self) -> Snapshot {
        let settings = &self.settings;
        let paths = &self.app.paths;
        let web = self.web.borrow().clone();
        let qbt = self.qbt_view.borrow().clone();
        let mut history = self.history.get().items.clone();
        queue::attach_metadata(self.queue.get(), &mut history);
        let mut star = self.starlink_view.borrow().status.clone();
        star.settings = self.starlink_settings();
        let mut scheduler = schedule::snapshot(Local::now(), settings);
        if let Some(source) = &mut scheduler.source {
            source.error = self.sync_error.clone();
        }
        Snapshot {
            daemon: DaemonInfo {
                pid: std::process::id(),
                socket_path: paths.socket_path.display().to_string(),
                state_path: paths.state_file.display().to_string(),
                config_path: paths.config_file.display().to_string(),
                executable_path: self.app.executable.display().to_string(),
                build_id: self.app.build_id.clone(),
            },
            aria2: self.aria2.status(),
            scheduler,
            torrents: TorrentSettingsSnapshot {
                mode: settings.torrent_streaming_mode,
                head_size_mib: settings.torrent_head_size_mib,
                tail_size_mib: settings.torrent_tail_size_mib,
                downloads: self.torrent_list.clone(),
            },
            routing: RoutingSnapshot {
                default_download_dir: settings.default_download_dir.clone(),
                rules: settings.download_rules.clone(),
            },
            webhooks: WebhookSnapshot {
                discord_webhook_url: settings.discord_webhook_url.clone(),
                enabled: !settings.discord_webhook_url.is_empty(),
                ping_mode: settings.webhook_ping_mode,
                ping_id: (!settings.webhook_ping_id.is_empty())
                    .then(|| settings.webhook_ping_id.clone()),
            },
            web_ui: WebUiSnapshot {
                enabled: settings.web_ui_enabled,
                bind_address: settings.web_ui_bind_address.clone(),
                port: settings.web_ui_port,
                status: web.status,
                url: web.url,
                last_error: web.last_error,
                allow_tailnet: settings.web_ui_allow_tailnet,
                trusted_networks: settings.web_ui_trusted_networks.clone(),
                allowed_hosts: settings.web_ui_allowed_hosts.clone(),
                tailscale: web.tailscale,
                lan: web.lan,
                host_name: pairing::HOST_NAME.clone(),
                device_id: pairing::DEVICE_ID.clone(),
                recent_clients: web.recent_clients,
            },
            global: self.global.clone(),
            queue: self.queue_summary.clone(),
            current_downloads: self.current.clone(),
            history_downloads: history,
            warnings: self.warnings.current(),
            forecasts: self.forecaster.forecasts().clone(),
            starlink: star,
            qbittorrent: qbt.status.clone(),
            qbt_torrents: self.forecast_torrents(&qbt.torrents),
        }
    }
}

type Aria2Lists = (Vec<DownloadItem>, Vec<DownloadItem>, GlobalStats);

async fn fetch_aria2(rpc: &Rpc, config: &crate::config::DaemonConfig) -> Result<Aria2Lists> {
    let (active, waiting, stopped, global) = tokio::try_join!(
        rpc.active(),
        rpc.waiting(config.waiting_limit),
        rpc.stopped(config.stopped_history_limit),
        rpc.global_stat(),
    )?;
    let current = active
        .into_iter()
        .chain(waiting)
        .map(|status| status.into_item())
        .collect();
    let stopped = stopped
        .into_iter()
        .map(|status| status.into_item())
        .collect();
    Ok((current, stopped, global))
}

async fn save_session(rpc: &Rpc) {
    if let Err(error) = rpc.save_session().await {
        warn!("failed to save the aria2 session: {error:#}");
    }
}

fn count(items: &[DownloadItem], status: DownloadStatus) -> u64 {
    items.iter().filter(|item| item.status == status).count() as u64
}

fn validate_option_name(name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    if !valid {
        bail!(ApiError::invalid(format!(
            "invalid aria2 option name '{name}'"
        )));
    }
    if matches!(name, "dir" | "out" | "pause") {
        bail!(ApiError::invalid(format!(
            "aria2 option '{name}' is set by the directory, filename, and paused fields"
        )));
    }
    Ok(())
}

// Plan once at admission. Changing split on a live aria2 transfer can restart it.
fn tune_http(
    options: &mut Map<String, serde_json::Value>,
    bytes: u64,
    cap: u8,
    share: Option<u64>,
    rate: u64,
) {
    const MIB: u64 = 1 << 20;
    if cap == 0
        || ["split", "max-connection-per-server", "min-split-size"]
            .iter()
            .any(|key| options.contains_key(*key))
    {
        return;
    }
    let file_limit = options
        .get("max-download-limit")
        .and_then(|v| crate::units::parse_limit(v.as_str()?).ok().flatten())
        .filter(|n| *n > 0);
    // Avoid multiplying slow-start samples into a large connection count.
    let budget = share
        .into_iter()
        .chain(file_limit)
        .min()
        .map_or(16, |bps| bps.div_ceil(rate.max(2 * MIB)));
    let count = (bytes / (16 * MIB))
        .min(u64::from(cap))
        .min(budget)
        .clamp(1, 16);
    for key in ["split", "max-connection-per-server"] {
        options.insert(key.into(), json!(count.to_string()));
    }
}

/// Recent problems for the UI, dropped after a while.
#[derive(Debug, Default)]
struct Warnings(VecDeque<(Instant, String)>);

impl Warnings {
    const KEEP: Duration = Duration::from_secs(10 * 60);
    const MAX: usize = 8;

    fn push(&mut self, message: String) {
        warn!("{message}");
        self.0.push_back((Instant::now(), message));
        while self.0.len() > Self::MAX {
            self.0.pop_front();
        }
    }

    fn current(&mut self) -> Vec<String> {
        self.0.retain(|(at, _)| at.elapsed() < Self::KEEP);
        self.0.iter().map(|(_, message)| message.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_splits_respect_size_speed_and_overrides() {
        const M: u64 = 1 << 20;
        for (size, limit, rate, expected) in [
            (0, None, 0, "1"),
            (31, None, 0, "1"),
            (32, None, 0, "2"),
            (512, None, 0, "8"),
            (512, Some(10 * M), 4 * M, "3"),
            (512, Some(M), 0, "1"),
        ] {
            let mut options = Map::new();
            tune_http(&mut options, size * M, 8, limit, rate);
            assert_eq!(options["split"], expected);
            assert_eq!(options["max-connection-per-server"], expected);
        }
        let mut options = Map::new();
        options.insert("max-download-limit".into(), json!("4M"));
        tune_http(&mut options, 512 * M, 8, None, 0);
        assert_eq!(options["split"], "2");
        options.remove("split");
        tune_http(&mut options, 512 * M, 8, None, 0);
        assert!(!options.contains_key("split"));
    }

    #[test]
    fn option_names_are_checked() {
        validate_option_name("max-connection-per-server").unwrap();
        assert!(validate_option_name("Header").is_err());
        assert!(validate_option_name("dir").is_err());
        assert!(validate_option_name("").is_err());
    }

    #[test]
    fn warnings_are_bounded() {
        let mut warnings = Warnings::default();
        for index in 0..20 {
            warnings.push(format!("problem {index}"));
        }
        let current = warnings.current();
        assert_eq!(current.len(), Warnings::MAX);
        assert_eq!(current.last().unwrap(), "problem 19");
    }
}
