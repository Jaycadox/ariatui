//! What clients see of qBittorrent: its torrents, health, and settings.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{api::DownloadItem, api::DownloadStatus, state::Limit};

/// GIDs of torrents that live in qBittorrent: the prefix and the info hash.
const GID_PREFIX: &str = "qbt:";

pub fn gid(hash: &str) -> String {
    format!("{GID_PREFIX}{hash}")
}

pub fn hash_of(gid: &str) -> Option<&str> {
    gid.strip_prefix(GID_PREFIX)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QbtLink {
    /// Turned off in settings.
    #[default]
    Off,
    /// Nothing found on this machine so far.
    Searching,
    NeedsLogin,
    Connected,
    /// It was connected before but doesn't answer now.
    Offline,
}

/// Where new torrents go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum TorrentsTo {
    /// qBittorrent whenever this machine uses it, else the built-in engine.
    #[default]
    Automatic,
    BuiltIn,
}

/// Everything about qBittorrent except its torrents.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QbtSnapshot {
    pub link: QbtLink,
    pub url: String,
    pub version: String,
    /// Why it isn't connected, or what is wrong with its network.
    pub error: Option<String>,
    /// It runs on this machine, so the two share one connection.
    pub local: bool,
    /// The address was typed in rather than found.
    pub custom_url: bool,
    /// Every qBittorrent found on this machine.
    pub found: Vec<String>,
    pub torrents_to: TorrentsTo,
    /// Whether new magnets and .torrent files go to qBittorrent.
    pub takes_torrents: bool,
    pub stats: QbtStats,
    pub network: QbtNetwork,
    pub speed: QbtSpeed,
    pub default_save_path: String,
    pub queueing: bool,
    /// How many torrents download at once, if that is limited.
    pub download_slots: Option<u32>,
    pub categories: Vec<QbtCategory>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QbtStats {
    pub download_speed_bps: u64,
    pub upload_speed_bps: u64,
    pub upload_limit_bps: Option<u64>,
    pub session_downloaded: u64,
    pub session_uploaded: u64,
    pub all_time_downloaded: u64,
    pub all_time_uploaded: u64,
    pub free_space: Option<u64>,
    pub peers: u64,
    pub dht_nodes: u64,
    /// qBittorrent's alternative limits are in force.
    pub alternative_limits: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QbtNetwork {
    /// `connected`, `firewalled`, or `disconnected`.
    pub status: String,
    /// The interface it is bound to; empty for any.
    pub interface: String,
    /// The interface is a VPN tunnel.
    pub vpn: bool,
    /// False when the interface it is bound to is missing.
    pub interface_up: bool,
    pub listen_port: u16,
    pub external_ip: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QbtSpeed {
    /// Whether AriaTUI's limit and schedule also cover qBittorrent.
    pub sync: bool,
    /// qBittorrent's own download limit, which always stays its ceiling.
    pub own_limit_bps: Option<u64>,
    /// The download limit qBittorrent has right now.
    pub limit_bps: Option<u64>,
    /// What is left for AriaTUI's own downloads.
    pub ariatui_limit_bps: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QbtCategory {
    pub name: String,
    pub save_path: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TorrentState {
    Downloading,
    /// Fetching a magnet's metadata.
    Metadata,
    /// Downloading, but no peer is sending.
    Stalled,
    /// Waiting for a download slot.
    Queued,
    /// Stopped before it finished.
    Stopped,
    Seeding,
    /// Seeding, but nobody is asking.
    Idle,
    QueuedSeed,
    /// Finished and stopped.
    Done,
    Checking,
    Moving,
    Error,
    MissingFiles,
    #[default]
    #[serde(other)]
    Unknown,
}

impl TorrentState {
    pub fn parse(state: &str) -> Self {
        match state {
            "downloading" | "forcedDL" => Self::Downloading,
            "metaDL" | "forcedMetaDL" => Self::Metadata,
            "stalledDL" => Self::Stalled,
            "queuedDL" => Self::Queued,
            "stoppedDL" | "pausedDL" => Self::Stopped,
            "uploading" | "forcedUP" => Self::Seeding,
            "stalledUP" => Self::Idle,
            "queuedUP" => Self::QueuedSeed,
            "stoppedUP" | "pausedUP" => Self::Done,
            "checkingDL" | "checkingUP" | "checkingResumeData" | "allocating" => Self::Checking,
            "moving" => Self::Moving,
            "error" => Self::Error,
            "missingFiles" => Self::MissingFiles,
            _ => Self::Unknown,
        }
    }

    /// Could use download bandwidth right now.
    pub fn wants_download(self) -> bool {
        matches!(self, Self::Downloading | Self::Metadata | Self::Stalled)
    }

    pub fn is_stopped(self) -> bool {
        matches!(self, Self::Stopped | Self::Done)
    }

    pub fn is_problem(self) -> bool {
        matches!(self, Self::Error | Self::MissingFiles)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Downloading => "downloading",
            Self::Metadata => "metadata",
            Self::Stalled => "stalled",
            Self::Queued => "queued",
            Self::Stopped => "stopped",
            Self::Seeding => "seeding",
            Self::Idle => "idle",
            Self::QueuedSeed => "queued seed",
            Self::Done => "done",
            Self::Checking => "checking",
            Self::Moving => "moving",
            Self::Error => "error",
            Self::MissingFiles => "missing files",
            Self::Unknown => "unknown",
        }
    }
}

/// One torrent in qBittorrent. Values that tick every second while nothing
/// happens (such as seeding time) are left to [`TorrentDetails`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Torrent {
    pub hash: String,
    pub name: String,
    pub state: TorrentState,
    /// Ignores the queue and share limits.
    pub forced: bool,
    /// Bytes of the files that were chosen.
    pub total_bytes: u64,
    pub completed_bytes: u64,
    pub uploaded_bytes: u64,
    pub ratio: f64,
    pub download_speed_bps: u64,
    pub upload_speed_bps: u64,
    pub eta_seconds: Option<u64>,
    /// Connected, and known to the trackers.
    pub seeds: u32,
    pub seeds_total: u32,
    pub peers: u32,
    pub peers_total: u32,
    /// Copies of the torrent among the peers.
    pub availability: Option<f64>,
    pub category: String,
    pub tags: Vec<String>,
    pub added_at: i64,
    pub completed_at: Option<i64>,
    pub save_path: String,
    pub content_path: String,
    /// The host of the tracker that answers; the full address can hold a
    /// personal key.
    pub tracker: String,
    /// Place in the download queue, from 1.
    pub position: Option<u32>,
    pub private: bool,
    pub sequential: bool,
    pub first_last: bool,
    pub super_seeding: bool,
    pub auto_managed: bool,
    pub download_limit_bps: Option<u64>,
    pub upload_limit_bps: Option<u64>,
    /// -2 follows the global setting and -1 is no limit.
    pub ratio_limit: f64,
    pub seeding_minutes_limit: i64,
    pub inactive_minutes_limit: i64,
}

impl Torrent {
    pub fn progress(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.completed_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
        }
    }

    pub fn is_complete(&self) -> bool {
        self.total_bytes > 0 && self.completed_bytes >= self.total_bytes
    }

    /// The torrent in the shape of an ordinary download.
    pub fn as_download(&self) -> DownloadItem {
        DownloadItem {
            gid: gid(&self.hash),
            status: match self.state {
                TorrentState::Error | TorrentState::MissingFiles => DownloadStatus::Error,
                _ if self.is_complete() => DownloadStatus::Complete,
                TorrentState::Stopped => DownloadStatus::Paused,
                TorrentState::Queued => DownloadStatus::Waiting,
                _ => DownloadStatus::Active,
            },
            name: self.name.clone(),
            primary_path: Some(self.content_path.clone()).filter(|path| !path.is_empty()),
            info_hash: Some(self.hash.clone()),
            num_seeders: Some(self.seeds),
            total_bytes: self.total_bytes,
            completed_bytes: self.completed_bytes,
            download_speed_bps: self.download_speed_bps,
            realtime_download_speed_bps: self.download_speed_bps,
            upload_speed_bps: self.upload_speed_bps,
            eta_seconds: self.eta_seconds,
            connections: Some(self.seeds + self.peers),
            ..Default::default()
        }
    }
}

/// What only matters while one torrent is open.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentDetails {
    pub hash: String,
    pub comment: String,
    pub created_by: String,
    pub created_at: Option<i64>,
    pub piece_bytes: u64,
    pub pieces_have: u64,
    pub pieces_total: u64,
    pub active_seconds: u64,
    pub seeding_seconds: u64,
    pub downloaded_bytes: u64,
    pub wasted_bytes: u64,
    pub average_download_bps: u64,
    pub average_upload_bps: u64,
    pub connections: u32,
    pub connections_limit: Option<u32>,
    pub reannounce_seconds: u64,
    pub last_seen_complete: Option<i64>,
    /// The torrent squeezed into at most [`PIECE_BUCKETS`] characters: `0` to
    /// `8` for how much of that part is there, `*` for being downloaded.
    pub pieces: String,
    pub files: Vec<TorrentFile>,
    pub trackers: Vec<TorrentTracker>,
    pub peers: Vec<TorrentPeer>,
    pub web_seeds: Vec<String>,
}

pub const PIECE_BUCKETS: usize = 160;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentFile {
    pub index: u32,
    /// Relative to the save path, with `/` between folders.
    pub path: String,
    pub bytes: u64,
    pub progress: f64,
    /// 0 is skipped, 1 normal, 6 high, and 7 first.
    pub priority: u8,
    pub availability: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentTracker {
    pub url: String,
    pub host: String,
    /// `disabled`, `waiting`, `working`, `updating`, or `failing`.
    pub status: String,
    pub message: String,
    pub tier: i64,
    /// DHT, peer exchange, and local discovery, which can't be edited.
    pub builtin: bool,
    pub seeds: Option<u32>,
    pub peers: Option<u32>,
    pub downloads: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentPeer {
    pub address: String,
    pub client: String,
    /// Two letters, lower case, or empty.
    pub country: String,
    pub connection: String,
    pub flags: String,
    pub progress: f64,
    pub download_speed_bps: u64,
    pub upload_speed_bps: u64,
    pub downloaded_bytes: u64,
    pub uploaded_bytes: u64,
}

/// What a `.torrent` file holds, before it is added.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentMeta {
    pub name: String,
    pub hash: String,
    pub total_bytes: u64,
    pub files: Vec<TorrentMetaFile>,
    pub private: bool,
    pub trackers: Vec<String>,
    pub comment: String,
    pub already_added: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentMetaFile {
    pub path: String,
    pub bytes: u64,
}

/// Choices that only apply to torrents.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TorrentOptions {
    /// Overrides where torrents normally go, for this one.
    pub to: Option<TorrentsTo>,
    pub category: Option<String>,
    pub tags: Vec<String>,
    pub sequential: bool,
    pub first_last: bool,
    pub skip_checking: bool,
    /// A priority per file, in [`TorrentMeta`] order.
    pub file_priorities: Option<Vec<u8>>,
    /// Stop a magnet once its file list is known, so files can be chosen.
    pub choose_files: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum TorrentAction {
    Start,
    Stop,
    ForceStart {
        enabled: bool,
    },
    Recheck,
    Reannounce,
    Delete {
        #[serde(default)]
        delete_files: bool,
    },
    SetCategory {
        category: String,
    },
    AddTags {
        tags: Vec<String>,
    },
    RemoveTags {
        tags: Vec<String>,
    },
    MoveTo {
        path: String,
    },
    Rename {
        name: String,
    },
    RenameFile {
        from: String,
        to: String,
    },
    RenameFolder {
        from: String,
        to: String,
    },
    FilePriority {
        files: Vec<u32>,
        priority: u8,
    },
    /// Absent limits stay as they are.
    Limits {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        download: Option<Limit>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        upload: Option<Limit>,
    },
    ShareLimits {
        ratio: f64,
        seeding_minutes: i64,
        inactive_minutes: i64,
    },
    Sequential {
        enabled: bool,
    },
    FirstLast {
        enabled: bool,
    },
    SuperSeeding {
        enabled: bool,
    },
    AutoManage {
        enabled: bool,
    },
    Queue {
        to: QueuePlace,
    },
    AddTrackers {
        urls: Vec<String>,
    },
    EditTracker {
        from: String,
        to: String,
    },
    RemoveTrackers {
        urls: Vec<String>,
    },
    AddPeers {
        peers: Vec<String>,
    },
    BanPeers {
        peers: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum QueuePlace {
    Top,
    Up,
    Down,
    Bottom,
}

/// Changes to the categories and tags themselves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum LabelChange {
    /// Create a category, or move an existing one.
    SaveCategory {
        name: String,
        #[serde(default)]
        save_path: String,
    },
    RemoveCategory {
        name: String,
    },
    CreateTag {
        name: String,
    },
    RemoveTag {
        name: String,
    },
}

/// How to reach qBittorrent. Absent fields are cleared.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct QbtLogin {
    /// Empty to look for it on this machine.
    pub url: String,
    pub username: String,
    pub password: String,
    /// Used instead of a name and password (qBittorrent 5.2 and later).
    pub api_key: String,
}

impl std::fmt::Debug for QbtLogin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QbtLogin")
            .field("url", &self.url)
            .finish_non_exhaustive()
    }
}

/// qBittorrent's settings, described well enough for any UI to draw them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PreferenceGroup {
    pub title: String,
    pub fields: Vec<Preference>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Preference {
    pub key: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub help: String,
    /// `switch`, `number`, `decimal`, `speed`, `choice`, or `text`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    /// The value that means "no limit" or "off", for numbers that have one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unlimited: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<PreferenceOption>,
    pub value: Value,
    /// Why it can't be changed here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreferenceOption {
    pub value: Value,
    pub label: String,
}
