//! The background daemon: owns aria2c and the torrent engine, serves the
//! Unix socket, and runs the optional web UI.

mod aria2;
mod engine;
pub mod fleet;
pub mod lock;
mod notify;
mod probe;
pub mod queue;
mod retry;
mod server;
pub mod service;

use std::{path::PathBuf, sync::Arc, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use color_eyre::eyre::{Context, Result};
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::{Notify, mpsc, oneshot, watch},
};
use tracing::{info, warn};

use self::{
    engine::{Command, Engine},
    fleet::{Fleet, ScheduleChange},
};
use crate::{
    api::{
        AddDownload, ApiError, ExportedTorrent, LinkKind, Payload, Request, ResolvedUrl, Snapshot,
    },
    config::AppConfig,
    paths::AppPaths,
    qbt::{self, Qbt, model::TorrentAction},
    starlink,
    state::Settings,
    web::{self, WebRuntime},
    webhook::Webhook,
};

/// What every part of the program knows about this installation.
#[derive(Debug)]
pub struct AppContext {
    pub paths: AppPaths,
    pub config: AppConfig,
    pub executable: PathBuf,
    pub build_id: String,
}

/// A cheap, cloneable way to talk to the engine.
#[derive(Clone)]
pub struct DaemonHandle {
    commands: mpsc::Sender<Command>,
    snapshots: watch::Receiver<Arc<Snapshot>>,
    prober: probe::Prober,
    network: Arc<Notify>,
    fleet: Fleet,
    qbt: Qbt,
    starlink: starlink::Watcher,
}

impl DaemonHandle {
    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.snapshots.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.snapshots.clone()
    }

    pub async fn resolve(&self, url: &str) -> Result<ResolvedUrl, ApiError> {
        self.prober.resolve(url).await
    }

    pub async fn request(&self, request: Request) -> Result<Option<Payload>, ApiError> {
        let resolved = match &request {
            Request::ResolveUrl { url } => {
                return self.resolve(url).await.map(|r| Some(Payload::Resolved(r)));
            }
            Request::TestWebhook => return self.test_webhook().await.map(|()| None),
            Request::EnableHttps => return self.enable_https().await.map(|()| None),
            Request::FindMachines => {
                let own = &self.snapshot().web_ui;
                return Ok(Some(Payload::Machines(self.fleet.find(own).await)));
            }
            Request::SyncSchedule(sync) => {
                let own = &self.snapshot().web_ui;
                return match self.fleet.sync(sync.clone(), own).await? {
                    Some(change) => self.change_schedule(change).await,
                    None => Ok(None),
                };
            }
            Request::StopScheduleSync => {
                return self.change_schedule(ScheduleChange::Stop).await;
            }
            Request::AddDownload(add) => return self.add(add.clone()).await,
            Request::Pause { gid, .. } | Request::Resume { gid } | Request::Cancel { gid, .. }
                if let Some(hash) = qbt::model::hash_of(gid) =>
            {
                let action = match &request {
                    Request::Pause { .. } => TorrentAction::Stop,
                    Request::Cancel { delete_files, .. } => TorrentAction::Delete {
                        delete_files: *delete_files,
                    },
                    _ => TorrentAction::Start,
                };
                return self.qbt.act(&[hash.into()], &action).await.map(|()| None);
            }
            Request::Torrents { hashes, action } => {
                return self.qbt.act(hashes, action).await.map(|()| None);
            }
            Request::TorrentLabels(change) => {
                return self.qbt.change_labels(change).await.map(|()| None);
            }
            Request::AlternativeLimits { enabled } => {
                return self.qbt.alternative_limits(*enabled).await.map(|()| None);
            }
            Request::ConnectQbittorrent(login) => {
                return self.qbt.sign_in(login.clone()).await.map(|()| None);
            }
            Request::ForgetQbittorrent => {
                self.qbt.forget().await;
                return Ok(None);
            }
            Request::InspectTorrent { url, file } => {
                let bytes = match file {
                    Some(file) => decode_file(file)?,
                    None => self.prober.torrent(url).await?,
                };
                let meta = self.qbt.inspect(&bytes).await?;
                return Ok(Some(Payload::TorrentMeta(meta)));
            }
            Request::TorrentDetails { hash } => {
                let details = self.qbt.details(hash).await?;
                return Ok(Some(Payload::TorrentDetails(details)));
            }
            Request::ExportTorrent { hash } => {
                let file = self.qbt.export(hash).await?;
                let view = self.qbt.view();
                let name = view.find(hash).map_or(hash.as_str(), |t| t.name.as_str());
                return Ok(Some(Payload::TorrentFile(ExportedTorrent {
                    name: format!("{name}.torrent"),
                    file: BASE64.encode(file),
                })));
            }
            Request::StarlinkHistory { window } => {
                let history = self.starlink.history(*window).await?;
                return Ok(Some(Payload::StarlinkHistory(history)));
            }
            Request::StarlinkEvents => {
                return self
                    .starlink
                    .events()
                    .await
                    .map(|e| Some(Payload::StarlinkEvents(e)));
            }
            Request::StarlinkNetwork => {
                return self
                    .starlink
                    .network()
                    .await
                    .map(|n| Some(Payload::StarlinkNetwork(n)));
            }
            Request::StarlinkSky => {
                return self
                    .starlink
                    .sky()
                    .await
                    .map(|sky| Some(Payload::StarlinkSky(sky)));
            }
            Request::TorrentPreferences => {
                let groups = self.qbt.preferences().await?;
                return Ok(Some(Payload::TorrentPreferences(groups)));
            }
            Request::SetTorrentPreferences { values } => {
                return self.qbt.set_preferences(values).await.map(|()| None);
            }
            _ => None,
        };
        self.call(|reply| Command::Request {
            request,
            resolved,
            reply,
        })
        .await
    }

    /// Queue a link or a `.torrent` file with whichever engine should have it.
    async fn add(&self, mut add: AddDownload) -> Result<Option<Payload>, ApiError> {
        let mut file = add
            .torrent_file
            .take()
            .map(|file| decode_file(&file))
            .transpose()?;
        let mut resolved = None;
        if file.is_none() && crate::links::is_http(&add.url) {
            resolved = Some(self.resolve(&add.url).await?);
        }
        let kind = match &resolved {
            Some(resolved) => resolved.kind,
            None if file.is_some() => LinkKind::Torrent,
            None if add.url.trim_start().starts_with("magnet:") => LinkKind::Magnet,
            None => LinkKind::File,
        };
        if kind == LinkKind::File || !self.qbt.takes(add.torrent.to).await {
            if let Some(bytes) = file {
                let bytes_ok = qbt::parse_torrent(&bytes).map(|_| bytes)?;
                return self
                    .add_torrent_file(bytes_ok, add.directory, Some(add.torrent.sequential))
                    .await;
            }
            return self
                .call(|reply| Command::Request {
                    request: Request::AddDownload(add),
                    resolved,
                    reply,
                })
                .await;
        }
        // A batch only orders AriaTUI's own downloads, so it is left out.
        if !add.options.is_empty() {
            return Err(ApiError::invalid(
                "aria2 options don't apply to torrents in qBittorrent",
            ));
        }
        if kind == LinkKind::Torrent && file.is_none() {
            file = Some(self.prober.torrent(&add.url).await?);
        }
        let added = self.qbt.add(&add, file).await?;
        info!("added {} to qBittorrent", added.name);
        Ok(Some(Payload::Added(added)))
    }

    pub fn qbt(&self) -> &Qbt {
        &self.qbt
    }

    /// Add a `.torrent` file's contents (the qBittorrent API uploads these).
    pub async fn add_torrent_file(
        &self,
        bytes: Vec<u8>,
        directory: Option<String>,
        sequential: Option<bool>,
    ) -> Result<Option<Payload>, ApiError> {
        self.call(|reply| Command::AddTorrentFile {
            bytes,
            directory,
            sequential,
            reply,
        })
        .await
    }

    pub async fn set_sequential(&self, info_hash: String, enabled: bool) {
        let _ = self
            .commands
            .send(Command::SetSequential { info_hash, enabled })
            .await;
    }

    async fn call(
        &self,
        command: impl FnOnce(oneshot::Sender<engine::Reply>) -> Command,
    ) -> Result<Option<Payload>, ApiError> {
        let (reply, response) = oneshot::channel();
        let stopped = || ApiError::unavailable("the daemon is shutting down");
        self.commands
            .send(command(reply))
            .await
            .map_err(|_| stopped())?;
        response.await.map_err(|_| stopped())?
    }

    async fn change_schedule(&self, change: ScheduleChange) -> Result<Option<Payload>, ApiError> {
        self.call(|reply| Command::Schedule { change, reply }).await
    }

    /// Resolves when addresses should be looked up again right away.
    pub async fn network_changed(&self) {
        self.network.notified().await;
    }

    async fn enable_https(&self) -> Result<(), ApiError> {
        let web = self.snapshot().web_ui.clone();
        if !web.enabled {
            return Err(ApiError::invalid("turn on the web UI first"));
        }
        if web.tailscale.https_url.is_none() {
            web::serve_https(web.port).await?;
            self.network.notify_one();
        }
        Ok(())
    }

    async fn test_webhook(&self) -> Result<(), ApiError> {
        let snapshot = self.snapshot();
        let hooks = &snapshot.webhooks;
        let hook = Webhook::configured(
            &hooks.discord_webhook_url,
            hooks.ping_mode,
            hooks.ping_id.as_deref().unwrap_or_default(),
        )
        .ok_or_else(|| ApiError::invalid("set a Discord webhook URL first"))?;
        hook.post(
            "AriaTUI test notification",
            "If you can read this, download notifications will arrive here.",
        )
        .await
        .map_err(|error| ApiError::unavailable(format!("{error:#}")))
    }
}

fn decode_file(file: &str) -> Result<Vec<u8>, ApiError> {
    BASE64
        .decode(file.trim())
        .ok()
        .filter(|bytes| bytes.len() <= qbt::MAX_TORRENT_BYTES)
        .ok_or_else(|| ApiError::invalid("that isn't a .torrent file"))
}

pub async fn run(app: AppContext) -> Result<()> {
    let app = Arc::new(app);
    app.paths.ensure_dirs()?;
    let _lock = lock::InstanceLock::acquire(
        &app.paths.daemon_lock_file,
        &lock::RunningDaemon {
            pid: std::process::id(),
            build_id: app.build_id.clone(),
            executable: app.executable.display().to_string(),
        },
    )?;
    // Files older versions kept next to the socket.
    for stale in [".daemon", ".snapshot"] {
        let _ = std::fs::remove_file(app.paths.runtime_dir.join(stale));
    }
    let settings = Settings::load_or_create(&app.paths.state_file)?;
    let listener = server::bind(&app.paths.socket_path)?;

    let qbt = Qbt::new(&app.paths.qbittorrent_file);
    let starlink = starlink::Watcher::new(app.paths.starlink_file.clone());
    let (web_tx, web_rx) = watch::channel(WebRuntime::default());
    let (engine, snapshots) =
        Engine::new(app.clone(), settings, web_rx, qbt.clone(), starlink.clone())
            .await
            .wrap_err("failed to start the download engine")?;
    let (commands, receiver) = mpsc::channel(64);
    let handle = DaemonHandle {
        prober: probe::Prober::new(Duration::from_secs(
            app.config.daemon.rpc_request_timeout_secs.max(2),
        )),
        commands,
        snapshots,
        network: Arc::default(),
        fleet: Fleet::new(),
        qbt: qbt.clone(),
        starlink: starlink.clone(),
    };
    let engine_task = tokio::spawn(engine.run(receiver));
    let follow_task = tokio::spawn(fleet::follow(handle.clone()));
    let starlink_task = tokio::spawn(starlink.run());
    let qbt_task = tokio::spawn(qbt.clone().run());
    info!("daemon listening on {}", app.paths.socket_path.display());

    let mut terminate = signal(SignalKind::terminate())?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let outcome = tokio::select! {
        result = server::serve(listener, handle.clone()) => result,
        result = web::supervise(handle.clone(), web_tx) => result,
        _ = terminate.recv() => { info!("received SIGTERM"); Ok(()) }
        _ = interrupt.recv() => { info!("received SIGINT"); Ok(()) }
    };

    follow_task.abort();
    qbt_task.abort();
    starlink_task.abort();
    if tokio::time::timeout(Duration::from_secs(3), qbt.release())
        .await
        .is_err()
    {
        warn!("could not give qBittorrent its own limits back in time");
    }
    let (done, stopped) = oneshot::channel();
    if handle
        .commands
        .send(Command::Shutdown { done })
        .await
        .is_ok()
        && tokio::time::timeout(Duration::from_secs(10), stopped)
            .await
            .is_err()
    {
        warn!("the engine did not stop in time");
    }
    engine_task.abort();
    let _ = std::fs::remove_file(&app.paths.socket_path);
    outcome
}
