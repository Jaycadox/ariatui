//! Enough of the qBittorrent Web API for Sonarr, Radarr, and friends to
//! hand torrents to AriaTUI. Access is governed by the same gate as the web
//! UI; the login endpoint accepts anything because the gate already decided.
//!
//! When AriaTUI hands its torrents to a real qBittorrent, these clients talk to
//! that one instead, so they see every torrent as it really is.

use axum::{
    Form, Json, Router,
    body::Body,
    extract::{Multipart, State},
    http::{Method, Request, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::WebState;
use crate::{
    api::{AddDownload, DownloadStatus, Request as Ask, Snapshot, TorrentDownloadSnapshot},
    routing::expand_home,
};

/// Several torrent files in one request.
pub const MAX_UPLOAD: usize = 64 << 20;

pub fn routes() -> Router<WebState> {
    Router::new()
        .route("/api/v2/auth/login", post(login))
        .route("/api/v2/auth/logout", post(ok))
        .route("/api/v2/app/version", get(|| async { "v4.6.7" }))
        .route("/api/v2/app/webapiVersion", get(|| async { "2.8.3" }))
        .route("/api/v2/app/preferences", get(preferences))
        .route("/api/v2/app/defaultSavePath", get(default_save_path))
        .route("/api/v2/transfer/info", get(transfer_info))
        .route("/api/v2/sync/maindata", get(maindata))
        .route("/api/v2/torrents/categories", get(categories))
        .route("/api/v2/torrents/createCategory", post(create_category))
        .route("/api/v2/torrents/editCategory", post(create_category))
        .route("/api/v2/torrents/removeCategories", post(remove_categories))
        .route(
            "/api/v2/torrents/tags",
            get(|| async { Json(Vec::<String>::new()) }),
        )
        .route("/api/v2/torrents/createTags", post(ok))
        .route("/api/v2/torrents/deleteTags", post(ok))
        .route("/api/v2/torrents/info", get(info).post(info))
        .route("/api/v2/torrents/add", post(add))
        .route("/api/v2/torrents/delete", post(delete))
        .route("/api/v2/torrents/pause", post(pause))
        .route("/api/v2/torrents/stop", post(pause))
        .route("/api/v2/torrents/resume", post(resume))
        .route("/api/v2/torrents/start", post(resume))
        .route(
            "/api/v2/torrents/toggleSequentialDownload",
            post(toggle_sequential),
        )
}

/// Paths a client may use on the real qBittorrent. Its settings stay out of
/// reach except for reading what clients need to know.
fn passes(method: &Method, path: &str) -> bool {
    let read_only = [
        "app/version",
        "app/webapiVersion",
        "app/preferences",
        "app/defaultSavePath",
    ];
    path.starts_with("torrents/")
        || (method == Method::GET
            && (read_only.contains(&path) || path.starts_with("sync/") || path == "transfer/info"))
}

pub async fn pass_through(
    State(web): State<WebState>,
    request: Request<Body>,
    next: Next,
) -> Response {
    let method = request.method().clone();
    let Some(path) = request
        .uri()
        .path_and_query()
        .and_then(|path| path.as_str().strip_prefix("/api/v2/"))
        .map(str::to_string)
    else {
        return next.run(request).await;
    };
    let bare = path.split('?').next().unwrap_or_default();
    if !passes(&method, bare) || !web.handle.qbt().takes(None).await {
        return next.run(request).await;
    }
    let content_type = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let body = match axum::body::to_bytes(request.into_body(), MAX_UPLOAD).await {
        Ok(body) => body.to_vec(),
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };
    let sent = web
        .handle
        .qbt()
        .forward(method, &path, content_type.as_deref(), body)
        .await;
    match sent {
        Ok((status, kind, body)) => (status, [(header::CONTENT_TYPE, kind)], body).into_response(),
        Err(error) => (StatusCode::SERVICE_UNAVAILABLE, error.message).into_response(),
    }
}

async fn ok() -> &'static str {
    "Ok."
}

async fn login() -> Response {
    (
        [(
            header::SET_COOKIE,
            "SID=ariatui; Path=/; HttpOnly; SameSite=Lax",
        )],
        "Ok.",
    )
        .into_response()
}

fn save_path(web: &WebState) -> String {
    expand_home(&web.handle.snapshot().routing.default_download_dir)
        .display()
        .to_string()
}

async fn preferences(State(web): State<WebState>) -> Json<Value> {
    Json(json!({
        "save_path": save_path(&web),
        "temp_path_enabled": false,
        "auto_tmm_enabled": false,
        "create_subfolder_enabled": false,
        "start_paused_enabled": false,
        "preallocate_all": false,
        "incomplete_files_ext": false,
    }))
}

async fn default_save_path(State(web): State<WebState>) -> String {
    save_path(&web)
}

async fn transfer_info(State(web): State<WebState>) -> Json<Value> {
    let snapshot = web.handle.snapshot();
    Json(json!({
        "dl_info_speed": snapshot.global.download_speed_bps,
        "dl_info_data": 0,
        "up_info_speed": snapshot.global.upload_speed_bps,
        "up_info_data": 0,
        "dl_rate_limit": snapshot.scheduler.effective_limit_bps.unwrap_or(0),
        "up_rate_limit": 0,
        "dht_nodes": 0,
        "connection_status": "connected",
    }))
}

async fn maindata(State(web): State<WebState>) -> Json<Value> {
    let snapshot = web.handle.snapshot();
    let torrents = snapshot
        .torrents
        .downloads
        .iter()
        .map(|torrent| (torrent.info_hash.clone(), torrent_json(torrent)))
        .collect::<serde_json::Map<_, _>>();
    Json(json!({
        "rid": 1,
        "full_update": true,
        "torrents": torrents,
        "categories": categories_json(&web),
        "tags": [],
        "server_state": {
            "dl_info_speed": snapshot.global.download_speed_bps,
            "up_info_speed": snapshot.global.upload_speed_bps,
            "connection_status": "connected",
            "free_space_on_disk": -1,
        },
    }))
}

fn categories_json(web: &WebState) -> Value {
    let default = save_path(web);
    let mut categories = web.categories.lock().expect("categories poisoned").clone();
    for name in ["sonarr", "radarr", "prowlarr", "tv", "movies"] {
        categories
            .entry(name.into())
            .or_insert_with(|| default.clone());
    }
    categories
        .into_iter()
        .map(|(name, path)| (name.clone(), json!({ "name": name, "savePath": path })))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

async fn categories(State(web): State<WebState>) -> Json<Value> {
    Json(categories_json(&web))
}

#[derive(Debug, Deserialize)]
struct CategoryForm {
    #[serde(default)]
    category: String,
    #[serde(default, rename = "savePath")]
    save_path: String,
    #[serde(default)]
    categories: String,
}

async fn create_category(
    State(web): State<WebState>,
    Form(form): Form<CategoryForm>,
) -> &'static str {
    let path = match form.save_path.trim() {
        "" => save_path(&web),
        path => expand_home(path).display().to_string(),
    };
    web.categories
        .lock()
        .expect("categories poisoned")
        .insert(form.category.trim().to_string(), path);
    "Ok."
}

async fn remove_categories(
    State(web): State<WebState>,
    Form(form): Form<CategoryForm>,
) -> &'static str {
    let mut categories = web.categories.lock().expect("categories poisoned");
    for name in form
        .categories
        .split(['\n', '|'])
        .chain([form.category.as_str()])
    {
        categories.remove(name.trim());
    }
    "Ok."
}

async fn info(State(web): State<WebState>) -> Json<Vec<Value>> {
    Json(
        web.handle
            .snapshot()
            .torrents
            .downloads
            .iter()
            .map(torrent_json)
            .collect(),
    )
}

/// Fields of a `torrents/add` upload.
#[derive(Default)]
struct AddForm {
    urls: Vec<String>,
    files: Vec<Vec<u8>>,
    save_path: Option<String>,
    category: Option<String>,
    sequential: Option<bool>,
    paused: bool,
}

async fn read_add_form(mut multipart: Multipart) -> Result<AddForm, String> {
    let mut form = AddForm::default();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| error.to_string())?
    {
        let name = field.name().unwrap_or_default().to_string();
        if name == "torrents" {
            form.files.push(
                field
                    .bytes()
                    .await
                    .map_err(|error| error.to_string())?
                    .to_vec(),
            );
            continue;
        }
        let value = field.text().await.map_err(|error| error.to_string())?;
        let value = value.trim();
        match name.as_str() {
            "urls" => form.urls.extend(
                value
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_string),
            ),
            "savepath" if !value.is_empty() => form.save_path = Some(value.into()),
            "category" if !value.is_empty() => form.category = Some(value.into()),
            "sequentialDownload" => form.sequential = Some(truthy(value)),
            "paused" | "stopped" => form.paused = truthy(value),
            _ => {}
        }
    }
    Ok(form)
}

async fn add(State(web): State<WebState>, multipart: Multipart) -> Response {
    let form = match read_add_form(multipart).await {
        Ok(form) => form,
        Err(error) => return (StatusCode::BAD_REQUEST, error).into_response(),
    };
    let directory = form.save_path.or_else(|| {
        let category = form.category.as_deref()?;
        web.categories
            .lock()
            .expect("categories poisoned")
            .get(category)
            .cloned()
    });
    for url in form.urls {
        let request = Ask::AddDownload(AddDownload {
            url,
            directory: directory.clone(),
            paused: form.paused,
            ..Default::default()
        });
        if let Err(error) = web.handle.request(request).await {
            return (StatusCode::BAD_REQUEST, error.message).into_response();
        }
    }
    for bytes in form.files {
        if let Err(error) = web
            .handle
            .add_torrent_file(bytes, directory.clone(), form.sequential)
            .await
        {
            return (StatusCode::BAD_REQUEST, error.message).into_response();
        }
    }
    "Ok.".into_response()
}

#[derive(Debug, Deserialize)]
struct HashForm {
    hashes: String,
    #[serde(default, rename = "deleteFiles")]
    delete_files: String,
}

fn selected(snapshot: &Snapshot, hashes: &str) -> Vec<TorrentDownloadSnapshot> {
    let wanted = hashes.split('|').map(str::trim).collect::<Vec<_>>();
    snapshot
        .torrents
        .downloads
        .iter()
        .filter(|torrent| {
            hashes == "all"
                || wanted
                    .iter()
                    .any(|hash| hash.eq_ignore_ascii_case(&torrent.info_hash))
        })
        .cloned()
        .collect()
}

async fn for_each(web: &WebState, hashes: &str, request: impl Fn(String) -> Ask) -> &'static str {
    for torrent in selected(&web.handle.snapshot(), hashes) {
        // qBittorrent answers "Ok." even when a torrent is already gone.
        let _ = web.handle.request(request(torrent.gid)).await;
    }
    "Ok."
}

async fn delete(State(web): State<WebState>, Form(form): Form<HashForm>) -> &'static str {
    let delete_files = truthy(&form.delete_files);
    for_each(&web, &form.hashes, |gid| Ask::Cancel { gid, delete_files }).await
}

async fn pause(State(web): State<WebState>, Form(form): Form<HashForm>) -> &'static str {
    for_each(&web, &form.hashes, |gid| Ask::Pause { gid, force: true }).await
}

async fn resume(State(web): State<WebState>, Form(form): Form<HashForm>) -> &'static str {
    for_each(&web, &form.hashes, |gid| Ask::Resume { gid }).await
}

async fn toggle_sequential(
    State(web): State<WebState>,
    Form(form): Form<HashForm>,
) -> &'static str {
    for torrent in selected(&web.handle.snapshot(), &form.hashes) {
        web.handle
            .set_sequential(torrent.info_hash, !torrent.sequential_download)
            .await;
    }
    "Ok."
}

fn truthy(value: &str) -> bool {
    matches!(value.trim(), "true" | "1" | "on" | "yes")
}

fn torrent_json(torrent: &TorrentDownloadSnapshot) -> Value {
    let progress = if torrent.total_bytes > 0 {
        torrent.completed_bytes as f64 / torrent.total_bytes as f64
    } else {
        0.0
    };
    let eta = (torrent.download_speed_bps > 0)
        .then(|| {
            torrent.total_bytes.saturating_sub(torrent.completed_bytes) / torrent.download_speed_bps
        })
        .map_or(8_640_000, |eta| eta as i64);
    json!({
        "hash": torrent.info_hash,
        "name": torrent.name,
        "state": state(torrent.status),
        "progress": progress,
        "size": torrent.total_bytes,
        "total_size": torrent.total_bytes,
        "completed": torrent.completed_bytes,
        "downloaded": torrent.completed_bytes,
        "amount_left": torrent.total_bytes.saturating_sub(torrent.completed_bytes),
        "uploaded": 0,
        "dlspeed": torrent.download_speed_bps,
        "upspeed": torrent.upload_speed_bps,
        "num_seeds": torrent.live_peers,
        "num_leechs": 0,
        "save_path": torrent.output_folder,
        "content_path": torrent.output_folder,
        "category": "",
        "tags": "",
        "seq_dl": torrent.sequential_download,
        "eta": eta,
        "ratio": 0.0,
        "added_on": 0,
        "completion_on": if torrent.status == DownloadStatus::Complete { 1 } else { 0 },
    })
}

fn state(status: DownloadStatus) -> &'static str {
    match status {
        DownloadStatus::Active => "downloading",
        DownloadStatus::Waiting => "queuedDL",
        DownloadStatus::Paused => "pausedDL",
        DownloadStatus::Complete => "uploading",
        DownloadStatus::Error => "error",
        DownloadStatus::Removed => "missingFiles",
        DownloadStatus::Unknown => "unknown",
    }
}
