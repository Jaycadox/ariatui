//! qBittorrent, run by AriaTUI from wherever AriaTUI is open.
//!
//! One task keeps a copy of qBittorrent's state, asking only for what changed.
//! Requests go straight to qBittorrent. When it runs on this machine the two
//! also share one download limit; see [`share`].

mod client;
mod detect;
mod meta;
pub mod model;
mod prefs;
mod share;

use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
    sync::{Arc, Mutex as SyncMutex},
    time::{Duration, Instant},
};

use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex, Notify, watch};
use tracing::{info, warn};

pub use self::meta::{MAX_TORRENT_BYTES, parse as parse_torrent};
use self::{
    client::{Client, Failure, Fallible},
    model::*,
    share::Load,
};
use crate::{
    api::{AddDownload, AddedDownload, ApiError},
    persist, routing,
};

const POLL: Duration = Duration::from_millis(1500);
const RETRY: Duration = Duration::from_secs(5);
const SCAN: Duration = Duration::from_secs(20);
const PREFERENCES: Duration = Duration::from_secs(20);
/// Limits change at most this often while both sides keep downloading.
const REBALANCE: Duration = Duration::from_secs(6);
const MAX_PEERS: usize = 200;

/// What the engine tells this task: its settings and its own downloads.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EngineView {
    pub enabled: bool,
    pub torrents_to: TorrentsTo,
    pub sync_speed: bool,
    /// The limit both sides share.
    pub limit: Option<u64>,
    pub downloading: bool,
    pub speed: u64,
    pub web_port: u16,
}

/// What this task tells everyone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QbtView {
    pub status: QbtSnapshot,
    pub torrents: Vec<Torrent>,
    /// The engine's part of the limit, and the whole limit it is a part of.
    share: Option<(u64, u64)>,
    /// Torrents AriaTUI added that finished since the start.
    pub finished: Vec<String>,
}

impl QbtView {
    /// What the engine may use of `limit`.
    pub fn engine_limit(&self, limit: Option<u64>) -> Option<u64> {
        match (limit, self.share) {
            (Some(limit), Some((whole, part))) if whole == limit => Some(part),
            _ => limit,
        }
    }

    pub fn find(&self, hash: &str) -> Option<&Torrent> {
        self.torrents.iter().find(|torrent| torrent.hash == hash)
    }
}

/// Kept in a file only its owner can read.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    login: QbtLogin,
    /// It was connected at some point, so torrents belong there.
    known: bool,
    /// Whether the limits below were ever read.
    has_limits: bool,
    /// qBittorrent's own download limits; 0 is none.
    own: Limits,
    /// The limits AriaTUI last set, and those before them.
    applied: Vec<Limits>,
    /// Torrents added through AriaTUI that haven't finished.
    watching: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Limits {
    normal: u64,
    alternative: u64,
}

/// The state behind one connection.
struct Link {
    client: Arc<Client>,
    version: String,
    rid: u64,
    raw: HashMap<String, Map<String, Value>>,
    torrents: BTreeMap<String, Torrent>,
    server: Map<String, Value>,
    categories: BTreeMap<String, Value>,
    tags: Vec<String>,
    preferences: Map<String, Value>,
    preferences_at: Option<Instant>,
    /// A smoothed download speed, for sharing the limit.
    speed: f64,
    shared: Option<Shared>,
}

struct Shared {
    whole: u64,
    engine: u64,
    qbt: u64,
    at: Instant,
    both: bool,
}

struct State {
    link: Option<Link>,
    saved: Saved,
    error: Option<Failure>,
    found: Vec<String>,
    finished: Vec<String>,
}

#[derive(Clone)]
pub struct Qbt {
    state: Arc<Mutex<State>>,
    view: Arc<watch::Sender<Arc<QbtView>>>,
    engine: Arc<watch::Sender<EngineView>>,
    wake: Arc<Notify>,
    file: Arc<std::path::PathBuf>,
    /// Idempotency keys of torrents added since the start.
    keys: Arc<SyncMutex<HashMap<String, String>>>,
}

impl Qbt {
    pub fn new(file: &Path) -> Self {
        let saved = persist::load_json::<Saved>(file);
        Self {
            state: Arc::new(Mutex::new(State {
                link: None,
                saved,
                error: None,
                found: Vec::new(),
                finished: Vec::new(),
            })),
            view: Arc::new(watch::channel(Arc::default()).0),
            engine: Arc::new(watch::channel(EngineView::default()).0),
            wake: Arc::default(),
            file: Arc::new(file.to_path_buf()),
            keys: Arc::default(),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<QbtView>> {
        self.view.subscribe()
    }

    pub fn view(&self) -> Arc<QbtView> {
        self.view.borrow().clone()
    }

    /// Called by the engine whenever it looked at its own downloads.
    pub fn update(&self, next: EngineView) {
        let urgent = {
            let now = self.engine.borrow();
            (now.enabled, now.sync_speed, now.torrents_to, now.limit)
                != (next.enabled, next.sync_speed, next.torrents_to, next.limit)
        };
        self.engine.send_replace(next);
        if urgent {
            self.wake.notify_one();
        }
    }

    pub async fn run(self) {
        loop {
            let wait = self.refresh().await;
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = self.wake.notified() => {}
            }
        }
    }

    /// Give qBittorrent its own limits back before the daemon stops.
    pub async fn release(&self) {
        let mut state = self.state.lock().await;
        let own = state.saved.own;
        self.set_limits(&mut state, own).await;
    }

    /// Look once, and say when to look again.
    async fn refresh(&self) -> Duration {
        let mut state = self.state.lock().await;
        let engine = self.engine.borrow().clone();
        if !engine.enabled {
            if state.link.is_some() {
                let own = state.saved.own;
                self.set_limits(&mut state, own).await;
                state.link = None;
            }
            state.error = None;
            self.publish(&state, &engine);
            return Duration::from_secs(3600);
        }
        if state.link.is_none() {
            self.connect(&mut state, engine.web_port).await;
        }
        let wait = if state.link.is_none() {
            if state.saved.login.url.is_empty() {
                SCAN
            } else {
                RETRY
            }
        } else {
            match self.poll(&mut state).await {
                Ok(()) => {
                    state.error = None;
                    self.share_limit(&mut state, &engine).await;
                    POLL
                }
                Err(failure) => {
                    warn!("lost qBittorrent: {}", ApiError::from(failure.clone()));
                    state.link = None;
                    state.error = Some(failure);
                    RETRY
                }
            }
        };
        self.publish(&state, &engine);
        wait
    }

    async fn connect(&self, state: &mut State, own_port: u16) {
        let login = state.saved.login.clone();
        let candidates = if login.url.is_empty() {
            tokio::task::spawn_blocking(move || detect::candidates(own_port))
                .await
                .unwrap_or_default()
        } else {
            vec![login.url.clone()]
        };
        let mut failure = None;
        let mut found = Vec::new();
        for url in candidates {
            let client = Client::new(&url, login.clone());
            if login.url.is_empty() && !client.is_qbittorrent().await {
                continue;
            }
            found.push(url.clone());
            if state.link.is_some() {
                continue;
            }
            match client.version().await {
                Ok(version) => {
                    info!("connected to qBittorrent {version} at {url}");
                    state.link = Some(Link {
                        client: Arc::new(client),
                        version,
                        rid: 0,
                        raw: HashMap::new(),
                        torrents: BTreeMap::new(),
                        server: Map::new(),
                        categories: BTreeMap::new(),
                        tags: Vec::new(),
                        preferences: Map::new(),
                        preferences_at: None,
                        speed: 0.0,
                        shared: None,
                    });
                }
                Err(error) => {
                    failure.get_or_insert((url, error));
                }
            };
        }
        state.found = found;
        if state.link.is_some() {
            state.error = None;
            if !state.saved.known {
                state.saved.known = true;
                self.save(&state.saved);
            }
        } else {
            state.error = match failure {
                Some((_, error)) => Some(error),
                None if state.saved.known => Some(Failure::Unreachable(
                    "qBittorrent isn't running on this machine".into(),
                )),
                None => None,
            };
        }
    }

    async fn poll(&self, state: &mut State) -> Fallible<()> {
        let Some(link) = &mut state.link else {
            return Ok(());
        };
        let rid = link.rid.to_string();
        let update: Value = link.client.get("sync/maindata", &[("rid", &rid)]).await?;
        let before = link
            .torrents
            .values()
            .filter(|torrent| torrent.is_complete())
            .map(|torrent| torrent.hash.clone())
            .collect::<std::collections::HashSet<_>>();
        link.merge(update);
        let done = |link: &Link, hash: &String| {
            !before.contains(hash) && link.torrents.get(hash).is_some_and(Torrent::is_complete)
        };
        let (finished, watching): (Vec<_>, Vec<_>) = std::mem::take(&mut state.saved.watching)
            .into_iter()
            .partition(|hash| done(link, hash));
        state.saved.watching = watching;
        let stale = link
            .preferences_at
            .is_none_or(|at| at.elapsed() > PREFERENCES);
        if stale {
            link.preferences = link.client.get("app/preferences", &[]).await?;
            link.preferences_at = Some(Instant::now());
        }
        if !finished.is_empty() {
            state.finished.extend(finished);
            self.save(&state.saved);
        }
        self.notice_own_limits(state);
        Ok(())
    }

    /// A limit AriaTUI didn't set is one somebody chose in qBittorrent.
    fn notice_own_limits(&self, state: &mut State) {
        let Some(seen) = state.link.as_ref().and_then(Link::limits) else {
            return;
        };
        let Limits {
            normal,
            alternative,
        } = seen;
        let saved = &mut state.saved;
        if saved.applied.contains(&seen) || (saved.has_limits && saved.own == seen) {
            return;
        }
        let ours = |value, pick: fn(&Limits) -> u64| saved.applied.iter().any(|l| pick(l) == value);
        saved.own = Limits {
            normal: if ours(normal, |l| l.normal) {
                saved.own.normal
            } else {
                normal
            },
            alternative: if ours(alternative, |l| l.alternative) {
                saved.own.alternative
            } else {
                alternative
            },
        };
        saved.has_limits = true;
        self.save(&state.saved);
    }

    async fn share_limit(&self, state: &mut State, engine: &EngineView) {
        let own = state.saved.own;
        let Some(link) = &mut state.link else { return };
        let speed = link.number("dl_info_speed").unwrap_or(0) as f64;
        link.speed = link.speed * 0.6 + speed * 0.4;
        let limit = engine
            .limit
            .filter(|limit| *limit > 0 && engine.sync_speed && is_local(&link.client.url));
        let Some(limit) = limit else {
            link.shared = None;
            return self.set_limits(state, own).await;
        };
        let alternative = link.flag("use_alt_speed_limits");
        let ceiling = Some(if alternative {
            own.alternative
        } else {
            own.normal
        })
        .filter(|bps| *bps > 0);
        let downloading = link
            .torrents
            .values()
            .any(|torrent| torrent.state.wants_download());
        let previous = link.shared.as_ref();
        let ours = Load {
            active: engine.downloading,
            speed: engine.speed,
            limit: previous.map(|shared| shared.engine).or(Some(limit)),
            ceiling: None,
        };
        let theirs = Load {
            active: downloading,
            speed: link.speed as u64,
            limit: previous.map(|shared| shared.qbt).or(Some(limit)),
            ceiling,
        };
        let (for_engine, for_qbt) = share::split(limit, ours, theirs);
        let both = ours.active && theirs.active;
        let keep = previous.is_some_and(|shared| {
            shared.whole == limit
                && shared.both == both
                && (shared.at.elapsed() < REBALANCE || !share::differs(shared.qbt, for_qbt))
        });
        if !keep {
            link.shared = Some(Shared {
                whole: limit,
                engine: for_engine,
                qbt: for_qbt,
                at: Instant::now(),
                both,
            });
        }
        let part = link.shared.as_ref().map_or(limit, |shared| shared.qbt);
        // qBittorrent counts in KiB, and 0 would be no limit at all.
        let part = (part / 1024).max(1) * 1024;
        let cap = |own: u64| if own == 0 { part } else { own.min(part) };
        let next = Limits {
            normal: cap(own.normal),
            alternative: cap(own.alternative),
        };
        self.set_limits(state, next).await;
    }

    /// Change qBittorrent's download limits, remembering first that it was us.
    async fn set_limits(&self, state: &mut State, next: Limits) {
        let State { link, saved, .. } = state;
        let Some(link) = link else { return };
        if !saved.has_limits {
            return;
        }
        if link.limits() == Some(next) {
            return;
        }
        saved.applied.retain(|limits| *limits != next);
        saved.applied.push(next);
        let extra = saved.applied.len().saturating_sub(4);
        saved.applied.drain(..extra);
        self.save(saved);
        let body = json!({ "dl_limit": next.normal, "alt_dl_limit": next.alternative });
        match link
            .client
            .post("app/setPreferences", &[("json", body.to_string())])
            .await
        {
            Ok(_) => {
                link.preferences
                    .insert("dl_limit".into(), json!(next.normal));
                link.preferences
                    .insert("alt_dl_limit".into(), json!(next.alternative));
            }
            Err(error) => warn!(
                "could not set qBittorrent's limit: {}",
                ApiError::from(error)
            ),
        }
    }

    fn save(&self, saved: &Saved) {
        if let Err(error) = persist::save_private_json(&self.file, saved) {
            warn!("failed to save {}: {error:#}", self.file.display());
        }
    }

    fn publish(&self, state: &State, engine: &EngineView) {
        let view = state.view(engine);
        self.view.send_if_modified(|current| {
            let changed = **current != view;
            if changed {
                *current = Arc::new(view);
            }
            changed
        });
    }

    /* -------------------------------------------------------------------- */
    /* Requests                                                             */
    /* -------------------------------------------------------------------- */

    async fn client(&self) -> Result<Arc<Client>, ApiError> {
        if let Some(link) = &self.state.lock().await.link {
            return Ok(link.client.clone());
        }
        // It may have come back since the last look.
        self.refresh().await;
        let state = self.state.lock().await;
        match (&state.link, &state.error) {
            (Some(link), _) => Ok(link.client.clone()),
            (None, Some(error)) => Err(error.clone().into()),
            (None, None) => Err(ApiError::unavailable("qBittorrent isn't connected")),
        }
    }

    /// Whether a new torrent goes to qBittorrent. Once qBittorrent is in use
    /// this never quietly falls back to the built-in engine: that one doesn't
    /// go through whatever VPN qBittorrent has.
    pub async fn takes(&self, asked: Option<TorrentsTo>) -> bool {
        let looked = self.view.borrow().status.link != QbtLink::Off;
        if !looked && self.engine.borrow().enabled {
            // The daemon only just started.
            self.refresh().await;
        }
        let view = self.view.borrow();
        match asked {
            Some(TorrentsTo::BuiltIn) => false,
            Some(TorrentsTo::Automatic) | None => view.status.takes_torrents,
        }
    }

    pub async fn sign_in(&self, login: QbtLogin) -> Result<(), ApiError> {
        let login = QbtLogin {
            url: normalize(&login.url)?,
            username: login.username.trim().into(),
            password: login.password,
            api_key: login.api_key.trim().into(),
        };
        {
            let mut state = self.state.lock().await;
            let before = state.saved.login.clone();
            let own = state.saved.own;
            self.set_limits(&mut state, own).await;
            state.link = None;
            state.saved.login = login;
            let port = self.engine.borrow().web_port;
            self.connect(&mut state, port).await;
            if state.link.is_none() {
                let error = state.error.clone().unwrap_or_else(|| {
                    Failure::Unreachable("no qBittorrent was found on this machine".into())
                });
                // Keep what worked before, if anything did.
                state.saved.login = before;
                return Err(ApiError::invalid(ApiError::from(error).message));
            }
            // Another qBittorrent has other limits.
            state.saved.has_limits = false;
            state.saved.applied.clear();
            self.save(&state.saved);
        }
        self.refresh().await;
        Ok(())
    }

    /// Forget the address, the login, and that qBittorrent was ever used.
    pub async fn forget(&self) {
        {
            let mut state = self.state.lock().await;
            let own = state.saved.own;
            self.set_limits(&mut state, own).await;
            state.link = None;
            state.error = None;
            state.saved = Saved::default();
            self.save(&state.saved);
        }
        self.refresh().await;
    }

    pub async fn inspect(&self, bytes: &[u8]) -> Result<TorrentMeta, ApiError> {
        let mut meta = meta::parse(bytes)?;
        meta.already_added = self.view().find(&meta.hash).is_some();
        Ok(meta)
    }

    pub async fn add(
        &self,
        add: &AddDownload,
        file: Option<Vec<u8>>,
    ) -> Result<AddedDownload, ApiError> {
        let client = self.client().await.map_err(|error| ApiError {
            message: format!("{}, so the torrent wasn't added", error.message),
            ..error
        })?;
        let key = add
            .idempotency_key
            .clone()
            .filter(|key| !key.trim().is_empty());
        let known = key
            .as_ref()
            .and_then(|key| self.keys.lock().expect("keys poisoned").get(key).cloned());
        // A v2-only file can't be read here, but qBittorrent takes it.
        let meta = file.as_deref().and_then(|bytes| meta::parse(bytes).ok());
        if file.is_some() && meta.is_none() && !looks_like_torrent(file.as_deref()) {
            return Err(ApiError::invalid("that link didn't lead to a torrent file"));
        }
        let hash = known.or_else(|| match &meta {
            Some(meta) => Some(meta.hash.clone()),
            None => meta::magnet_hash(&add.url),
        });
        if let Some(torrent) = hash
            .as_ref()
            .and_then(|hash| self.view().find(hash).cloned())
        {
            return Ok(AddedDownload {
                gid: gid(&torrent.hash),
                name: torrent.name.clone(),
                directory: torrent.save_path.clone(),
                created: false,
                download: Some(torrent.as_download()),
            });
        }

        let options = &add.torrent;
        let priorities = options
            .file_priorities
            .clone()
            .filter(|list| list.iter().any(|priority| *priority != 1));
        if let (Some(list), Some(meta)) = (&priorities, &meta) {
            if list.len() != meta.files.len() {
                return Err(ApiError::invalid(
                    "choose a priority for every file in the torrent",
                ));
            }
            if list.iter().all(|priority| *priority == 0) {
                return Err(ApiError::invalid("choose at least one file"));
            }
        }
        let mut fields = Vec::new();
        let mut field = |key: &'static str, value: String| fields.push((key, value));
        if let Some(folder) = clean(&add.directory) {
            let folder = if is_local(&client.url) {
                routing::validate_directory(folder)
                    .map_err(|error| ApiError::from_report(&error))?
                    .display()
                    .to_string()
            } else {
                folder.to_string()
            };
            field("savepath", folder);
            field("autoTMM", "false".into());
        }
        if let Some(category) = clean(&options.category) {
            field("category", category.into());
            // With automatic management off, qBittorrent may ignore the
            // category's folder.
            if clean(&add.directory).is_none()
                && let Some(folder) = self.category_folder(category).await
            {
                field("savepath", folder);
            }
        }
        if !options.tags.is_empty() {
            field("tags", options.tags.join(","));
        }
        if let Some(name) = clean(&add.filename) {
            field("rename", name.into());
        }
        if options.sequential {
            field("sequentialDownload", "true".into());
        }
        if options.first_last {
            field("firstLastPiecePrio", "true".into());
        }
        if options.skip_checking {
            field("skip_checking", "true".into());
        }
        if options.choose_files && file.is_none() {
            field("stopCondition", "MetadataReceived".into());
        }
        if add.paused || priorities.is_some() {
            // The name changed in 5.0.
            field("stopped", "true".into());
            field("paused", "true".into());
        }
        let reply = client.add(file.as_deref(), add.url.trim(), &fields).await?;
        if reply["failure_count"].as_u64().unwrap_or(0) > 0 {
            return Err(ApiError::invalid("qBittorrent didn't accept that torrent"));
        }
        let hash = reply["added_torrent_ids"][0]
            .as_str()
            .map(str::to_string)
            .or(hash)
            .ok_or_else(|| ApiError::invalid("that magnet link has no usable hash"))?;

        let torrent = self.wait_for(&client, &hash).await?;
        if let Some(list) = priorities {
            choose_files(&client, &hash, &list).await?;
            if !add.paused {
                post_first(&client, ["torrents/start", "torrents/resume"], &hash, &[]).await?;
            }
        }
        if let Some(key) = key {
            self.keys
                .lock()
                .expect("keys poisoned")
                .insert(key, hash.clone());
        }
        {
            let mut state = self.state.lock().await;
            state.saved.watching.push(hash.clone());
            let extra = state.saved.watching.len().saturating_sub(500);
            state.saved.watching.drain(..extra);
            self.save(&state.saved);
        }
        self.refresh().await;
        let text = |key: &str| torrent[key].as_str().unwrap_or_default().to_string();
        Ok(AddedDownload {
            gid: gid(&hash),
            name: match (&meta, clean(&add.filename)) {
                (_, Some(name)) => name.into(),
                (Some(meta), None) if !meta.name.is_empty() => meta.name.clone(),
                _ => text("name"),
            },
            directory: text("save_path"),
            created: true,
            download: self.view().find(&hash).map(Torrent::as_download),
        })
    }

    /// Where a category saves, unless qBittorrent takes care of that itself.
    async fn category_folder(&self, category: &str) -> Option<String> {
        let state = self.state.lock().await;
        let link = state.link.as_ref()?;
        let automatic = link.preferences.get("auto_tmm_enabled") == Some(&json!(true));
        let folder = link.categories.get(category)?["savePath"].as_str()?;
        // Relative folders are resolved by qBittorrent.
        (!automatic && folder.starts_with('/')).then(|| folder.to_string())
    }

    /// Adding finishes in the background, so wait until the torrent shows up.
    async fn wait_for(&self, client: &Client, hash: &str) -> Result<Value, ApiError> {
        for _ in 0..40 {
            let found: Vec<Value> = client.get("torrents/info", &[("hashes", hash)]).await?;
            if let Some(torrent) = found.into_iter().next()
                && torrent["state"] != "checkingResumeData"
            {
                return Ok(torrent);
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        Err(ApiError::unavailable(
            "qBittorrent took the torrent but hasn't listed it yet",
        ))
    }

    pub async fn act(&self, hashes: &[String], action: &TorrentAction) -> Result<(), ApiError> {
        let client = self.client().await?;
        let all = hashes.len() == 1 && hashes[0] == "all";
        let valid =
            |hash: &String| hash.len() >= 40 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
        if hashes.is_empty() || !(all || hashes.iter().all(valid)) {
            return Err(ApiError::invalid("choose a torrent first"));
        }
        let on = hashes.join("|");
        self.perform(&client, &on, all, action).await?;
        self.refresh().await;
        Ok(())
    }

    async fn perform(
        &self,
        client: &Client,
        on: &str,
        all: bool,
        action: &TorrentAction,
    ) -> Result<(), ApiError> {
        use TorrentAction::*;
        let single = || -> Result<&str, ApiError> {
            if all || on.contains('|') {
                Err(ApiError::invalid("that works on one torrent at a time"))
            } else {
                Ok(on)
            }
        };
        let many = |path: &'static str, extra: Vec<(&'static str, String)>| async move {
            let mut form = vec![("hashes", on.to_string())];
            form.extend(extra);
            client.post(path, &form).await.map(|_| ())
        };
        let one = |path: &'static str, extra: Vec<(&'static str, String)>| async move {
            let mut form = vec![("hash", single()?.to_string())];
            form.extend(extra);
            client.post(path, &form).await?;
            Ok::<_, ApiError>(())
        };
        match action {
            Start => post_first(client, ["torrents/start", "torrents/resume"], on, &[]).await?,
            Stop => post_first(client, ["torrents/stop", "torrents/pause"], on, &[]).await?,
            ForceStart { enabled } => {
                many(
                    "torrents/setForceStart",
                    vec![("value", enabled.to_string())],
                )
                .await?
            }
            Recheck => many("torrents/recheck", vec![]).await?,
            Reannounce => many("torrents/reannounce", vec![]).await?,
            Delete { delete_files } => {
                many(
                    "torrents/delete",
                    vec![("deleteFiles", delete_files.to_string())],
                )
                .await?
            }
            SetCategory { category } => {
                many(
                    "torrents/setCategory",
                    vec![("category", category.trim().into())],
                )
                .await?
            }
            AddTags { tags } => many("torrents/addTags", vec![("tags", tags.join(","))]).await?,
            RemoveTags { tags } => {
                many("torrents/removeTags", vec![("tags", tags.join(","))]).await?
            }
            MoveTo { path } => {
                let path = path.trim();
                if !path.starts_with('/') && !path.contains(":\\") {
                    return Err(ApiError::invalid("type the folder's full path"));
                }
                many("torrents/setLocation", vec![("location", path.into())]).await?
            }
            Rename { name } => one("torrents/rename", vec![("name", name.trim().into())]).await?,
            RenameFile { from, to } => {
                one(
                    "torrents/renameFile",
                    vec![("oldPath", from.clone()), ("newPath", to.trim().into())],
                )
                .await?
            }
            RenameFolder { from, to } => {
                one(
                    "torrents/renameFolder",
                    vec![("oldPath", from.clone()), ("newPath", to.trim().into())],
                )
                .await?
            }
            FilePriority { files, priority } => {
                if !matches!(priority, 0 | 1 | 6 | 7) {
                    return Err(ApiError::invalid("a file's priority is 0, 1, 6, or 7"));
                }
                one("torrents/filePrio", priority_form(files, *priority)).await?
            }
            Limits { download, upload } => {
                let bytes = |limit: &crate::state::Limit| limit.bps().unwrap_or(0).to_string();
                if let Some(limit) = download {
                    many("torrents/setDownloadLimit", vec![("limit", bytes(limit))]).await?;
                }
                if let Some(limit) = upload {
                    many("torrents/setUploadLimit", vec![("limit", bytes(limit))]).await?;
                }
            }
            ShareLimits {
                ratio,
                seeding_minutes,
                inactive_minutes,
            } => {
                many(
                    "torrents/setShareLimits",
                    vec![
                        ("ratioLimit", ratio.to_string()),
                        ("seedingTimeLimit", seeding_minutes.to_string()),
                        ("inactiveSeedingTimeLimit", inactive_minutes.to_string()),
                        // Needed since 5.3 and ignored before.
                        ("shareLimitAction", "Default".into()),
                        ("shareLimitsMode", "Default".into()),
                    ],
                )
                .await?
            }
            Sequential { enabled } | FirstLast { enabled } => {
                let (path, key) = match action {
                    Sequential { .. } => ("torrents/toggleSequentialDownload", "seq_dl"),
                    _ => ("torrents/toggleFirstLastPiecePrio", "f_l_piece_prio"),
                };
                // qBittorrent can only flip these, so ask which ones differ.
                let query = [("hashes", if all { "" } else { on })];
                let query = if all { &query[..0] } else { &query[..] };
                let now: Vec<Value> = client.get("torrents/info", query).await?;
                let hashes = now
                    .iter()
                    .filter(|torrent| torrent[key].as_bool() != Some(*enabled))
                    .filter_map(|torrent| torrent["hash"].as_str())
                    .collect::<Vec<_>>()
                    .join("|");
                if !hashes.is_empty() {
                    client.post(path, &[("hashes", hashes)]).await?;
                }
            }
            SuperSeeding { enabled } => {
                many(
                    "torrents/setSuperSeeding",
                    vec![("value", enabled.to_string())],
                )
                .await?
            }
            AutoManage { enabled } => {
                many(
                    "torrents/setAutoManagement",
                    vec![("enable", enabled.to_string())],
                )
                .await?
            }
            Queue { to } => {
                let path = match to {
                    QueuePlace::Top => "torrents/topPrio",
                    QueuePlace::Up => "torrents/increasePrio",
                    QueuePlace::Down => "torrents/decreasePrio",
                    QueuePlace::Bottom => "torrents/bottomPrio",
                };
                match many(path, vec![]).await {
                    Err(Failure::Refused(StatusCode::CONFLICT, _)) => {
                        return Err(ApiError::invalid(
                            "turn on “Limit how many torrents run” to order the queue",
                        ));
                    }
                    other => other?,
                }
            }
            AddTrackers { urls } => {
                one(
                    "torrents/addTrackers",
                    vec![("urls", lines(urls).join("\n"))],
                )
                .await?
            }
            EditTracker { from, to } => {
                one(
                    "torrents/editTracker",
                    vec![
                        ("origUrl", from.clone()),
                        ("url", from.clone()),
                        ("newUrl", to.trim().into()),
                    ],
                )
                .await?
            }
            RemoveTrackers { urls } => {
                one(
                    "torrents/removeTrackers",
                    vec![("urls", lines(urls).join("|"))],
                )
                .await?
            }
            AddPeers { peers } => {
                many("torrents/addPeers", vec![("peers", lines(peers).join("|"))]).await?
            }
            BanPeers { peers } => {
                client
                    .post("transfer/banPeers", &[("peers", lines(peers).join("|"))])
                    .await?;
            }
        }
        Ok(())
    }

    pub async fn change_labels(&self, change: &LabelChange) -> Result<(), ApiError> {
        let client = self.client().await?;
        let named = |name: &str| match name.trim() {
            "" => Err(ApiError::invalid("type a name")),
            name => Ok(name.to_string()),
        };
        match change {
            LabelChange::SaveCategory { name, save_path } => {
                let name = named(name)?;
                let exists = self
                    .view()
                    .status
                    .categories
                    .iter()
                    .any(|category| category.name == name);
                let path = if exists {
                    "torrents/editCategory"
                } else {
                    "torrents/createCategory"
                };
                let form = [("category", name), ("savePath", save_path.trim().into())];
                client.post(path, &form).await?;
            }
            LabelChange::RemoveCategory { name } => {
                let form = [("categories", named(name)?)];
                client.post("torrents/removeCategories", &form).await?;
            }
            LabelChange::CreateTag { name } => {
                client
                    .post("torrents/createTags", &[("tags", named(name)?)])
                    .await?;
            }
            LabelChange::RemoveTag { name } => {
                client
                    .post("torrents/deleteTags", &[("tags", named(name)?)])
                    .await?;
            }
        }
        self.refresh().await;
        Ok(())
    }

    /// Switch between qBittorrent's normal and alternative limits.
    pub async fn alternative_limits(&self, enabled: bool) -> Result<(), ApiError> {
        let client = self.client().await?;
        if self.view().status.stats.alternative_limits != enabled {
            client.post("transfer/toggleSpeedLimitsMode", &[]).await?;
            self.refresh().await;
        }
        Ok(())
    }

    fn vpn(&self) -> Option<String> {
        let network = &self.view.borrow().status.network;
        network.vpn.then(|| network.interface.clone())
    }

    pub async fn preferences(&self) -> Result<Vec<PreferenceGroup>, ApiError> {
        let client = self.client().await?;
        let mut values: Map<String, Value> = client.get("app/preferences", &[]).await?;
        let state = self.state.lock().await;
        if state.saved.has_limits {
            // Show the limits the user chose, not the share in use.
            values.insert("dl_limit".into(), json!(state.saved.own.normal));
            values.insert("alt_dl_limit".into(), json!(state.saved.own.alternative));
        }
        Ok(prefs::describe(&values, self.vpn().as_deref()))
    }

    pub async fn set_preferences(&self, changes: &Map<String, Value>) -> Result<(), ApiError> {
        let client = self.client().await?;
        let mut changes = prefs::validate(changes, self.vpn().as_deref())?;
        {
            let mut state = self.state.lock().await;
            let state = &mut *state;
            let own = &mut state.saved.own;
            let kib = |value: Value| value.as_u64().unwrap_or(0) / 1024 * 1024;
            let normal = changes.remove("dl_limit").map(kib);
            let alternative = changes.remove("alt_dl_limit").map(kib);
            if normal.is_some() || alternative.is_some() {
                own.normal = normal.unwrap_or(own.normal);
                own.alternative = alternative.unwrap_or(own.alternative);
                state.saved.has_limits = true;
                if let Some(link) = &mut state.link {
                    link.shared = None;
                    // What it has now is no longer anyone's choice.
                    if let Some(limits) = link.limits() {
                        state.saved.applied.push(limits);
                    }
                }
                self.save(&state.saved);
            }
        }
        if !changes.is_empty() {
            let body = Value::Object(changes).to_string();
            client.post("app/setPreferences", &[("json", body)]).await?;
        }
        if let Some(link) = &mut self.state.lock().await.link {
            link.preferences_at = None;
        }
        self.refresh().await;
        Ok(())
    }

    pub async fn details(&self, hash: &str) -> Result<TorrentDetails, ApiError> {
        let client = self.client().await?;
        let query = [("hash", hash)];
        let (properties, files, trackers, pieces, peers, seeds) = tokio::join!(
            client.get::<Value>("torrents/properties", &query),
            client.get::<Vec<Value>>("torrents/files", &query),
            client.get::<Vec<Value>>("torrents/trackers", &query),
            client.get::<Vec<u8>>("torrents/pieceStates", &query),
            client.get::<Value>("sync/torrentPeers", &query),
            client.get::<Vec<Value>>("torrents/webseeds", &query),
        );
        Ok(read_details(
            hash,
            &properties?,
            &files.unwrap_or_default(),
            &trackers.unwrap_or_default(),
            &pieces.unwrap_or_default(),
            &peers.unwrap_or_default(),
            &seeds.unwrap_or_default(),
        ))
    }

    pub async fn export(&self, hash: &str) -> Result<Vec<u8>, ApiError> {
        let client = self.client().await?;
        let response = client
            .send(Method::GET, "torrents/export", |request| {
                request.query(&[("hash", hash)])
            })
            .await?;
        let bytes = response.bytes().await;
        bytes
            .map(|bytes| bytes.to_vec())
            .map_err(|_| ApiError::unavailable("qBittorrent stopped halfway"))
    }

    /// Hand one request of a qBittorrent client (such as Sonarr) through.
    pub async fn forward(
        &self,
        method: Method,
        path_and_query: &str,
        content_type: Option<&str>,
        body: Vec<u8>,
    ) -> Result<(StatusCode, String, Vec<u8>), ApiError> {
        let client = self.client().await?;
        let sent = client
            .send(method, path_and_query, |request| {
                let request = request.body(body.clone());
                match content_type {
                    Some(kind) => request.header("content-type", kind),
                    None => request,
                }
            })
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(Failure::Refused(status, message)) => {
                return Ok((status, "text/plain".into(), message.into_bytes()));
            }
            Err(error) => return Err(error.into()),
        };
        let status = response.status();
        let kind = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("text/plain")
            .to_string();
        let bytes = response.bytes().await.unwrap_or_default().to_vec();
        Ok((status, kind, bytes))
    }
}

impl Link {
    fn merge(&mut self, update: Value) {
        let Value::Object(mut update) = update else {
            return;
        };
        if let Some(rid) = update.get("rid").and_then(Value::as_u64) {
            self.rid = rid;
        }
        if update.get("full_update") == Some(&json!(true)) {
            self.raw.clear();
            self.torrents.clear();
            self.categories.clear();
            self.tags.clear();
        }
        if let Some(Value::Object(torrents)) = update.remove("torrents") {
            for (hash, change) in torrents {
                let Value::Object(change) = change else {
                    continue;
                };
                let raw = self.raw.entry(hash.clone()).or_default();
                raw.extend(change);
                self.torrents.insert(hash.clone(), read_torrent(&hash, raw));
            }
        }
        let list = |value: Option<Value>| -> Vec<String> {
            value
                .and_then(|value| serde_json::from_value(value).ok())
                .unwrap_or_default()
        };
        for hash in list(update.remove("torrents_removed")) {
            self.raw.remove(&hash);
            self.torrents.remove(&hash);
        }
        if let Some(Value::Object(categories)) = update.remove("categories") {
            for (name, change) in categories {
                match (self.categories.get_mut(&name), change) {
                    (Some(Value::Object(old)), Value::Object(change)) => old.extend(change),
                    (_, change) => {
                        self.categories.insert(name, change);
                    }
                }
            }
        }
        for name in list(update.remove("categories_removed")) {
            self.categories.remove(&name);
        }
        self.tags.extend(list(update.remove("tags")));
        let gone = list(update.remove("tags_removed"));
        self.tags.retain(|tag| !gone.contains(tag));
        self.tags.sort();
        self.tags.dedup();
        if let Some(Value::Object(server)) = update.remove("server_state") {
            self.server.extend(server);
        }
    }

    /// The download limits qBittorrent has now.
    fn limits(&self) -> Option<Limits> {
        let read = |key| self.preferences.get(key).and_then(Value::as_u64);
        Some(Limits {
            normal: read("dl_limit")?,
            alternative: read("alt_dl_limit")?,
        })
    }

    fn number(&self, key: &str) -> Option<u64> {
        self.server.get(key).and_then(Value::as_u64)
    }

    fn flag(&self, key: &str) -> bool {
        self.server.get(key).and_then(Value::as_bool) == Some(true)
    }

    fn network(&self) -> QbtNetwork {
        let text = |map: &Map<String, Value>, key: &str| {
            map.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let interface = text(&self.preferences, "current_network_interface");
        let local = is_local(&self.client.url);
        let external = ["last_external_address_v4", "last_external_address_v6"]
            .iter()
            .map(|key| text(&self.server, key))
            .find(|ip| !ip.is_empty());
        QbtNetwork {
            status: text(&self.server, "connection_status"),
            vpn: !interface.is_empty() && detect::is_tunnel(&interface),
            interface_up: !local || detect::interface_exists(&interface),
            interface,
            listen_port: self
                .preferences
                .get("listen_port")
                .and_then(Value::as_u64)
                .and_then(|port| u16::try_from(port).ok())
                .unwrap_or(0),
            external_ip: external.unwrap_or_default(),
        }
    }
}

impl State {
    fn view(&self, engine: &EngineView) -> QbtView {
        let mut status = QbtSnapshot {
            torrents_to: engine.torrents_to,
            custom_url: !self.saved.login.url.is_empty(),
            found: self.found.clone(),
            error: self
                .error
                .clone()
                .map(|failure| ApiError::from(failure).message),
            ..Default::default()
        };
        status.speed.sync = engine.sync_speed;
        let Some(link) = &self.link else {
            status.link = match &self.error {
                _ if !engine.enabled => QbtLink::Off,
                Some(Failure::Login(_)) => QbtLink::NeedsLogin,
                Some(_) => QbtLink::Offline,
                None => QbtLink::Searching,
            };
            status.url = match self.saved.login.url.as_str() {
                "" => self.found.first().cloned().unwrap_or_default(),
                url => url.into(),
            };
            status.local = status.url.is_empty() || is_local(&status.url);
            status.takes_torrents = engine.enabled
                && engine.torrents_to == TorrentsTo::Automatic
                && (self.saved.known || self.error.is_some());
            return QbtView {
                status,
                finished: self.finished.clone(),
                ..Default::default()
            };
        };
        let unlimited_at_zero = |value: Option<u64>| value.filter(|bps| *bps > 0);
        status.link = QbtLink::Connected;
        status.url = link.client.url.clone();
        status.version = link.version.clone();
        status.local = is_local(&link.client.url);
        status.takes_torrents = engine.torrents_to == TorrentsTo::Automatic;
        status.network = link.network();
        if !status.network.interface_up {
            status.error = Some(format!(
                "{} is down, so qBittorrent has no connection until the VPN is back",
                status.network.interface
            ));
        }
        status.stats = QbtStats {
            download_speed_bps: link.number("dl_info_speed").unwrap_or(0),
            upload_speed_bps: link.number("up_info_speed").unwrap_or(0),
            upload_limit_bps: unlimited_at_zero(link.number("up_rate_limit")),
            session_downloaded: link.number("dl_info_data").unwrap_or(0),
            session_uploaded: link.number("up_info_data").unwrap_or(0),
            all_time_downloaded: link.number("alltime_dl").unwrap_or(0),
            all_time_uploaded: link.number("alltime_ul").unwrap_or(0),
            free_space: link.number("free_space_on_disk"),
            peers: link.number("total_peer_connections").unwrap_or(0),
            dht_nodes: link.number("dht_nodes").unwrap_or(0),
            alternative_limits: link.flag("use_alt_speed_limits"),
        };
        let own = if status.stats.alternative_limits {
            self.saved.own.alternative
        } else {
            self.saved.own.normal
        };
        let key = if status.stats.alternative_limits {
            "alt_dl_limit"
        } else {
            "dl_limit"
        };
        status.speed.own_limit_bps = unlimited_at_zero(Some(own));
        status.speed.limit_bps =
            unlimited_at_zero(link.preferences.get(key).and_then(Value::as_u64));
        status.speed.ariatui_limit_bps = link.shared.as_ref().map(|shared| shared.engine);
        status.default_save_path = link
            .preferences
            .get("save_path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .into();
        status.queueing = link.flag("queueing");
        status.download_slots = link
            .preferences
            .get("max_active_downloads")
            .and_then(Value::as_u64)
            .and_then(|slots| u32::try_from(slots).ok())
            .filter(|_| status.queueing);
        status.categories = link
            .categories
            .iter()
            .map(|(name, category)| QbtCategory {
                name: name.clone(),
                save_path: category["savePath"].as_str().unwrap_or_default().into(),
            })
            .collect();
        status.tags = link.tags.clone();
        let mut torrents = link.torrents.values().cloned().collect::<Vec<_>>();
        torrents.sort_by(|a, b| b.added_at.cmp(&a.added_at).then(a.hash.cmp(&b.hash)));
        QbtView {
            status,
            torrents,
            share: link
                .shared
                .as_ref()
                .map(|shared| (shared.whole, shared.engine)),
            finished: self.finished.clone(),
        }
    }
}

fn read_torrent(hash: &str, raw: &Map<String, Value>) -> Torrent {
    let text = |key: &str| raw.get(key).and_then(Value::as_str).unwrap_or_default();
    let whole = |key: &str| raw.get(key).and_then(Value::as_i64).unwrap_or(0);
    let bytes = |key: &str| u64::try_from(whole(key)).unwrap_or(0);
    let count = |key: &str| u32::try_from(whole(key)).unwrap_or(0);
    let flag = |key: &str| raw.get(key).and_then(Value::as_bool).unwrap_or(false);
    let real = |key: &str, none: f64| raw.get(key).and_then(Value::as_f64).unwrap_or(none);
    let round = |value: f64| (value * 1000.0).round() / 1000.0;
    // How qBittorrent writes "never".
    let never = 8_640_000;
    let state = TorrentState::parse(text("state"));
    Torrent {
        hash: hash.into(),
        name: text("name").into(),
        state,
        forced: flag("force_start"),
        total_bytes: bytes("size"),
        completed_bytes: bytes("completed"),
        uploaded_bytes: bytes("uploaded"),
        ratio: round(real("ratio", 0.0)),
        // The last speed lingers for a while after a torrent finishes.
        download_speed_bps: if state.wants_download() {
            bytes("dlspeed")
        } else {
            0
        },
        upload_speed_bps: bytes("upspeed"),
        eta_seconds: Some(bytes("eta")).filter(|eta| *eta > 0 && *eta < never),
        seeds: count("num_seeds"),
        seeds_total: count("num_complete"),
        peers: count("num_leechs"),
        peers_total: count("num_incomplete"),
        availability: Some(round(real("availability", -1.0))).filter(|copies| *copies >= 0.0),
        category: text("category").into(),
        tags: text("tags")
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .map(str::to_string)
            .collect(),
        added_at: whole("added_on"),
        completed_at: Some(whole("completion_on")).filter(|at| *at > 0),
        save_path: text("save_path").into(),
        content_path: text("content_path").into(),
        tracker: meta::host(text("tracker")),
        position: Some(count("priority")).filter(|place| *place > 0),
        private: flag("private"),
        sequential: flag("seq_dl"),
        first_last: flag("f_l_piece_prio"),
        super_seeding: flag("super_seeding"),
        auto_managed: flag("auto_tmm"),
        download_limit_bps: Some(bytes("dl_limit")).filter(|bps| *bps > 0),
        upload_limit_bps: Some(bytes("up_limit")).filter(|bps| *bps > 0),
        ratio_limit: real("ratio_limit", -2.0),
        seeding_minutes_limit: raw
            .get("seeding_time_limit")
            .and_then(Value::as_i64)
            .unwrap_or(-2),
        inactive_minutes_limit: raw
            .get("inactive_seeding_time_limit")
            .and_then(Value::as_i64)
            .unwrap_or(-2),
    }
}

fn read_details(
    hash: &str,
    properties: &Value,
    files: &[Value],
    trackers: &[Value],
    pieces: &[u8],
    peers: &Value,
    seeds: &[Value],
) -> TorrentDetails {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let bytes = |value: &Value| value.as_u64().unwrap_or(0);
    let when = |value: &Value| value.as_i64().filter(|at| *at > 0);
    let count = |value: &Value| value.as_u64().and_then(|count| u32::try_from(count).ok());
    let mut peers = peers["peers"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(address, peer)| TorrentPeer {
            address: address.clone(),
            client: text(&peer["client"]),
            country: text(&peer["country_code"]).to_lowercase(),
            connection: text(&peer["connection"]),
            flags: text(&peer["flags"]),
            progress: peer["progress"].as_f64().unwrap_or(0.0),
            download_speed_bps: bytes(&peer["dl_speed"]),
            upload_speed_bps: bytes(&peer["up_speed"]),
            downloaded_bytes: bytes(&peer["downloaded"]),
            uploaded_bytes: bytes(&peer["uploaded"]),
        })
        .collect::<Vec<_>>();
    peers.sort_by(|a, b| {
        let speed = |peer: &TorrentPeer| peer.download_speed_bps + peer.upload_speed_bps;
        speed(b)
            .cmp(&speed(a))
            .then_with(|| a.address.cmp(&b.address))
    });
    peers.truncate(MAX_PEERS);
    TorrentDetails {
        hash: hash.into(),
        comment: text(&properties["comment"]),
        created_by: text(&properties["created_by"]),
        created_at: when(&properties["creation_date"]),
        piece_bytes: bytes(&properties["piece_size"]),
        pieces_have: bytes(&properties["pieces_have"]),
        pieces_total: bytes(&properties["pieces_num"]),
        active_seconds: bytes(&properties["time_elapsed"]),
        seeding_seconds: bytes(&properties["seeding_time"]),
        downloaded_bytes: bytes(&properties["total_downloaded"]),
        wasted_bytes: bytes(&properties["total_wasted"]),
        average_download_bps: bytes(&properties["dl_speed_avg"]),
        average_upload_bps: bytes(&properties["up_speed_avg"]),
        connections: count(&properties["nb_connections"]).unwrap_or(0),
        connections_limit: count(&properties["nb_connections_limit"]),
        reannounce_seconds: bytes(&properties["reannounce"]),
        last_seen_complete: when(&properties["last_seen"]),
        pieces: squeeze(pieces),
        files: files
            .iter()
            .enumerate()
            .map(|(place, file)| TorrentFile {
                index: count(&file["index"]).unwrap_or(place as u32),
                path: text(&file["name"]).replace('\\', "/"),
                bytes: bytes(&file["size"]),
                progress: file["progress"].as_f64().unwrap_or(0.0),
                priority: bytes(&file["priority"]) as u8,
                availability: file["availability"]
                    .as_f64()
                    .filter(|copies| *copies >= 0.0),
            })
            .collect(),
        trackers: trackers
            .iter()
            .map(|tracker| {
                let url = text(&tracker["url"]);
                let builtin = url.starts_with("** ");
                TorrentTracker {
                    host: if builtin {
                        url.trim_matches(['*', ' ', '[', ']']).to_string()
                    } else {
                        meta::host(&url)
                    },
                    status: match tracker["status"].as_i64() {
                        Some(0) => "disabled",
                        Some(1) => "waiting",
                        Some(2) => "working",
                        Some(3) => "updating",
                        _ => "failing",
                    }
                    .into(),
                    message: text(&tracker["msg"]),
                    tier: tracker["tier"].as_i64().unwrap_or(0),
                    builtin,
                    seeds: count(&tracker["num_seeds"]),
                    peers: count(&tracker["num_leeches"]),
                    downloads: count(&tracker["num_downloaded"]),
                    url,
                }
            })
            .collect(),
        peers,
        web_seeds: seeds.iter().map(|seed| text(&seed["url"])).collect(),
    }
}

/// See [`TorrentDetails::pieces`]. qBittorrent says 0 for missing, 1 for being
/// downloaded, and 2 for there.
fn squeeze(pieces: &[u8]) -> String {
    let buckets = pieces.len().min(PIECE_BUCKETS);
    (0..buckets)
        .map(|bucket| {
            let start = bucket * pieces.len() / buckets;
            let end = (bucket + 1) * pieces.len() / buckets;
            let part = &pieces[start..end];
            if part.contains(&1) {
                return '*';
            }
            let have = part.iter().filter(|piece| **piece == 2).count();
            char::from_digit((have * 8 / part.len()) as u32, 10).unwrap_or('0')
        })
        .collect()
}

/// Try a call under its current name, then the one from before 5.0.
async fn post_first(
    client: &Client,
    paths: [&str; 2],
    hashes: &str,
    extra: &[(&str, String)],
) -> Fallible<()> {
    let mut form = vec![("hashes", hashes.to_string())];
    form.extend(extra.iter().cloned());
    match client.post(paths[0], &form).await {
        Err(Failure::Refused(StatusCode::NOT_FOUND, _)) => client.post(paths[1], &form).await,
        other => other,
    }
    .map(|_| ())
}

fn priority_form(files: &[u32], priority: u8) -> Vec<(&'static str, String)> {
    let ids = files.iter().map(u32::to_string).collect::<Vec<_>>();
    vec![("id", ids.join("|")), ("priority", priority.to_string())]
}

async fn choose_files(client: &Client, hash: &str, priorities: &[u8]) -> Result<(), ApiError> {
    for priority in [0, 6, 7] {
        let files = priorities
            .iter()
            .enumerate()
            .filter(|(_, chosen)| **chosen == priority)
            .map(|(index, _)| index as u32)
            .collect::<Vec<_>>();
        if files.is_empty() {
            continue;
        }
        let mut form = vec![("hash", hash.to_string())];
        form.extend(priority_form(&files, priority));
        client.post("torrents/filePrio", &form).await?;
    }
    Ok(())
}

/// The usable entries of a typed list.
fn lines(items: &[String]) -> Vec<&str> {
    items
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .collect()
}

fn clean(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// Every torrent file is a bencoded dictionary with an `info` key.
fn looks_like_torrent(bytes: Option<&[u8]>) -> bool {
    bytes.is_some_and(|bytes| {
        bytes.first() == Some(&b'd') && bytes.windows(6).any(|window| window == b"4:info")
    })
}

/// Whether an address is this machine's own.
fn is_local(url: &str) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    match url.host_str() {
        Some("localhost") => true,
        Some(host) => host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

/// Turns what someone typed into an address; empty stays empty.
fn normalize(input: &str) -> Result<String, ApiError> {
    let input = input.trim().trim_end_matches('/');
    if input.is_empty() {
        return Ok(String::new());
    }
    let full = if input.contains("://") {
        input.to_string()
    } else {
        format!("http://{input}")
    };
    let url = Url::parse(&full)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some())
        .ok_or_else(|| ApiError::invalid("type an address like 192.168.1.5:8080"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(ApiError::invalid(
            "put the name and password in their own fields",
        ));
    }
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link() -> Link {
        Link {
            client: Arc::new(Client::new("http://127.0.0.1:1", QbtLogin::default())),
            version: "5".into(),
            rid: 0,
            raw: HashMap::new(),
            torrents: BTreeMap::new(),
            server: Map::new(),
            categories: BTreeMap::new(),
            tags: Vec::new(),
            preferences: Map::new(),
            preferences_at: None,
            speed: 0.0,
            shared: None,
        }
    }

    #[test]
    fn partial_updates_build_on_what_is_known() {
        let mut link = link();
        link.merge(json!({
            "rid": 4, "full_update": true,
            "torrents": { "aa": { "name": "One", "state": "downloading", "size": 100, "completed": 10, "tags": "a, b" } },
            "categories": { "tv": { "name": "tv", "savePath": "/tv" } },
            "tags": ["b", "a"], "server_state": { "dl_info_speed": 5, "queueing": true },
        }));
        link.merge(json!({
            "rid": 5, "torrents": { "aa": { "completed": 100, "state": "stalledUP" } },
            "server_state": { "dl_info_speed": 0 }, "tags_removed": ["b"],
        }));
        let torrent = &link.torrents["aa"];
        assert_eq!((link.rid, torrent.name.as_str()), (5, "One"));
        assert_eq!(torrent.state, TorrentState::Idle);
        assert!(torrent.is_complete());
        assert_eq!(torrent.tags, ["a", "b"]);
        assert_eq!(link.tags, ["a"]);
        assert!(link.flag("queueing"));
        link.merge(json!({ "rid": 6, "torrents_removed": ["aa"], "categories_removed": ["tv"] }));
        assert!(link.torrents.is_empty() && link.categories.is_empty());
    }

    #[test]
    fn a_tracker_key_never_reaches_the_list() {
        let raw = json!({ "tracker": "https://tracker.example/announce/secret" });
        let torrent = read_torrent("aa", raw.as_object().unwrap());
        assert_eq!(torrent.tracker, "tracker.example");
    }

    #[test]
    fn limits_set_by_someone_else_become_its_own() {
        let dir = std::env::temp_dir().join(format!("ariatui-qbt-{}", std::process::id()));
        let qbt = Qbt::new(&dir.join("qbittorrent.json"));
        let mut state = State {
            link: Some(link()),
            saved: Saved::default(),
            error: None,
            found: Vec::new(),
            finished: Vec::new(),
        };
        let see = |state: &mut State, normal: u64, alternative: u64| {
            let preferences = &mut state.link.as_mut().unwrap().preferences;
            preferences.insert("dl_limit".into(), json!(normal));
            preferences.insert("alt_dl_limit".into(), json!(alternative));
            qbt.notice_own_limits(state);
            (state.saved.own.normal, state.saved.own.alternative)
        };
        assert_eq!(see(&mut state, 1000, 0), (1000, 0));
        // Ours: not a choice anyone made.
        state.saved.applied.push(Limits {
            normal: 500,
            alternative: 500,
        });
        assert_eq!(see(&mut state, 500, 500), (1000, 0));
        // Changed in qBittorrent, while the other limit is still ours.
        assert_eq!(see(&mut state, 700, 500), (700, 0));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pieces_are_squeezed() {
        assert_eq!(squeeze(&[2, 0, 1]), "80*");
        let many = [vec![2; 800], vec![0; 800]].concat();
        let map = squeeze(&many);
        assert_eq!(map.len(), PIECE_BUCKETS);
        assert!(map.starts_with('8') && map.ends_with('0'));
        assert_eq!(squeeze(&[]), "");
    }

    #[test]
    fn addresses_are_understood() {
        assert_eq!(normalize("nas:8080/").unwrap(), "http://nas:8080");
        assert_eq!(normalize("").unwrap(), "");
        assert!(normalize("ftp://nas").is_err());
        assert!(normalize("http://me:pw@nas").is_err());
        assert!(is_local("http://127.0.0.1:8080") && is_local("http://[::1]:1"));
        assert!(!is_local("http://nas:8080"));
    }

    #[test]
    fn a_share_only_counts_for_the_limit_it_was_made_for() {
        let view = QbtView {
            share: Some((100, 40)),
            ..Default::default()
        };
        assert_eq!(view.engine_limit(Some(100)), Some(40));
        assert_eq!(view.engine_limit(Some(50)), Some(50));
        assert_eq!(view.engine_limit(None), None);
    }
}
