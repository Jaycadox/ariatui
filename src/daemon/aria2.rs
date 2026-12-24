//! The managed `aria2c` process and its JSON-RPC interface.
//!
//! [`Aria2`] is a small state machine: the process is either running, or
//! down with a time to try again. Each daemon tick calls [`Aria2::poll`],
//! which notices exits and respawns with backoff.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::{Duration, Instant},
};

use color_eyre::eyre::{Context, Result, bail, eyre};
use rand::{RngExt, distr::Alphanumeric};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, BufReader},
    process::{Child, Command},
};
use tracing::{info, warn};

use crate::{
    api::{ApiError, Aria2Lifecycle, Aria2Status, DownloadItem, DownloadStatus, GlobalStats},
    config::DaemonConfig,
    routing::expand_home,
};

/* ------------------------------------------------------------------------ */
/* RPC                                                                      */
/* ------------------------------------------------------------------------ */

const STATUS_KEYS: [&str; 15] = [
    "gid",
    "status",
    "totalLength",
    "completedLength",
    "downloadSpeed",
    "uploadSpeed",
    "connections",
    "errorCode",
    "errorMessage",
    "infoHash",
    "numSeeders",
    "followedBy",
    "belongsTo",
    "files",
    "bittorrent",
];

#[derive(Debug, Clone)]
pub struct Rpc {
    client: reqwest::Client,
    endpoint: String,
    token: String,
}

#[derive(Debug, Deserialize)]
struct RpcResponse<T> {
    result: Option<T>,
    error: Option<RpcError>,
}

#[derive(Debug, Deserialize)]
struct RpcError {
    code: i64,
    message: String,
}

impl Rpc {
    fn new(port: u16, secret: &str, timeout: Duration) -> Result<Self> {
        Ok(Self {
            client: reqwest::Client::builder().timeout(timeout).build()?,
            endpoint: format!("http://127.0.0.1:{port}/jsonrpc"),
            token: format!("token:{secret}"),
        })
    }

    async fn call<T: DeserializeOwned>(&self, method: &str, params: Vec<Value>) -> Result<T> {
        let mut all = Vec::with_capacity(params.len() + 1);
        all.push(json!(self.token));
        all.extend(params);
        let body = json!({ "jsonrpc": "2.0", "id": "ariatui", "method": method, "params": all });
        let response: RpcResponse<T> = self
            .client
            .post(&self.endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|error| ApiError::unavailable(format!("aria2 is not responding: {error}")))?
            .json()
            .await
            .wrap_err_with(|| format!("invalid aria2 reply to {method}"))?;
        if let Some(error) = response.error {
            // aria2 reports most user mistakes (unknown GID, already paused)
            // with code 1 and a readable message.
            let message = format!("aria2: {}", error.message);
            return Err(if error.message.contains("not found") {
                ApiError::not_found(message).into()
            } else if error.code == 1 {
                ApiError::invalid(message).into()
            } else {
                eyre!("{message} (code {})", error.code)
            });
        }
        response
            .result
            .ok_or_else(|| eyre!("aria2 returned no result for {method}"))
    }

    async fn call_ok(&self, method: &str, params: Vec<Value>) -> Result<()> {
        self.call::<Value>(method, params).await.map(drop)
    }

    pub async fn version(&self) -> Result<()> {
        self.call_ok("aria2.getVersion", vec![]).await
    }

    pub async fn active(&self) -> Result<Vec<RpcStatus>> {
        self.call("aria2.tellActive", vec![json!(STATUS_KEYS)])
            .await
    }

    /// The entire waiting queue, fetched in pages. Batch enforcement must
    /// see all of it or downloads past the first page could start unheld.
    pub async fn waiting(&self, page_size: usize) -> Result<Vec<RpcStatus>> {
        let page_size = page_size.max(1);
        let mut all = Vec::new();
        loop {
            let page: Vec<RpcStatus> = self
                .call(
                    "aria2.tellWaiting",
                    vec![json!(all.len()), json!(page_size), json!(STATUS_KEYS)],
                )
                .await?;
            let done = page.len() < page_size;
            all.extend(page);
            if done {
                return Ok(all);
            }
        }
    }

    pub async fn stopped(&self, limit: usize) -> Result<Vec<RpcStatus>> {
        self.call(
            "aria2.tellStopped",
            vec![json!(0), json!(limit), json!(STATUS_KEYS)],
        )
        .await
    }

    pub async fn files(&self, gid: &str) -> Result<Vec<RpcFile>> {
        let status: RpcStatus = self
            .call(
                "aria2.tellStatus",
                vec![json!(gid), json!(["gid", "files"])],
            )
            .await?;
        Ok(status.files.unwrap_or_default())
    }

    pub async fn global_stat(&self) -> Result<GlobalStats> {
        let stat: RpcGlobalStat = self.call("aria2.getGlobalStat", vec![]).await?;
        Ok(GlobalStats {
            download_speed_bps: number(&stat.download_speed),
            upload_speed_bps: number(&stat.upload_speed),
            num_active: number(&stat.num_active),
            num_waiting: number(&stat.num_waiting),
            num_stopped: number(&stat.num_stopped),
        })
    }

    pub async fn add_uri(&self, uri: &str, options: Map<String, Value>) -> Result<String> {
        self.call("aria2.addUri", vec![json!([uri]), Value::Object(options)])
            .await
    }

    pub async fn pause(&self, gid: &str, force: bool) -> Result<()> {
        let method = if force {
            "aria2.forcePause"
        } else {
            "aria2.pause"
        };
        self.call_ok(method, vec![json!(gid)]).await
    }

    pub async fn unpause(&self, gid: &str) -> Result<()> {
        self.call_ok("aria2.unpause", vec![json!(gid)]).await
    }

    pub async fn pause_all(&self) -> Result<()> {
        self.call_ok("aria2.forcePauseAll", vec![]).await
    }

    pub async fn unpause_all(&self) -> Result<()> {
        self.call_ok("aria2.unpauseAll", vec![]).await
    }

    pub async fn force_remove(&self, gid: &str) -> Result<()> {
        self.call_ok("aria2.forceRemove", vec![json!(gid)]).await
    }

    pub async fn remove_result(&self, gid: &str) -> Result<()> {
        self.call_ok("aria2.removeDownloadResult", vec![json!(gid)])
            .await
    }

    pub async fn purge_results(&self) -> Result<()> {
        self.call_ok("aria2.purgeDownloadResult", vec![]).await
    }

    pub async fn change_position(&self, gid: &str, offset: i32) -> Result<()> {
        self.call_ok(
            "aria2.changePosition",
            vec![json!(gid), json!(offset), json!("POS_CUR")],
        )
        .await
    }

    pub async fn set_global(&self, key: &str, value: String) -> Result<()> {
        self.call_ok("aria2.changeGlobalOption", vec![json!({ key: value })])
            .await
    }

    pub async fn save_session(&self) -> Result<()> {
        self.call_ok("aria2.saveSession", vec![]).await
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RpcGlobalStat {
    download_speed: String,
    upload_speed: String,
    num_active: String,
    num_waiting: String,
    num_stopped: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RpcStatus {
    gid: String,
    status: String,
    total_length: String,
    completed_length: String,
    download_speed: String,
    upload_speed: String,
    connections: Option<String>,
    error_code: Option<String>,
    error_message: Option<String>,
    info_hash: Option<String>,
    num_seeders: Option<String>,
    followed_by: Option<Vec<String>>,
    belongs_to: Option<String>,
    files: Option<Vec<RpcFile>>,
    bittorrent: Option<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RpcFile {
    pub path: Option<String>,
    uris: Option<Vec<RpcUri>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RpcUri {
    uri: String,
    status: String,
}

fn number<T: std::str::FromStr + Default>(value: &str) -> T {
    value.parse().unwrap_or_default()
}

impl RpcStatus {
    pub fn into_item(self) -> DownloadItem {
        let total_bytes: u64 = number(&self.total_length);
        let completed_bytes: u64 = number(&self.completed_length);
        let speed: u64 = number(&self.download_speed);
        let files = self.files.unwrap_or_default();
        let primary_path = files
            .iter()
            .find_map(|file| file.path.clone().filter(|path| !path.is_empty()));
        let source_uri = files
            .iter()
            .find_map(|file| {
                let uris = file.uris.as_ref()?;
                uris.iter()
                    .find(|uri| uri.status == "used")
                    .or_else(|| uris.first())
                    .map(|uri| uri.uri.clone())
            })
            .or_else(|| {
                self.info_hash
                    .as_ref()
                    .map(|hash| format!("magnet:?xt=urn:btih:{hash}"))
            });
        let followed_by = self.followed_by.unwrap_or_default();
        let is_metadata_only = total_bytes == 0
            && !followed_by.is_empty()
            && source_uri
                .as_deref()
                .is_some_and(|uri| uri.starts_with("magnet:"));
        let torrent_name = self
            .bittorrent
            .as_ref()
            .and_then(|value| value.get("info")?.get("name")?.as_str())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        let name = torrent_name
            .or_else(|| {
                primary_path.as_deref().and_then(|path| {
                    Path::new(path)
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                })
            })
            .or_else(|| source_uri.clone())
            .unwrap_or_else(|| self.gid.clone());
        DownloadItem {
            status: match self.status.as_str() {
                "active" => DownloadStatus::Active,
                "waiting" => DownloadStatus::Waiting,
                "paused" => DownloadStatus::Paused,
                "complete" => DownloadStatus::Complete,
                "error" => DownloadStatus::Error,
                "removed" => DownloadStatus::Removed,
                _ => DownloadStatus::Unknown,
            },
            gid: self.gid,
            name,
            primary_path,
            source_uri,
            info_hash: self.info_hash,
            num_seeders: self.num_seeders.as_deref().and_then(|v| v.parse().ok()),
            followed_by,
            belongs_to: self.belongs_to,
            is_metadata_only,
            total_bytes,
            completed_bytes,
            download_speed_bps: speed,
            realtime_download_speed_bps: speed,
            upload_speed_bps: number(&self.upload_speed),
            eta_seconds: None,
            connections: self.connections.as_deref().and_then(|v| v.parse().ok()),
            error_code: self.error_code.filter(|code| code != "0"),
            error_message: self.error_message.filter(|message| !message.is_empty()),
            batch: None,
            queue_held: false,
        }
    }
}

/* ------------------------------------------------------------------------ */
/* Process supervision                                                      */
/* ------------------------------------------------------------------------ */

const READY_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// Consecutive failed starts before the status reads "failed".
const FAILED_AFTER: u32 = 3;

#[derive(Debug)]
struct Process {
    child: Child,
    rpc: Rpc,
    port: u16,
    /// What this process was last told, so changes are sent only once.
    limit_bps: Option<u64>,
    slots: u8,
}

#[derive(Debug)]
enum State {
    Down {
        retry_at: Instant,
        failures: u32,
        ever_started: bool,
    },
    Running(Box<Process>),
}

#[derive(Debug)]
pub struct Aria2 {
    config: DaemonConfig,
    session_file: PathBuf,
    state: State,
    restart_count: u32,
    last_exit: Option<String>,
    last_error: Option<String>,
}

impl Aria2 {
    pub fn new(config: DaemonConfig, session_file: PathBuf) -> Self {
        Self {
            config,
            session_file,
            state: State::Down {
                retry_at: Instant::now(),
                failures: 0,
                ever_started: false,
            },
            restart_count: 0,
            last_exit: None,
            last_error: None,
        }
    }

    /// Advance the lifecycle and return the RPC handle if aria2 is up.
    pub async fn poll(&mut self, limit_bps: Option<u64>, slots: u8) -> Option<Rpc> {
        if let State::Running(process) = &mut self.state {
            match process.child.try_wait() {
                Ok(None) => {}
                Ok(Some(status)) => {
                    warn!("aria2c exited unexpectedly: {status}");
                    self.last_exit = Some(status.to_string());
                    self.restart_count += 1;
                    self.state = State::Down {
                        retry_at: Instant::now() + Duration::from_secs(1),
                        failures: 0,
                        ever_started: true,
                    };
                }
                Err(error) => warn!("failed to check on aria2c: {error}"),
            }
        }

        if let State::Down {
            retry_at,
            failures,
            ever_started,
        } = self.state
            && Instant::now() >= retry_at
        {
            match self.spawn(limit_bps, slots).await {
                Ok(process) => {
                    info!("aria2c ready on port {}", process.port);
                    self.last_error = None;
                    self.state = State::Running(Box::new(process));
                }
                Err(error) => {
                    warn!("failed to start aria2c: {error:#}");
                    self.last_error = Some(format!("{error:#}"));
                    let failures = failures + 1;
                    self.state = State::Down {
                        retry_at: Instant::now() + backoff(failures),
                        failures,
                        ever_started,
                    };
                }
            }
        }

        let State::Running(process) = &mut self.state else {
            return None;
        };
        if let Err(error) = apply_limits(process, limit_bps, slots).await {
            warn!("failed to update aria2 limits: {error:#}");
        }
        Some(process.rpc.clone())
    }

    pub fn rpc(&self) -> Option<&Rpc> {
        match &self.state {
            State::Running(process) => Some(&process.rpc),
            State::Down { .. } => None,
        }
    }

    /// The RPC handle, or a clear error when aria2 is down.
    pub fn require(&self) -> Result<&Rpc> {
        self.rpc().ok_or_else(|| {
            ApiError::unavailable(match &self.last_error {
                Some(error) => format!("aria2 is not running: {error}"),
                None => "aria2 is still starting".into(),
            })
            .into()
        })
    }

    /// Record a failure talking to a process that is still alive.
    pub fn note_error(&mut self, error: String) {
        self.last_error = Some(error);
    }

    pub fn status(&self) -> Aria2Status {
        let (lifecycle, pid, rpc_port) = match &self.state {
            State::Running(process) => (
                Aria2Lifecycle::Ready,
                process.child.id(),
                Some(process.port),
            ),
            State::Down { failures, .. } if *failures >= FAILED_AFTER => {
                (Aria2Lifecycle::Failed, None, None)
            }
            State::Down {
                ever_started: true, ..
            } => (Aria2Lifecycle::Restarting, None, None),
            State::Down { .. } => (Aria2Lifecycle::Starting, None, None),
        };
        Aria2Status {
            lifecycle,
            pid,
            rpc_port,
            restart_count: self.restart_count,
            last_exit: self.last_exit.clone(),
            last_error: self.last_error.clone(),
        }
    }

    /// Save the session and stop aria2c, giving it a moment to exit cleanly.
    pub async fn shutdown(&mut self) {
        let State::Running(process) = &mut self.state else {
            return;
        };
        if let Err(error) = process.rpc.save_session().await {
            warn!("failed to save the aria2 session: {error:#}");
        }
        if let Some(pid) = process.child.id() {
            // SAFETY: signalling our own child process.
            unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
        }
        if tokio::time::timeout(Duration::from_secs(5), process.child.wait())
            .await
            .is_err()
        {
            warn!("aria2c did not exit in time; killing it");
            let _ = process.child.kill().await;
        }
        self.state = State::Down {
            retry_at: Instant::now() + MAX_BACKOFF,
            failures: 0,
            ever_started: true,
        };
    }

    async fn spawn(&self, limit_bps: Option<u64>, slots: u8) -> Result<Process> {
        let binary = which::which(&self.config.aria2_bin)
            .wrap_err_with(|| format!("cannot find '{}'", self.config.aria2_bin))?;
        if !self.session_file.exists() {
            std::fs::write(&self.session_file, "")
                .wrap_err_with(|| format!("failed to create {}", self.session_file.display()))?;
        }
        let port = free_port()?;
        let secret: String = rand::rng()
            .sample_iter(&Alphanumeric)
            .take(32)
            .map(char::from)
            .collect();
        let session = self.session_file.display();

        let mut command = Command::new(binary);
        command
            .args([
                "--enable-rpc=true",
                "--rpc-listen-all=false",
                "--continue=true",
                "--rpc-save-upload-metadata=true",
                "--bt-save-metadata=true",
                "--save-session-interval=5",
            ])
            .arg(format!("--rpc-secret={secret}"))
            .arg(format!("--rpc-listen-port={port}"))
            .arg(format!(
                "--dir={}",
                expand_home(&self.config.download_dir).display()
            ))
            .arg(format!("--max-concurrent-downloads={slots}"))
            .arg(format!(
                "--max-overall-download-limit={}",
                limit_bps.unwrap_or(0)
            ))
            .arg(format!(
                "--max-download-result={}",
                self.config.stopped_history_limit
            ))
            .arg(format!("--save-session={session}"))
            .arg(format!("--input-file={session}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // SAFETY: prctl is async-signal-safe. If the daemon dies without
        // cleaning up (SIGKILL, crash), the kernel stops aria2c too instead of
        // leaving it downloading unsupervised.
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let mut child = command.spawn().wrap_err("failed to spawn aria2c")?;
        forward_logs(child.stdout.take(), false);
        forward_logs(child.stderr.take(), true);

        let rpc = Rpc::new(
            port,
            &secret,
            Duration::from_secs(self.config.rpc_request_timeout_secs.max(1)),
        )?;
        let deadline = Instant::now() + READY_TIMEOUT;
        loop {
            if let Some(status) = child.try_wait()? {
                bail!("aria2c exited during startup: {status}");
            }
            if rpc.version().await.is_ok() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill().await;
                bail!("aria2c did not open its RPC port within {READY_TIMEOUT:?}");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        Ok(Process {
            child,
            rpc,
            port,
            limit_bps,
            slots,
        })
    }
}

async fn apply_limits(process: &mut Process, limit_bps: Option<u64>, slots: u8) -> Result<()> {
    if process.limit_bps != limit_bps {
        process
            .rpc
            .set_global(
                "max-overall-download-limit",
                limit_bps.unwrap_or(0).to_string(),
            )
            .await?;
        process.limit_bps = limit_bps;
    }
    if process.slots != slots {
        process
            .rpc
            .set_global("max-concurrent-downloads", slots.to_string())
            .await?;
        process.slots = slots;
    }
    Ok(())
}

fn backoff(failures: u32) -> Duration {
    Duration::from_secs(1 << failures.min(5)).min(MAX_BACKOFF)
}

/// Ask the kernel for an unused loopback port.
fn free_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))
        .wrap_err("failed to find a free port for aria2")?;
    Ok(listener.local_addr()?.port())
}

fn forward_logs(stream: Option<impl AsyncRead + Unpin + Send + 'static>, stderr: bool) {
    let Some(stream) = stream else { return };
    tokio::spawn(async move {
        let mut lines = BufReader::new(stream).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            if stderr {
                warn!(target: "aria2c", "{line}");
            } else {
                info!(target: "aria2c", "{line}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_caps() {
        assert_eq!(backoff(1), Duration::from_secs(2));
        assert_eq!(backoff(3), Duration::from_secs(8));
        assert_eq!(backoff(20), MAX_BACKOFF);
    }

    #[test]
    fn maps_rpc_status_to_items() {
        let status: RpcStatus = serde_json::from_value(json!({
            "gid": "abc",
            "status": "active",
            "totalLength": "100",
            "completedLength": "40",
            "downloadSpeed": "10",
            "uploadSpeed": "0",
            "errorCode": "0",
            "files": [{ "path": "/tmp/file.iso", "uris": [
                { "uri": "https://mirror/file.iso", "status": "waiting" },
                { "uri": "https://used/file.iso", "status": "used" }
            ]}]
        }))
        .unwrap();
        let item = status.into_item();
        assert_eq!(item.status, DownloadStatus::Active);
        assert_eq!(item.name, "file.iso");
        assert_eq!(item.source_uri.as_deref(), Some("https://used/file.iso"));
        assert_eq!(item.error_code, None);
        assert_eq!(item.completed_bytes, 40);
    }
}
