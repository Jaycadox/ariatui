use std::{
    collections::HashSet,
    num::NonZeroU32,
    path::PathBuf,
    sync::{Arc, RwLock},
};

use color_eyre::eyre::{Context, Result, eyre};
use librqbit::{
    AddTorrent, AddTorrentOptions, Api, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig, TorrentStatsState,
    api::{ApiTorrentListOpts, TorrentIdOrHash},
};
use tokio::io::AsyncReadExt;

use crate::{
    api::{DownloadItem, DownloadStatus, TorrentDownloadSnapshot, TorrentFileSnapshot},
    paths::AppPaths,
};

/// Torrent downloads get GIDs in their own namespace so they never collide
/// with aria2's hexadecimal GIDs.
const GID_PREFIX: &str = "torrent:";
const PIECE_MAP_LIMIT: usize = 160;

pub struct TorrentEngine {
    session: Arc<Session>,
    api: Api,
    sequential_torrents: RwLock<HashSet<String>>,
}

impl std::fmt::Debug for TorrentEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TorrentEngine").finish_non_exhaustive()
    }
}

impl TorrentEngine {
    pub async fn new(paths: &AppPaths, default_output_folder: PathBuf) -> Result<Self> {
        paths.ensure_dirs()?;
        tokio::fs::create_dir_all(&paths.torrent_session_dir)
            .await
            .wrap_err_with(|| {
                format!(
                    "failed to create torrent session directory {}",
                    paths.torrent_session_dir.display()
                )
            })?;
        tokio::fs::create_dir_all(&default_output_folder)
            .await
            .wrap_err_with(|| {
                format!(
                    "failed to create torrent download directory {}",
                    default_output_folder.display()
                )
            })?;

        let session = Session::new_with_opts(
            default_output_folder,
            SessionOptions {
                fastresume: true,
                persistence: Some(SessionPersistenceConfig::Json {
                    folder: Some(paths.torrent_session_dir.clone()),
                }),
                disable_dht_persistence: true,
                listen_port_range: Some(49000..49100),
                ..SessionOptions::default()
            },
        )
        .await
        .map_err(|error| eyre!("failed to start torrent engine: {error:#}"))?;
        let api = Api::new(session.clone(), None);
        Ok(Self {
            session,
            api,
            sequential_torrents: RwLock::new(HashSet::new()),
        })
    }

    pub async fn add_url(
        &self,
        url: &str,
        output_folder: PathBuf,
        sequential: bool,
    ) -> Result<String> {
        self.add(AddTorrent::from_url(url), output_folder, sequential)
            .await
    }

    pub async fn add_bytes(
        &self,
        bytes: Vec<u8>,
        output_folder: PathBuf,
        sequential: bool,
    ) -> Result<String> {
        self.add(AddTorrent::from_bytes(bytes), output_folder, sequential)
            .await
    }

    async fn add(
        &self,
        torrent: AddTorrent<'_>,
        output_folder: PathBuf,
        sequential: bool,
    ) -> Result<String> {
        tokio::fs::create_dir_all(&output_folder)
            .await
            .wrap_err_with(|| format!("failed to create {}", output_folder.display()))?;
        // No per-torrent limit: the session-wide limit follows the schedule.
        let response = self
            .session
            .add_torrent(
                torrent,
                Some(AddTorrentOptions {
                    overwrite: true,
                    output_folder: Some(output_folder.display().to_string()),
                    ..AddTorrentOptions::default()
                }),
            )
            .await
            .map_err(|error| eyre!("failed to add torrent: {error:#}"))?;
        let handle = response
            .into_handle()
            .ok_or_else(|| eyre!("the torrent was not added"))?;
        if sequential {
            self.set_sequential(&handle, true);
        }
        Ok(gid(handle.id()))
    }

    fn set_sequential(&self, handle: &Arc<ManagedTorrent>, enabled: bool) {
        let hash = handle.info_hash().as_string();
        let mut sequential = self
            .sequential_torrents
            .write()
            .expect("sequential lock poisoned");
        if enabled {
            if sequential.insert(hash) {
                spawn_sequential_reader(handle.clone());
            }
        } else {
            sequential.remove(&hash);
        }
    }

    pub async fn pause(&self, gid: &str) -> Result<()> {
        let handle = self.handle_from_gid(gid)?;
        self.session
            .pause(&handle)
            .await
            .map_err(|error| eyre!("failed to pause torrent: {error:#}"))
    }

    pub async fn resume(&self, gid: &str) -> Result<()> {
        let handle = self.handle_from_gid(gid)?;
        self.session
            .unpause(&handle)
            .await
            .map_err(|error| eyre!("failed to resume torrent: {error:#}"))
    }

    pub async fn cancel(&self, gid: &str, delete_files: bool) -> Result<()> {
        let id = parse_gid(gid).ok_or_else(|| eyre!("invalid torrent gid: {gid}"))?;
        self.session
            .delete(TorrentIdOrHash::Id(id), delete_files)
            .await
            .map_err(|error| eyre!("failed to remove torrent: {error:#}"))
    }

    pub fn apply_download_limit(&self, limit_bps: Option<u64>) {
        self.session
            .ratelimits
            .set_download_bps(limit_bps.and_then(nonzero_u32));
    }

    pub fn set_sequential_by_hash(&self, hash: &str, enabled: bool) {
        let handle = self.session.with_torrents(|torrents| {
            for (_, handle) in torrents {
                if handle.info_hash().as_string().eq_ignore_ascii_case(hash) {
                    return Some(handle.clone());
                }
            }
            None
        });
        if let Some(handle) = handle {
            self.set_sequential(&handle, enabled);
        }
    }

    pub fn snapshot(&self) -> Vec<TorrentDownloadSnapshot> {
        self.api
            .api_torrent_list_ext(ApiTorrentListOpts { with_stats: true })
            .torrents
            .into_iter()
            .filter_map(|torrent| {
                let id = torrent.id?;
                let stats = torrent.stats?;
                let details = self.api.api_torrent_details(TorrentIdOrHash::Id(id)).ok();
                let live = self
                    .session
                    .get(TorrentIdOrHash::Id(id))
                    .and_then(|handle| handle.live());
                let peers = live.as_ref().map(|live| live.stats_snapshot().peer_stats);
                let peer_ips = live
                    .as_ref()
                    .map(|live| {
                        let mut ips = live
                            .per_peer_stats_snapshot(Default::default())
                            .peers
                            .keys()
                            .cloned()
                            .collect::<Vec<_>>();
                        ips.sort();
                        ips
                    })
                    .unwrap_or_default();
                let piece_map = self
                    .api
                    .api_dump_haves(TorrentIdOrHash::Id(id))
                    .map(|value| truncate_piece_map(&value))
                    .unwrap_or_else(|_| "-".into());
                let files = details
                    .as_ref()
                    .and_then(|details| details.files.as_ref())
                    .map(|files| {
                        files
                            .iter()
                            .enumerate()
                            .map(|(idx, file)| TorrentFileSnapshot {
                                name: file.name.clone(),
                                length: file.length,
                                completed_bytes: stats.file_progress.get(idx).copied().unwrap_or(0),
                                included: file.included,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let sequential_download = self
                    .sequential_torrents
                    .read()
                    .expect("sequential torrent lock poisoned")
                    .contains(torrent.info_hash.as_str());
                Some(TorrentDownloadSnapshot {
                    gid: gid(id),
                    name: torrent
                        .name
                        .clone()
                        .unwrap_or_else(|| torrent.info_hash.clone()),
                    info_hash: torrent.info_hash,
                    output_folder: torrent.output_folder,
                    status: status_from_stats(stats.state, stats.finished),
                    total_bytes: stats.total_bytes,
                    completed_bytes: stats.progress_bytes,
                    download_speed_bps: stats
                        .live
                        .as_ref()
                        .map(|live| speed_to_bps(live.download_speed.mbps))
                        .unwrap_or(0),
                    upload_speed_bps: stats
                        .live
                        .as_ref()
                        .map(|live| speed_to_bps(live.upload_speed.mbps))
                        .unwrap_or(0),
                    live_peers: peers.as_ref().map(|peers| peers.live).unwrap_or(0),
                    seen_peers: peers.as_ref().map(|peers| peers.seen).unwrap_or(0),
                    queued_peers: peers
                        .as_ref()
                        .map(|peers| peers.queued + peers.connecting)
                        .unwrap_or(0),
                    peer_ips,
                    piece_map,
                    sequential_download,
                    files,
                })
            })
            .collect()
    }

    fn handle_from_gid(&self, gid: &str) -> Result<Arc<ManagedTorrent>> {
        let id = parse_gid(gid).ok_or_else(|| eyre!("invalid torrent gid: {gid}"))?;
        self.session
            .get(TorrentIdOrHash::Id(id))
            .ok_or_else(|| eyre!("torrent not found: {gid}"))
    }
}

pub fn is_torrent_gid(gid: &str) -> bool {
    gid.starts_with(GID_PREFIX)
}

fn gid(id: usize) -> String {
    format!("{GID_PREFIX}{id}")
}

fn parse_gid(gid: &str) -> Option<usize> {
    gid.strip_prefix(GID_PREFIX)?.parse().ok()
}

/// Torrents still downloading, as queue items.
pub fn current_items(
    torrents: &[TorrentDownloadSnapshot],
) -> impl Iterator<Item = DownloadItem> + '_ {
    torrents
        .iter()
        .filter(|torrent| !torrent.status.is_terminal())
        .map(download_item_from_torrent)
}

/// Finished or failed torrents, as history items.
pub fn terminal_items(
    torrents: &[TorrentDownloadSnapshot],
) -> impl Iterator<Item = DownloadItem> + '_ {
    torrents
        .iter()
        .filter(|torrent| torrent.status.is_terminal())
        .map(download_item_from_torrent)
}

/// Reading every file front to back makes librqbit fetch pieces in order,
/// which lets media start playing before the download finishes.
fn spawn_sequential_reader(handle: Arc<ManagedTorrent>) {
    tokio::spawn(async move {
        if handle.wait_until_initialized().await.is_err() {
            return;
        }
        let file_count = handle
            .with_metadata(|metadata| metadata.file_infos.len())
            .unwrap_or(0);
        let mut buf = vec![0u8; 256 * 1024];
        for file_id in 0..file_count {
            let Ok(mut stream) = handle.clone().stream(file_id) else {
                continue;
            };
            while matches!(stream.read(&mut buf).await, Ok(read) if read > 0) {}
        }
    });
}

fn download_item_from_torrent(item: &TorrentDownloadSnapshot) -> DownloadItem {
    DownloadItem {
        gid: item.gid.clone(),
        status: item.status,
        name: item.name.clone(),
        primary_path: Some(item.output_folder.clone()),
        source_uri: Some(format!("magnet:?xt=urn:btih:{}", item.info_hash)),
        info_hash: Some(item.info_hash.clone()),
        num_seeders: u32::try_from(item.live_peers).ok(),
        total_bytes: item.total_bytes,
        completed_bytes: item.completed_bytes,
        download_speed_bps: item.download_speed_bps,
        realtime_download_speed_bps: item.download_speed_bps,
        upload_speed_bps: item.upload_speed_bps,
        connections: u32::try_from(item.live_peers).ok(),
        ..Default::default()
    }
}

fn status_from_stats(state: TorrentStatsState, finished: bool) -> DownloadStatus {
    if finished {
        return DownloadStatus::Complete;
    }
    match state {
        TorrentStatsState::Initializing | TorrentStatsState::Live => DownloadStatus::Active,
        TorrentStatsState::Paused => DownloadStatus::Paused,
        TorrentStatsState::Error => DownloadStatus::Error,
    }
}

fn nonzero_u32(value: u64) -> Option<NonZeroU32> {
    NonZeroU32::new(value.min(u32::MAX as u64) as u32)
}

fn speed_to_bps(mib_per_sec: f64) -> u64 {
    (mib_per_sec * 1024.0 * 1024.0).max(0.0) as u64
}

fn truncate_piece_map(value: &str) -> String {
    match value.char_indices().nth(PIECE_MAP_LIMIT) {
        Some((cut, _)) => format!("{}...", &value[..cut]),
        None => value.to_string(),
    }
}
