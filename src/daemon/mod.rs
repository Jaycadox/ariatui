//! The background daemon: owns aria2c and the torrent engine, serves the
//! Unix socket, and runs the optional web UI.

mod aria2;
mod engine;
mod fleet;
pub mod lock;
mod notify;
mod probe;
pub mod queue;
mod retry;
mod server;
pub mod service;

use std::{path::PathBuf, sync::Arc, time::Duration};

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
    api::{ApiError, Payload, Request, ResolvedUrl, Snapshot},
    config::AppConfig,
    paths::AppPaths,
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
            Request::AddDownload(add) if crate::links::is_http(&add.url) => {
                Some(self.resolve(&add.url).await?)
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

    let (web_tx, web_rx) = watch::channel(WebRuntime::default());
    let (engine, snapshots) = Engine::new(app.clone(), settings, web_rx)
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
    };
    let engine_task = tokio::spawn(engine.run(receiver));
    let follow_task = tokio::spawn(fleet::follow(handle.clone()));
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
