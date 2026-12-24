//! The daemon protocol: the requests every client sends, the replies and
//! errors they get back, and the snapshot they render.
//!
//! The same JSON travels over the local Unix socket (one object per line) and
//! over the web UI's `POST /api/request`, so the TUI, CLI, browser, and
//! extension all speak exactly one API.

use std::{collections::BTreeMap, fmt};

use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    eta::{Forecast, Plan},
    qbt::model::{
        LabelChange, PreferenceGroup, QbtLogin, QbtSnapshot, Torrent, TorrentAction,
        TorrentDetails, TorrentMeta, TorrentOptions, TorrentsTo,
    },
    routing::RoutingRule,
    starlink::model as star,
    state::{CancelBehavior, Limit, SpeedMode, TorrentStreamingMode},
    webhook::PingMode,
};

/* ------------------------------------------------------------------------ */
/* Requests                                                                 */
/* ------------------------------------------------------------------------ */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", content = "params", rename_all = "snake_case")]
pub enum Request {
    Ping,
    GetSnapshot,
    /// Socket only: keep the connection open and receive a snapshot line
    /// every time the daemon state changes.
    Subscribe,
    /// Probe a link without queueing it: its kind, size, and filename choices.
    ResolveUrl {
        url: String,
    },
    AddDownload(AddDownload),
    Pause {
        gid: String,
        #[serde(default)]
        force: bool,
    },
    Resume {
        gid: String,
    },
    Cancel {
        gid: String,
        #[serde(default)]
        delete_files: bool,
    },
    RemoveHistory {
        gid: String,
    },
    /// Move a queued download `offset` places in aria2's queue.
    MoveDownload {
        gid: String,
        offset: i32,
    },
    SetBatch {
        gid: String,
        batch: Option<u32>,
    },
    /// Pause a whole batch until the user starts it again.
    HoldBatch {
        target: BatchTarget,
    },
    /// Give a batch the turn now; other batches resume on their own turn.
    StartBatch {
        target: BatchTarget,
    },
    PauseAll,
    ResumeAll,
    PurgeHistory,
    UpdateSettings(SettingsPatch),
    TestWebhook,
    /// Have Tailscale serve the web UI over HTTPS on the tailnet.
    EnableHttps,
    /// Look for your other AriaTUI machines on the tailnet.
    FindMachines,
    /// Copy the schedule from or to another machine, or keep the two in sync.
    SyncSchedule(ScheduleSync),
    /// Stop following another machine's schedule, keeping it as it is now.
    StopScheduleSync,
    /// How a download's future is expected to go, step by step.
    Forecast {
        gid: String,
    },
    /// The Starlink connection over a stretch of time.
    StarlinkHistory {
        #[serde(default)]
        window: star::Window,
    },
    /// Outages and other things the dish and router noted.
    StarlinkEvents,
    /// The router, mesh nodes, and connected devices.
    StarlinkNetwork,
    /// What the dish has seen of the sky.
    StarlinkSky,
    /// Connect to qBittorrent with a login, an address, or both.
    ConnectQbittorrent(QbtLogin),
    /// Forget qBittorrent's address and login, and look for it again.
    ForgetQbittorrent,
    /// Read a `.torrent` file before adding it.
    InspectTorrent {
        #[serde(default)]
        url: String,
        /// The file itself, as base64.
        #[serde(default)]
        file: Option<String>,
    },
    /// The files, trackers, and peers of a torrent in qBittorrent.
    TorrentDetails {
        hash: String,
    },
    /// Do something to torrents in qBittorrent; `["all"]` means all of them.
    Torrents {
        hashes: Vec<String>,
        #[serde(flatten)]
        action: TorrentAction,
    },
    /// Create, change, or remove a category or tag.
    TorrentLabels(LabelChange),
    /// Get a torrent back as a `.torrent` file.
    ExportTorrent {
        hash: String,
    },
    /// Switch qBittorrent between its normal and alternative limits.
    AlternativeLimits {
        enabled: bool,
    },
    /// qBittorrent's own settings.
    TorrentPreferences,
    SetTorrentPreferences {
        values: serde_json::Map<String, serde_json::Value>,
    },
}

impl Request {
    /// Whether this request changes daemon state (and so returns a snapshot).
    pub fn is_mutation(&self) -> bool {
        !matches!(
            self,
            Self::Ping
                | Self::GetSnapshot
                | Self::Subscribe
                | Self::ResolveUrl { .. }
                | Self::FindMachines
                | Self::Forecast { .. }
                | Self::StarlinkHistory { .. }
                | Self::StarlinkEvents
                | Self::StarlinkNetwork
                | Self::StarlinkSky
                | Self::InspectTorrent { .. }
                | Self::TorrentDetails { .. }
                | Self::ExportTorrent { .. }
                | Self::TorrentPreferences
        )
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AddDownload {
    pub url: String,
    /// Output file name. Defaults to the best name the server suggests.
    pub filename: Option<String>,
    /// Destination folder. Defaults to the folder rules' choice.
    pub directory: Option<String>,
    pub batch: Option<u32>,
    pub paused: bool,
    /// Extra per-download aria2 options (HTTP/FTP downloads only).
    pub options: BTreeMap<String, String>,
    /// Retrying with the same key returns the original download instead of
    /// adding a duplicate.
    pub idempotency_key: Option<String>,
    /// A `.torrent` file as base64, instead of a link.
    pub torrent_file: Option<String>,
    pub torrent: TorrentOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduleSync {
    /// A machine's name, or its web UI's address.
    pub machine: String,
    pub direction: SyncDirection,
    /// Keep following the schedule's owner instead of copying once.
    #[serde(default)]
    pub keep: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncDirection {
    /// This machine takes the other one's schedule.
    Pull,
    /// The other machine takes this one's.
    Push,
}

/// A partial settings update. Absent fields are left unchanged.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SettingsPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<SpeedMode>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub manual_limit: Option<Limit>,
    #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub usual_internet_speed: Option<Limit>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule_per_day: Option<bool>,
    /// The every-day plan: 24 hourly limits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daily_schedule: Option<Vec<Limit>>,
    /// The per-day plan: 7 days (Monday first) of 24 hourly limits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weekly_schedule: Option<Vec<Vec<Limit>>>,
    /// Replace one day of the per-day plan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weekday_schedule: Option<WeekdaySchedule>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queue_slots: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub routing: Option<RoutingPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub torrent_streaming: Option<TorrentStreamingPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook: Option<WebhookPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub web_ui: Option<WebUiPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qbittorrent: Option<QbtPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starlink: Option<StarlinkPatch>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remembered_cancel_behavior: Option<CancelBehavior>,
}

/// How AriaTUI and qBittorrent work together.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct QbtPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub torrents_to: Option<TorrentsTo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_speed: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StarlinkPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    /// Where the dish and router are; empty for the usual addresses.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dish: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub router: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alerts: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WeekdaySchedule {
    /// 0 is Monday.
    pub weekday: u8,
    pub limits: Vec<Limit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutingPatch {
    pub default_download_dir: String,
    pub rules: Vec<RoutingRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TorrentStreamingPatch {
    pub mode: TorrentStreamingMode,
    pub head_size_mib: u32,
    pub tail_size_mib: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebhookPatch {
    pub discord_webhook_url: String,
    #[serde(default)]
    pub ping_mode: PingMode,
    #[serde(default)]
    pub ping_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WebUiPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bind_address: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allow_tailnet: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trusted_networks: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_hosts: Option<Vec<String>>,
}

/// Distinguishes `"field": null` (present, unlimited) from an absent field.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/* ------------------------------------------------------------------------ */
/* Replies and errors                                                       */
/* ------------------------------------------------------------------------ */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "data", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)] // short-lived reply values
pub enum Payload {
    Resolved(ResolvedUrl),
    Added(AddedDownload),
    Machines(Vec<Machine>),
    Forecast(Plan),
    StarlinkHistory(star::History),
    StarlinkEvents(Vec<star::Event>),
    StarlinkNetwork(star::Network),
    StarlinkSky(star::SkyMap),
    TorrentMeta(TorrentMeta),
    TorrentDetails(TorrentDetails),
    TorrentPreferences(Vec<PreferenceGroup>),
    TorrentFile(ExportedTorrent),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedTorrent {
    pub name: String,
    /// The `.torrent` file as base64.
    pub file: String,
}

/// Another machine running AriaTUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    pub name: String,
    pub url: String,
    pub device_id: String,
    /// It keeps its schedule in sync with this machine's.
    pub follows_this: bool,
}

/// A machine's schedule, as `GET /api/schedule` offers it to others.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SharedSchedule {
    pub device_id: String,
    pub host_name: String,
    pub per_day: bool,
    pub daily: Vec<Limit>,
    pub weekly: Vec<Vec<Limit>>,
    /// The `device_id` of the machine it follows, if any.
    #[serde(default)]
    pub follows: Option<String>,
}

impl SharedSchedule {
    pub fn of(snapshot: &Snapshot) -> Self {
        let scheduler = &snapshot.scheduler;
        let limits = |day: &Vec<Option<u64>>| day.iter().copied().map(Limit::from_bps).collect();
        Self {
            device_id: snapshot.web_ui.device_id.clone(),
            host_name: snapshot.web_ui.host_name.clone(),
            per_day: scheduler.per_day,
            daily: limits(&scheduler.daily_limits_bps),
            weekly: scheduler.weekly_limits_bps.iter().map(limits).collect(),
            follows: scheduler.source.as_ref().map(|s| s.device_id.clone()),
        }
    }

    pub fn matches(&self, scheduler: &SchedulerSnapshot) -> bool {
        let same = |limits: &[Limit], bps: &[Option<u64>]| {
            limits
                .iter()
                .map(|limit| limit.bps())
                .eq(bps.iter().copied())
        };
        self.per_day == scheduler.per_day
            && same(&self.daily, &scheduler.daily_limits_bps)
            && self.weekly.len() == scheduler.weekly_limits_bps.len()
            && self
                .weekly
                .iter()
                .zip(&scheduler.weekly_limits_bps)
                .all(|(day, bps)| same(day, bps))
    }
}

/// The machine whose schedule this one follows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleSource {
    pub name: String,
    pub url: String,
    pub device_id: String,
    /// Why the last sync failed. The last known schedule stays in use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AddedDownload {
    pub gid: String,
    pub name: String,
    pub directory: String,
    /// False when an idempotency key matched an earlier add.
    pub created: bool,
    pub download: Option<DownloadItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// An ordinary file over HTTP(S), FTP, or SFTP.
    File,
    /// A `.torrent` file over HTTP(S).
    Torrent,
    Magnet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilenameSource {
    /// The server's `Content-Disposition` header.
    Server,
    /// The last path segment after following redirects.
    Redirect,
    /// The last path segment of the link itself.
    Url,
    /// A magnet link's `dn` display name.
    Magnet,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilenameCandidate {
    pub name: String,
    pub source: FilenameSource,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedUrl {
    #[serde(skip)]
    pub supports_ranges: bool,
    pub url: String,
    pub kind: LinkKind,
    pub final_url: Option<String>,
    pub total_bytes: Option<u64>,
    pub content_type: Option<String>,
    /// Distinct filename guesses, best first. Never empty.
    pub candidates: Vec<FilenameCandidate>,
    /// Set when the server could not be probed; the link may still download.
    pub warning: Option<String>,
}

impl ResolvedUrl {
    pub fn suggested_name(&self) -> &str {
        self.candidates
            .first()
            .map(|candidate| candidate.name.as_str())
            .unwrap_or("download")
    }

    /// Whether the server's suggestion disagrees with the link, so a person
    /// should probably pick.
    pub fn has_choice(&self) -> bool {
        self.kind == LinkKind::File && self.candidates.len() > 1
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidInput,
    NotFound,
    Unavailable,
    Forbidden,
    Internal,
}

impl ErrorCode {
    /// Process exit code for CLI failures.
    pub fn exit_code(self) -> i32 {
        match self {
            Self::InvalidInput => 2,
            Self::Unavailable => 3,
            Self::NotFound => 4,
            Self::Forbidden => 6,
            Self::Internal => 8,
        }
    }

    pub fn retryable(self) -> bool {
        matches!(self, Self::Unavailable | Self::Internal)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiError {
    pub code: ErrorCode,
    pub message: String,
}

impl ApiError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidInput, message)
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Unavailable, message)
    }

    /// Recover the typed error from a report, or classify it as internal.
    pub fn from_report(report: &color_eyre::Report) -> Self {
        match report.downcast_ref::<Self>() {
            Some(error) => error.clone(),
            None => Self::new(ErrorCode::Internal, format!("{report:#}")),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ApiError {}

/// One request on the Unix socket.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Envelope {
    pub id: String,
    #[serde(flatten)]
    pub request: Request,
}

/// One reply line on the Unix socket. Subscriptions send one per snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Response {
    pub id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payload: Option<Payload>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<Snapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ApiError>,
}

/* ------------------------------------------------------------------------ */
/* Snapshot                                                                 */
/* ------------------------------------------------------------------------ */

/// Everything a client needs to render the daemon's state.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub daemon: DaemonInfo,
    pub aria2: Aria2Status,
    pub scheduler: SchedulerSnapshot,
    pub torrents: TorrentSettingsSnapshot,
    pub routing: RoutingSnapshot,
    pub webhooks: WebhookSnapshot,
    pub web_ui: WebUiSnapshot,
    pub global: GlobalStats,
    pub queue: QueueSnapshot,
    pub current_downloads: Vec<DownloadItem>,
    pub history_downloads: Vec<DownloadItem>,
    /// Recent problems worth showing, newest last.
    pub warnings: Vec<String>,
    /// When downloads and torrents will probably be done, by GID, and `all` for
    /// the last of them.
    pub forecasts: BTreeMap<String, Forecast>,
    pub starlink: star::Starlink,
    pub qbittorrent: QbtSnapshot,
    /// Every torrent in qBittorrent, newest first.
    pub qbt_torrents: Vec<Torrent>,
}

impl Snapshot {
    /// Everything but the download lists, which can be long.
    pub fn without_downloads(&self) -> Self {
        Self {
            daemon: self.daemon.clone(),
            aria2: self.aria2.clone(),
            scheduler: self.scheduler.clone(),
            torrents: self.torrents.clone(),
            routing: self.routing.clone(),
            webhooks: self.webhooks.clone(),
            web_ui: self.web_ui.clone(),
            global: self.global.clone(),
            queue: self.queue.clone(),
            current_downloads: Vec::new(),
            history_downloads: Vec::new(),
            warnings: self.warnings.clone(),
            forecasts: self.forecasts.clone(),
            starlink: self.starlink.clone(),
            qbittorrent: self.qbittorrent.clone(),
            qbt_torrents: Vec::new(),
        }
    }

    pub fn find(&self, gid: &str) -> Option<&DownloadItem> {
        self.current_downloads
            .iter()
            .chain(&self.history_downloads)
            .find(|item| item.gid == gid)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonInfo {
    pub pid: u32,
    pub socket_path: String,
    pub state_path: String,
    pub config_path: String,
    pub executable_path: String,
    pub build_id: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aria2Lifecycle {
    #[default]
    Starting,
    Ready,
    Restarting,
    Failed,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Aria2Status {
    pub lifecycle: Aria2Lifecycle,
    pub pid: Option<u32>,
    pub rpc_port: Option<u16>,
    pub restart_count: u32,
    pub last_exit: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SchedulerSnapshot {
    pub mode: SpeedMode,
    pub manual_limit_bps: Option<u64>,
    pub usual_internet_speed_bps: Option<u64>,
    pub effective_limit_bps: Option<u64>,
    pub current_hour: u8,
    /// 0 is Monday.
    pub current_weekday: u8,
    /// `HH:00`, `Ddd HH:00` past today, or `none`.
    pub next_change_at_local: String,
    pub remembered_cancel_behavior: CancelBehavior,
    /// Whether `weekly_limits_bps` applies instead of `daily_limits_bps`.
    pub per_day: bool,
    /// Today's effective hourly plan.
    pub today_limits_bps: Vec<Option<u64>>,
    /// The every-day plan.
    pub daily_limits_bps: Vec<Option<u64>>,
    /// The stored per-day plan, Monday first.
    pub weekly_limits_bps: Vec<Vec<Option<u64>>>,
    /// Set while the schedule follows another machine's. It can't be edited
    /// here then.
    pub source: Option<ScheduleSource>,
}

impl SchedulerSnapshot {
    /// The scheduled limit for an hour of a weekday (0 is Monday).
    pub fn limit_at(&self, weekday: usize, hour: usize) -> Option<u64> {
        let day = if self.per_day {
            self.weekly_limits_bps.get(weekday)
        } else {
            Some(&self.daily_limits_bps)
        };
        day.and_then(|day| day.get(hour)).copied().flatten()
    }

    /// Every hourly limit that can apply during the week.
    pub fn all_effective_limits(&self) -> impl Iterator<Item = Option<u64>> + '_ {
        (0..7).flat_map(move |day| (0..24).map(move |hour| self.limit_at(day, hour)))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RoutingSnapshot {
    /// Where downloads go when no rule matches.
    pub default_download_dir: String,
    /// Regex rules, first match wins. The default folder is the implicit
    /// final rule and is not listed here.
    pub rules: Vec<RoutingRule>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentSettingsSnapshot {
    pub mode: TorrentStreamingMode,
    pub head_size_mib: u32,
    pub tail_size_mib: u32,
    pub downloads: Vec<TorrentDownloadSnapshot>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentDownloadSnapshot {
    pub gid: String,
    pub name: String,
    pub info_hash: String,
    pub output_folder: String,
    pub status: DownloadStatus,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub download_speed_bps: u64,
    pub upload_speed_bps: u64,
    pub live_peers: usize,
    pub seen_peers: usize,
    pub queued_peers: usize,
    pub peer_ips: Vec<String>,
    pub piece_map: String,
    pub sequential_download: bool,
    pub files: Vec<TorrentFileSnapshot>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentFileSnapshot {
    pub name: String,
    pub length: u64,
    pub completed_bytes: u64,
    pub included: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WebhookSnapshot {
    pub discord_webhook_url: String,
    pub enabled: bool,
    pub ping_mode: PingMode,
    pub ping_id: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebUiStatus {
    #[default]
    Disabled,
    Starting,
    Listening,
    Failed,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct WebUiSnapshot {
    pub enabled: bool,
    pub bind_address: String,
    pub port: u16,
    pub status: WebUiStatus,
    /// Where this machine's browser can reach the web UI.
    pub url: String,
    pub last_error: Option<String>,
    /// Whether devices on the Tailscale network are let in.
    pub allow_tailnet: bool,
    /// Extra CIDR networks whose devices are let in.
    pub trusted_networks: Vec<String>,
    /// Extra `Host` names accepted (for reverse proxies or custom DNS).
    pub allowed_hosts: Vec<String>,
    pub tailscale: TailscaleStatus,
    /// This machine's address on the local network.
    pub lan: Option<LanAddress>,
    pub host_name: String,
    /// A stable identifier paired phones recognise this machine by.
    pub device_id: String,
    /// Devices that used the web UI recently, newest first.
    pub recent_clients: Vec<WebClient>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TailscaleStatus {
    /// True when the local tailscaled answered and is connected.
    pub running: bool,
    /// tailscaled's backend state (`Running`, `NeedsLogin`, ...), or why it
    /// could not be reached.
    pub state: String,
    /// This machine's MagicDNS name, without the trailing dot.
    pub dns_name: Option<String>,
    pub ips: Vec<String>,
    /// Where tailnet devices can reach the web UI.
    pub url: Option<String>,
    /// Where `tailscale serve` offers the web UI over HTTPS, if it does.
    pub https_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanAddress {
    pub ip: String,
    /// The network it is part of, as CIDR.
    pub network: String,
}

/// How a paired phone reaches this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum PairVia {
    /// The local network.
    Lan,
    /// This machine's Tailscale address.
    Tailscale,
    /// Tailscale HTTPS, through `tailscale serve`.
    Https,
}

impl PairVia {
    pub const ALL: [Self; 3] = [Self::Lan, Self::Tailscale, Self::Https];

    pub fn label(self) -> &'static str {
        match self {
            Self::Lan => "LAN",
            Self::Tailscale => "Tailscale IP",
            Self::Https => "Tailscale HTTPS",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    /// This machine.
    Local,
    /// A verified device on the Tailscale network.
    Tailnet,
    /// A device in one of the trusted networks.
    Trusted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebClient {
    pub ip: String,
    pub kind: ClientKind,
    /// The Tailscale device name, when known.
    pub device: Option<String>,
    /// The Tailscale login, when known.
    pub user: Option<String>,
    pub last_seen_unix: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalStats {
    pub download_speed_bps: u64,
    pub upload_speed_bps: u64,
    pub num_active: u64,
    pub num_waiting: u64,
    pub num_stopped: u64,
}

/// Identifies one download batch. Numbered batches run in ascending order;
/// unassigned downloads form a single final batch after every numbered one.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(untagged)]
pub enum BatchTarget {
    Number(u32),
    #[default]
    Unassigned,
}

impl BatchTarget {
    pub fn of(batch: Option<u32>) -> Self {
        batch.map_or(Self::Unassigned, Self::Number)
    }

    pub fn batch(self) -> Option<u32> {
        match self {
            Self::Number(number) => Some(number),
            Self::Unassigned => None,
        }
    }
}

impl fmt::Display for BatchTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(number) => write!(f, "{number}"),
            Self::Unassigned => f.write_str("unassigned"),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BatchSummary {
    pub target: BatchTarget,
    pub running: usize,
    pub waiting: usize,
    pub paused: usize,
    pub held: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct QueueSnapshot {
    pub slots: u8,
    /// The batch in play: a number, `"unassigned"`, or null when none is.
    #[serde(with = "active_batch")]
    pub active_batch: Option<BatchTarget>,
    pub batches: Vec<BatchSummary>,
    pub held_count: usize,
    pub pending_count: usize,
}

/// `BatchTarget` alone writes the unassigned batch as null, which would be
/// indistinguishable from "no batch in play" inside an `Option`.
mod active_batch {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::BatchTarget;

    #[derive(Serialize, Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Number(u32),
        Name(String),
    }

    pub fn serialize<S: Serializer>(value: &Option<BatchTarget>, s: S) -> Result<S::Ok, S::Error> {
        match value {
            None => s.serialize_none(),
            Some(BatchTarget::Number(number)) => Wire::Number(*number).serialize(s),
            Some(BatchTarget::Unassigned) => Wire::Name("unassigned".into()).serialize(s),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<BatchTarget>, D::Error> {
        Ok(match Option::<Wire>::deserialize(d)? {
            None => None,
            Some(Wire::Number(number)) => Some(BatchTarget::Number(number)),
            Some(Wire::Name(_)) => Some(BatchTarget::Unassigned),
        })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    Active,
    Waiting,
    Paused,
    Complete,
    Error,
    Removed,
    #[default]
    #[serde(other)]
    Unknown,
}

impl DownloadStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Waiting => "waiting",
            Self::Paused => "paused",
            Self::Complete => "complete",
            Self::Error => "error",
            Self::Removed => "removed",
            Self::Unknown => "unknown",
        }
    }

    /// Still in the queue: running, waiting for a slot, or paused.
    pub fn is_pending(self) -> bool {
        matches!(self, Self::Active | Self::Waiting | Self::Paused)
    }

    /// Finished one way or another; belongs in history.
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Complete | Self::Error | Self::Removed)
    }
}

impl fmt::Display for DownloadStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One download, as aria2 or the torrent engine reports it. History stores
/// these verbatim, so every field added later must default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DownloadItem {
    pub gid: String,
    pub status: DownloadStatus,
    pub name: String,
    pub primary_path: Option<String>,
    pub source_uri: Option<String>,
    pub info_hash: Option<String>,
    pub num_seeders: Option<u32>,
    pub followed_by: Vec<String>,
    pub belongs_to: Option<String>,
    /// A magnet's metadata fetch, replaced by the real download when done.
    pub is_metadata_only: bool,
    pub total_bytes: u64,
    pub completed_bytes: u64,
    /// Smoothed speed for display.
    pub download_speed_bps: u64,
    /// The engine's raw instantaneous speed.
    pub realtime_download_speed_bps: u64,
    pub upload_speed_bps: u64,
    pub eta_seconds: Option<u64>,
    pub connections: Option<u32>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub batch: Option<u32>,
    /// Paused by the batch scheduler (not the user); resumes on its turn.
    pub queue_held: bool,
}

impl DownloadItem {
    pub fn is_torrent(&self) -> bool {
        crate::torrent_engine::is_torrent_gid(&self.gid)
    }

    pub fn progress(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.completed_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip_with_and_without_params() {
        let ping: Request = serde_json::from_str(r#"{"method":"ping"}"#).unwrap();
        assert!(matches!(ping, Request::Ping));

        let pause: Request =
            serde_json::from_str(r#"{"method":"pause","params":{"gid":"abc"}}"#).unwrap();
        assert!(matches!(pause, Request::Pause { force: false, .. }));

        let envelope: Envelope =
            serde_json::from_str(r#"{"id":"1","method":"hold_batch","params":{"target":null}}"#)
                .unwrap();
        assert!(matches!(
            envelope.request,
            Request::HoldBatch {
                target: BatchTarget::Unassigned
            }
        ));
    }

    #[test]
    fn settings_patch_tells_unlimited_apart_from_unchanged() {
        let patch: SettingsPatch =
            serde_json::from_str(r#"{"manual_limit":null,"usual_internet_speed":"10M"}"#).unwrap();
        assert_eq!(patch.manual_limit, Some(Limit::UNLIMITED));
        assert_eq!(
            patch.usual_internet_speed,
            Some(Limit::bytes(10 * 1024 * 1024))
        );
        let empty: SettingsPatch = serde_json::from_str("{}").unwrap();
        assert_eq!(empty.manual_limit, None);

        // What a client sends must mean the same thing when it arrives:
        // unchanged fields stay absent instead of becoming null (unlimited).
        let sent = SettingsPatch {
            queue_slots: Some(2),
            web_ui: Some(WebUiPatch {
                enabled: Some(true),
                ..Default::default()
            }),
            ..Default::default()
        };
        let wire = serde_json::to_string(&Request::UpdateSettings(sent)).unwrap();
        assert_eq!(
            wire,
            r#"{"method":"update_settings","params":{"queue_slots":2,"web_ui":{"enabled":true}}}"#
        );
        let Request::UpdateSettings(received) = serde_json::from_str(&wire).unwrap() else {
            panic!("wrong request");
        };
        assert_eq!(received.manual_limit, None);
        assert_eq!(received.usual_internet_speed, None);
    }

    #[test]
    fn errors_survive_eyre_reports() {
        let report = color_eyre::Report::new(ApiError::not_found("gone"));
        assert_eq!(ApiError::from_report(&report).code, ErrorCode::NotFound);
        let other = color_eyre::eyre::eyre!("boom");
        assert_eq!(ApiError::from_report(&other).code, ErrorCode::Internal);
    }

    #[test]
    fn active_batch_tells_unassigned_apart_from_none() {
        for (value, json) in [
            (None, "null"),
            (Some(BatchTarget::Unassigned), r#""unassigned""#),
            (Some(BatchTarget::Number(3)), "3"),
        ] {
            let queue = QueueSnapshot {
                active_batch: value,
                ..Default::default()
            };
            let encoded = serde_json::to_value(&queue).unwrap();
            assert_eq!(encoded["active_batch"].to_string(), json);
            let decoded: QueueSnapshot = serde_json::from_value(encoded).unwrap();
            assert_eq!(decoded.active_batch, value);
        }
    }

    #[test]
    fn unknown_statuses_from_old_history_still_load() {
        let item: DownloadItem =
            serde_json::from_str(r#"{"gid":"a","status":"seeding","name":"x"}"#).unwrap();
        assert_eq!(item.status, DownloadStatus::Unknown);
    }
}
