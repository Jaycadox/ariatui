use std::{collections::HashMap, fmt::Write as _, path::PathBuf};

use axum::{
    Form, Json, Router,
    extract::Multipart,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use axum_extra::extract::{
    CookieJar,
    cookie::{Cookie, SameSite},
};
use chrono::Local;
use color_eyre::eyre::Result;
use serde::{Deserialize, Serialize};
use time::Duration as CookieDuration;
use url::form_urlencoded;

use crate::{
    daemon::{
        ApiPayload, ApiRequest, DownloadStatus, ResolvedHttpUrl, SharedDaemonState, Snapshot,
    },
    download_uri::{DownloadUriKind, classify_download_uri, magnet_display_name},
    schedule,
    state::{parse_queue_batch_token, validate_queue_batch},
    web::{
        AUTH_COOKIE_NAME, PAIR_COOKIE_NAME, PAIRING_TTL_SECS, PairingStatus, create_or_get_pairing,
        pairing_status, revoke_session, session_is_valid, token_expires_in_secs, ui,
    },
};

pub fn router(state: SharedDaemonState) -> Router {
    Router::new()
        .route("/", get(root))
        .route("/login", get(login_page))
        .route("/login/status", get(login_status))
        .route("/logout", post(logout))
        .route(
            "/extension/add",
            get(extension_add_page).post(extension_add_submit),
        )
        .route("/api/pairings", post(api_create_pairing))
        .route("/api/pairings/{request_id}", get(api_pairing_status))
        .route("/api/session", get(api_session).delete(api_delete_session))
        .route("/api/downloads", post(api_add_download))
        .route("/api/downloads/{gid}/batch", post(api_set_download_batch))
        .route("/api/v2/auth/login", post(qbt_login))
        .route("/api/v2/auth/logout", post(qbt_logout))
        .route("/api/v2/app/version", get(qbt_app_version))
        .route("/api/v2/app/webapiVersion", get(qbt_webapi_version))
        .route("/api/v2/app/preferences", get(qbt_preferences))
        .route("/api/v2/app/defaultSavePath", get(qbt_default_save_path))
        .route("/api/v2/transfer/info", get(qbt_transfer_info))
        .route("/api/v2/sync/maindata", get(qbt_sync_maindata))
        .route("/api/v2/torrents/categories", get(qbt_torrent_categories))
        .route("/api/v2/torrents/createCategory", post(qbt_create_category))
        .route("/api/v2/torrents/editCategory", post(qbt_create_category))
        .route(
            "/api/v2/torrents/removeCategories",
            post(qbt_remove_categories),
        )
        .route("/api/v2/torrents/tags", get(qbt_torrent_tags))
        .route("/api/v2/torrents/createTags", post(qbt_ok))
        .route("/api/v2/torrents/deleteTags", post(qbt_ok))
        .route(
            "/api/v2/torrents/info",
            get(qbt_torrents_info).post(qbt_torrents_info),
        )
        .route("/api/v2/torrents/add", post(qbt_torrents_add))
        .route("/api/v2/torrents/delete", post(qbt_torrents_delete))
        .route("/api/v2/torrents/pause", post(qbt_torrents_pause))
        .route("/api/v2/torrents/resume", post(qbt_torrents_resume))
        .route(
            "/api/v2/torrents/toggleSequentialDownload",
            post(qbt_toggle_sequential_download),
        )
        .merge(ui::router())
        .with_state(state)
}

#[derive(Debug, Deserialize)]
struct ApiAddDownloadBody {
    url: String,
    filename: Option<String>,
    #[serde(default)]
    batch: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct ApiBatchBody {
    batch: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct LoginQuery {
    next: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ExtensionAddQuery {
    url: Option<String>,
    batch: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ExtensionAddFormData {
    url: String,
    filename_choice: String,
    custom_filename: Option<String>,
    #[serde(default)]
    batch: Option<String>,
}

#[derive(Debug, Serialize)]
struct LoginStatusBody {
    status: &'static str,
}

#[derive(Debug, Serialize)]
struct ApiErrorBody {
    error: String,
}

#[derive(Debug)]
pub(super) struct ApiErrorResponse {
    pub(super) status: StatusCode,
    pub(super) message: String,
}

impl ApiErrorResponse {
    pub(super) fn unauthorized(message: &str) -> Self {
        Self {
            status: StatusCode::UNAUTHORIZED,
            message: message.to_string(),
        }
    }

    pub(super) fn bad_request(message: &str) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.to_string(),
        }
    }

    fn internal(message: &str) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.to_string(),
        }
    }
}

impl IntoResponse for ApiErrorResponse {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ApiErrorBody {
                error: self.message,
            }),
        )
            .into_response()
    }
}

#[derive(Debug, Serialize)]
struct ApiCreatePairingBody {
    request_id: String,
    pin: String,
    expires_in_secs: u64,
}

#[derive(Debug, Serialize)]
struct ApiPairingPendingBody {
    status: &'static str,
}

#[derive(Debug, Serialize)]
struct ApiPairingApprovedBody {
    status: &'static str,
    auth_token: String,
    expires_in_secs: u64,
}

#[derive(Debug, Serialize)]
struct ApiAddDownloadQueuedResponse {
    status: &'static str,
    queued: bool,
    display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    final_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    batch: Option<u32>,
}

#[derive(Debug, Serialize)]
struct ApiAddDownloadPromptResponse {
    status: &'static str,
    url: String,
    url_filename: String,
    remote_label: &'static str,
    remote_filename: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    final_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    batch: Option<u32>,
}

async fn root(
    State(state): State<SharedDaemonState>,
    jar: CookieJar,
    Query(query): Query<LoginQuery>,
) -> Response {
    if authenticated(&state, &jar).await.unwrap_or(false) {
        Redirect::to(&root_next_path(query.next.as_deref())).into_response()
    } else {
        Redirect::to(&login_path(query.next.as_deref())).into_response()
    }
}

async fn login_page(
    State(state): State<SharedDaemonState>,
    jar: CookieJar,
    Query(query): Query<LoginQuery>,
) -> Response {
    let next = login_success_path(query.next.as_deref());
    if authenticated(&state, &jar).await.unwrap_or(false) {
        return Redirect::to(&next).into_response();
    }
    match create_or_get_pairing(
        state.as_ref(),
        jar.get(PAIR_COOKIE_NAME).map(|cookie| cookie.value()),
    )
    .await
    {
        Ok((request_id, pin)) => {
            let cookie = Cookie::build((PAIR_COOKIE_NAME, request_id))
                .path("/")
                .http_only(true)
                .same_site(SameSite::Strict)
                .max_age(CookieDuration::minutes(5))
                .build();
            (jar.add(cookie), Html(render_login(&pin, &next))).into_response()
        }
        Err(error) => Html(render_public_shell(
            "Login",
            &format!("<p class=\"error\">{}</p>", esc(&error.to_string())),
            Some(&next),
        ))
        .into_response(),
    }
}

async fn login_status(State(state): State<SharedDaemonState>, jar: CookieJar) -> Response {
    let Some(pair_cookie) = jar.get(PAIR_COOKIE_NAME) else {
        return Json(LoginStatusBody { status: "expired" }).into_response();
    };
    match pairing_status(state.as_ref(), pair_cookie.value()).await {
        Ok(PairingStatus::Pending) => Json(LoginStatusBody { status: "pending" }).into_response(),
        Ok(PairingStatus::Expired) => Json(LoginStatusBody { status: "expired" }).into_response(),
        Ok(PairingStatus::Approved { auth_token }) => {
            let persisted = state.app.state.read().await.clone();
            let auth_cookie = Cookie::build((AUTH_COOKIE_NAME, auth_token))
                .path("/")
                .http_only(true)
                .same_site(SameSite::Strict)
                .max_age(CookieDuration::days(persisted.web_ui_cookie_days as i64))
                .build();
            let pair_cookie = Cookie::build((PAIR_COOKIE_NAME, ""))
                .path("/")
                .http_only(true)
                .same_site(SameSite::Strict)
                .max_age(CookieDuration::seconds(0))
                .build();
            (
                jar.add(auth_cookie).remove(pair_cookie),
                Json(LoginStatusBody { status: "approved" }),
            )
                .into_response()
        }
        Err(error) => Html(render_public_shell(
            "Login",
            &format!("<p class=\"error\">{}</p>", esc(&error.to_string())),
            Some("/current"),
        ))
        .into_response(),
    }
}

async fn api_create_pairing(State(state): State<SharedDaemonState>) -> Response {
    match create_or_get_pairing(state.as_ref(), None).await {
        Ok((request_id, pin)) => Json(ApiCreatePairingBody {
            request_id,
            pin,
            expires_in_secs: PAIRING_TTL_SECS,
        })
        .into_response(),
        Err(error) => ApiErrorResponse::internal(&error.to_string()).into_response(),
    }
}

async fn api_pairing_status(
    State(state): State<SharedDaemonState>,
    Path(request_id): Path<String>,
) -> Response {
    match pairing_status(state.as_ref(), &request_id).await {
        Ok(PairingStatus::Pending) => {
            Json(ApiPairingPendingBody { status: "pending" }).into_response()
        }
        Ok(PairingStatus::Expired) => {
            Json(ApiPairingPendingBody { status: "expired" }).into_response()
        }
        Ok(PairingStatus::Approved { auth_token }) => Json(ApiPairingApprovedBody {
            status: "approved",
            expires_in_secs: token_expires_in_secs(&auth_token).unwrap_or_default(),
            auth_token,
        })
        .into_response(),
        Err(error) => ApiErrorResponse::internal(&error.to_string()).into_response(),
    }
}

async fn api_session(
    State(state): State<SharedDaemonState>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Response {
    match authenticated_api_token(&state, &headers, &jar).await {
        Some(_) => StatusCode::NO_CONTENT.into_response(),
        None => ApiErrorResponse::unauthorized("authentication required").into_response(),
    }
}

async fn api_delete_session(
    State(state): State<SharedDaemonState>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Response {
    match authenticated_api_token(&state, &headers, &jar).await {
        Some(token) => {
            revoke_session(state.as_ref(), &token).await;
            StatusCode::NO_CONTENT.into_response()
        }
        None => ApiErrorResponse::unauthorized("authentication required").into_response(),
    }
}

#[derive(Debug, Deserialize)]
struct QbtHashForm {
    hashes: String,
    #[serde(default, rename = "deleteFiles")]
    delete_files: Option<bool>,
}

#[derive(Debug, Deserialize)]
struct QbtCategoryForm {
    category: String,
    #[serde(default, rename = "savePath")]
    save_path: Option<String>,
    #[serde(default)]
    categories: Option<String>,
}

async fn qbt_login(jar: CookieJar) -> impl IntoResponse {
    let cookie = Cookie::build(("SID", "ariatui-qbt"))
        .path("/")
        .same_site(SameSite::Lax)
        .http_only(true)
        .build();
    (jar.add(cookie), "Ok.")
}

async fn qbt_logout(jar: CookieJar) -> impl IntoResponse {
    let cookie = Cookie::build(("SID", "")).path("/").build();
    (jar.remove(cookie), "Ok.")
}

async fn qbt_app_version() -> &'static str {
    "v4.6.7"
}

async fn qbt_webapi_version() -> &'static str {
    "2.8.3"
}

async fn qbt_preferences(State(state): State<SharedDaemonState>) -> impl IntoResponse {
    let app_state = state.app.state.read().await;
    Json(serde_json::json!({
        "save_path": expand_tilde_web(&app_state.default_download_dir).display().to_string(),
        "temp_path_enabled": false,
        "auto_tmm_enabled": false,
        "create_subfolder_enabled": false,
        "start_paused_enabled": false,
        "preallocate_all": false,
        "incomplete_files_ext": false,
    }))
}

async fn qbt_default_save_path(State(state): State<SharedDaemonState>) -> String {
    let app_state = state.app.state.read().await;
    expand_tilde_web(&app_state.default_download_dir)
        .display()
        .to_string()
}

async fn qbt_transfer_info(State(state): State<SharedDaemonState>) -> impl IntoResponse {
    let snapshot = state.snapshot().await;
    Json(serde_json::json!({
        "dl_info_speed": snapshot.global.download_speed_bps,
        "dl_info_data": 0,
        "up_info_speed": snapshot.global.upload_speed_bps,
        "up_info_data": 0,
        "dl_rate_limit": snapshot.scheduler.effective_limit_bps.unwrap_or(0),
        "up_rate_limit": 0,
        "dht_nodes": 0,
        "connection_status": "connected",
        "queueing": false,
        "use_alt_speed_limits": false,
        "refresh_interval": 1500,
    }))
}

async fn qbt_sync_maindata(
    State(state): State<SharedDaemonState>,
    Query(_query): Query<HashMap<String, String>>,
) -> impl IntoResponse {
    let snapshot = state.snapshot().await;
    Json(serde_json::json!({
        "rid": 1,
        "full_update": true,
        "torrents": qbt_torrent_map(&snapshot),
        "torrents_removed": [],
        "categories": {},
        "categories_removed": [],
        "tags": [],
        "tags_removed": [],
        "server_state": {
            "dl_info_speed": snapshot.global.download_speed_bps,
            "up_info_speed": snapshot.global.upload_speed_bps,
            "connection_status": "connected",
            "queueing": false,
            "refresh_interval": 1500,
            "free_space_on_disk": -1,
        }
    }))
}

async fn qbt_torrent_categories(State(state): State<SharedDaemonState>) -> impl IntoResponse {
    let app_state = state.app.state.read().await;
    let save_path = expand_tilde_web(&app_state.default_download_dir)
        .display()
        .to_string();
    drop(app_state);
    let mut categories = state.qbt_categories.lock().await.clone();
    for name in ["sonarr", "radarr", "prowlarr", "tv", "movies"] {
        categories
            .entry(name.into())
            .or_insert_with(|| save_path.clone());
    }
    Json(qbt_categories_json(&categories))
}

async fn qbt_create_category(
    State(state): State<SharedDaemonState>,
    Form(form): Form<QbtCategoryForm>,
) -> impl IntoResponse {
    let mut categories = state.qbt_categories.lock().await;
    let save_path = form
        .save_path
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| {
            state
                .snapshot
                .blocking_read()
                .routing
                .default_download_dir
                .clone()
        });
    categories.insert(
        form.category.trim().to_string(),
        expand_tilde_web(&save_path).display().to_string(),
    );
    "Ok."
}

async fn qbt_remove_categories(
    State(state): State<SharedDaemonState>,
    Form(form): Form<QbtCategoryForm>,
) -> impl IntoResponse {
    let mut categories = state.qbt_categories.lock().await;
    if let Some(values) = form.categories.as_deref() {
        for category in values.split('\n').flat_map(|value| value.split('|')) {
            categories.remove(category.trim());
        }
    } else {
        categories.remove(form.category.trim());
    }
    "Ok."
}

async fn qbt_torrent_tags() -> impl IntoResponse {
    Json(Vec::<String>::new())
}

async fn qbt_ok() -> impl IntoResponse {
    "Ok."
}

async fn qbt_torrents_info(State(state): State<SharedDaemonState>) -> impl IntoResponse {
    Json(qbt_torrent_list(&state.snapshot().await))
}

async fn qbt_torrents_add(
    State(state): State<SharedDaemonState>,
    mut multipart: Multipart,
) -> Response {
    let mut urls = Vec::new();
    let mut files = Vec::new();
    let mut savepath = None;
    let mut sequential = true;

    while let Ok(Some(field)) = multipart.next_field().await {
        let name = field.name().unwrap_or_default().to_string();
        match name.as_str() {
            "urls" => {
                if let Ok(value) = field.text().await {
                    urls.extend(
                        value
                            .lines()
                            .map(str::trim)
                            .filter(|v| !v.is_empty())
                            .map(str::to_string),
                    );
                }
            }
            "torrents" => {
                if let Ok(bytes) = field.bytes().await {
                    files.push(bytes.to_vec());
                }
            }
            "savepath" => {
                if let Ok(value) = field.text().await
                    && !value.trim().is_empty()
                {
                    savepath = Some(PathBuf::from(value.trim()));
                }
            }
            "sequentialDownload" => {
                if let Ok(value) = field.text().await {
                    sequential = parse_qbt_bool(&value);
                }
            }
            _ => {}
        }
    }

    let app_state = state.app.state.read().await.clone();
    let limit = schedule::resolve(Local::now(), &app_state)
        .map(|resolved| resolved.effective_limit_bps)
        .unwrap_or(None);
    let output = savepath.unwrap_or_else(|| expand_tilde_web(&app_state.default_download_dir));

    for url in urls {
        if let Err(error) = state
            .torrent_engine
            .add_url(&url, output.clone(), limit, sequential)
            .await
        {
            return (StatusCode::BAD_REQUEST, error.to_string()).into_response();
        }
    }
    for file in files {
        if let Err(error) = state
            .torrent_engine
            .add_bytes(file, output.clone(), limit, sequential)
            .await
        {
            return (StatusCode::BAD_REQUEST, error.to_string()).into_response();
        }
    }
    let _ = state.perform_refresh().await;
    "Ok.".into_response()
}

async fn qbt_torrents_delete(
    State(state): State<SharedDaemonState>,
    Form(form): Form<QbtHashForm>,
) -> impl IntoResponse {
    let snapshot = state.snapshot().await;
    for item in qbt_select_torrents(&snapshot, &form.hashes) {
        let _ = state
            .execute(ApiRequest::Cancel {
                gid: item.gid,
                delete_files: form.delete_files.unwrap_or(false),
            })
            .await;
    }
    "Ok."
}

async fn qbt_torrents_pause(
    State(state): State<SharedDaemonState>,
    Form(form): Form<QbtHashForm>,
) -> impl IntoResponse {
    let snapshot = state.snapshot().await;
    for item in qbt_select_torrents(&snapshot, &form.hashes) {
        let _ = state
            .execute(ApiRequest::Pause {
                gid: item.gid,
                force: true,
            })
            .await;
    }
    "Ok."
}

async fn qbt_torrents_resume(
    State(state): State<SharedDaemonState>,
    Form(form): Form<QbtHashForm>,
) -> impl IntoResponse {
    let snapshot = state.snapshot().await;
    for item in qbt_select_torrents(&snapshot, &form.hashes) {
        let _ = state.execute(ApiRequest::Resume { gid: item.gid }).await;
    }
    "Ok."
}

async fn qbt_toggle_sequential_download(
    State(state): State<SharedDaemonState>,
    Form(form): Form<QbtHashForm>,
) -> impl IntoResponse {
    let snapshot = state.snapshot().await;
    for item in qbt_select_torrents(&snapshot, &form.hashes) {
        state
            .torrent_engine
            .set_sequential_by_hash(&item.info_hash, !item.sequential_download);
    }
    "Ok."
}

async fn api_add_download(
    State(state): State<SharedDaemonState>,
    headers: HeaderMap,
    jar: CookieJar,
    Json(body): Json<ApiAddDownloadBody>,
) -> Response {
    if authenticated_api_token(&state, &headers, &jar)
        .await
        .is_none()
    {
        return ApiErrorResponse::unauthorized("authentication required").into_response();
    }
    match prepare_download_submission(&state, &body.url, body.batch).await {
        Ok(prepared) => {
            if body.filename.is_none()
                && let PreparedDownloadSubmission::Prompt {
                    url,
                    url_filename,
                    remote_label,
                    remote_filename,
                    final_url,
                    batch,
                } = &prepared
            {
                return Json(ApiAddDownloadPromptResponse {
                    status: "needs_filename",
                    url: url.clone(),
                    url_filename: url_filename.clone(),
                    remote_label,
                    remote_filename: remote_filename.clone(),
                    final_url: final_url.clone(),
                    batch: *batch,
                })
                .into_response();
            }
            let queued = match prepared.into_queue_with_filename(body.filename) {
                Ok(queued) => queued,
                Err(error) => return error.into_response(),
            };
            let response = ApiAddDownloadQueuedResponse {
                status: "queued",
                queued: true,
                display_name: queued.display_name.clone(),
                final_url: queued.final_url.clone(),
                batch: queued.batch,
            };
            match state
                .execute(ApiRequest::AddHttpUrl {
                    url: queued.url,
                    filename: queued.filename,
                    batch: queued.batch,
                    directory: None,
                })
                .await
            {
                Ok(_) => (StatusCode::ACCEPTED, Json(response)).into_response(),
                Err(error) => ApiErrorResponse::bad_request(&error.to_string()).into_response(),
            }
        }
        Err(error) => error.into_response(),
    }
}

async fn extension_add_page(
    State(state): State<SharedDaemonState>,
    jar: CookieJar,
    Query(query): Query<ExtensionAddQuery>,
) -> Response {
    let url = query.url.clone().unwrap_or_default().trim().to_string();
    let Some(batch) = optional_batch_token(query.batch.as_deref()) else {
        return Html(render_extension_add_error(
            "Batch must be a whole number from 0 to 9999, or blank for unassigned.",
        ))
        .into_response();
    };
    let next = extension_add_path(&url, batch);
    if let Some(response) = auth_redirect_with_next(&state, &jar, Some(&next)).await {
        return response;
    }
    match prepare_download_submission(&state, &url, batch).await {
        Ok(PreparedDownloadSubmission::Prompt {
            url,
            url_filename,
            remote_label,
            remote_filename,
            final_url,
            batch,
        }) => Html(render_extension_add_prompt(
            &url,
            &url_filename,
            remote_label,
            &remote_filename,
            final_url.as_deref(),
            batch,
            None,
        ))
        .into_response(),
        Ok(prepared) => {
            let queued = match prepared.into_queue_with_filename(None) {
                Ok(queued) => queued,
                Err(error) => return error.into_response(),
            };
            match state
                .execute(ApiRequest::AddHttpUrl {
                    url: queued.url,
                    filename: queued.filename,
                    batch: queued.batch,
                    directory: None,
                })
                .await
            {
                Ok(_) => Html(render_extension_add_done(
                    &queued.display_name,
                    queued.final_url.as_deref(),
                    queued.batch,
                ))
                .into_response(),
                Err(error) => Html(render_extension_add_error(&error.to_string())).into_response(),
            }
        }
        Err(error) => Html(render_extension_add_error(&error.message)).into_response(),
    }
}

async fn extension_add_submit(
    State(state): State<SharedDaemonState>,
    jar: CookieJar,
    Form(form): Form<ExtensionAddFormData>,
) -> Response {
    let Some(batch) = optional_batch_token(form.batch.as_deref()) else {
        return Html(render_extension_add_error(
            "Batch must be a whole number from 0 to 9999, or blank for unassigned.",
        ))
        .into_response();
    };
    let next = extension_add_path(&form.url, batch);
    if let Some(response) = auth_redirect_with_next(&state, &jar, Some(&next)).await {
        return response;
    }
    let prepared = match prepare_download_submission(&state, &form.url, batch).await {
        Ok(prepared) => prepared,
        Err(error) => return Html(render_extension_add_error(&error.message)).into_response(),
    };
    let requested_filename = if form.filename_choice == "__custom__" {
        form.custom_filename
    } else {
        Some(form.filename_choice)
    };
    let queued = match prepared.into_queue_with_filename(requested_filename) {
        Ok(queued) => queued,
        Err(error) => {
            return Html(render_extension_add_prompt_from_submission(
                &form.url,
                batch,
                error.message.as_str(),
            ))
            .into_response();
        }
    };
    match state
        .execute(ApiRequest::AddHttpUrl {
            url: queued.url,
            filename: queued.filename,
            batch: queued.batch,
            directory: None,
        })
        .await
    {
        Ok(_) => Html(render_extension_add_done(
            &queued.display_name,
            queued.final_url.as_deref(),
            queued.batch,
        ))
        .into_response(),
        Err(error) => Html(render_extension_add_prompt_from_submission(
            &form.url,
            batch,
            &error.to_string(),
        ))
        .into_response(),
    }
}

async fn logout(State(state): State<SharedDaemonState>, jar: CookieJar) -> Response {
    if let Some(cookie) = jar.get(AUTH_COOKIE_NAME) {
        revoke_session(state.as_ref(), cookie.value()).await;
    }
    let cookie = Cookie::build((AUTH_COOKIE_NAME, ""))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Strict)
        .max_age(CookieDuration::seconds(0))
        .build();
    let pair_cookie = Cookie::build((PAIR_COOKIE_NAME, ""))
        .path("/")
        .http_only(true)
        .same_site(SameSite::Strict)
        .max_age(CookieDuration::seconds(0))
        .build();
    (
        jar.remove(cookie).remove(pair_cookie),
        Redirect::to("/login"),
    )
        .into_response()
}

#[derive(Debug, Clone)]
pub(super) struct QueuedDownload {
    pub(super) url: String,
    pub(super) filename: Option<String>,
    pub(super) display_name: String,
    pub(super) final_url: Option<String>,
    pub(super) batch: Option<u32>,
}

#[derive(Debug, Clone)]
pub(super) enum PreparedDownloadSubmission {
    Queue(QueuedDownload),
    Prompt {
        url: String,
        url_filename: String,
        remote_label: &'static str,
        remote_filename: String,
        final_url: Option<String>,
        batch: Option<u32>,
    },
}

impl PreparedDownloadSubmission {
    pub(super) fn into_queue_with_filename(
        self,
        filename: Option<String>,
    ) -> Result<QueuedDownload, ApiErrorResponse> {
        let custom = filename
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty());
        match self {
            Self::Queue(mut queue) => {
                if let Some(filename) = custom {
                    queue.display_name = filename.clone();
                    queue.filename = Some(filename);
                }
                Ok(queue)
            }
            Self::Prompt {
                url,
                final_url,
                batch,
                ..
            } => {
                let Some(filename) = custom else {
                    return Err(ApiErrorResponse::bad_request("filename is required"));
                };
                Ok(QueuedDownload {
                    url,
                    filename: Some(filename.clone()),
                    display_name: filename,
                    final_url,
                    batch,
                })
            }
        }
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let value = headers
        .get(axum::http::header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let token = value.strip_prefix("Bearer ")?.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

async fn api_set_download_batch(
    State(state): State<SharedDaemonState>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(gid): Path<String>,
    Json(body): Json<ApiBatchBody>,
) -> Response {
    if authenticated_api_token(&state, &headers, &jar)
        .await
        .is_none()
    {
        return ApiErrorResponse::unauthorized("authentication required").into_response();
    }
    match state
        .execute(ApiRequest::SetDownloadBatch {
            gid,
            batch: body.batch,
        })
        .await
    {
        Ok(_) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({ "status": "updated", "batch": body.batch })),
        )
            .into_response(),
        Err(error) => ApiErrorResponse::bad_request(&error.to_string()).into_response(),
    }
}

pub(super) async fn authenticated_api_token(
    state: &SharedDaemonState,
    headers: &HeaderMap,
    jar: &CookieJar,
) -> Option<String> {
    if let Some(token) = bearer_token(headers)
        && session_is_valid(state.as_ref(), &token).await
    {
        return Some(token);
    }
    let cookie = jar.get(AUTH_COOKIE_NAME)?;
    if session_is_valid(state.as_ref(), cookie.value()).await {
        Some(cookie.value().to_string())
    } else {
        None
    }
}

fn filename_from_url_fallback(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|parsed| {
            parsed
                .path_segments()
                .and_then(|mut segments| segments.rfind(|segment| !segment.is_empty()))
                .map(str::to_string)
        })
        .filter(|segment| !segment.trim().is_empty())
        .unwrap_or_else(|| "download".into())
}

pub(super) async fn prepare_download_submission(
    state: &SharedDaemonState,
    url: &str,
    batch: Option<u32>,
) -> Result<PreparedDownloadSubmission, ApiErrorResponse> {
    let batch = validate_queue_batch(batch)
        .map_err(|error| ApiErrorResponse::bad_request(&error.to_string()))?;
    let url = url.trim().to_string();
    if url.is_empty() {
        return Err(ApiErrorResponse::bad_request("URI cannot be empty"));
    }

    match classify_download_uri(&url)
        .map_err(|error| ApiErrorResponse::bad_request(&error.to_string()))?
    {
        DownloadUriKind::Magnet => Ok(PreparedDownloadSubmission::Queue(QueuedDownload {
            display_name: magnet_display_name(&url).unwrap_or_else(|| "torrent".into()),
            filename: None,
            final_url: None,
            url,
            batch,
        })),
        DownloadUriKind::HttpLike => match state
            .execute(ApiRequest::ResolveHttpUrl { url: url.clone() })
            .await
        {
            Ok(reply) => match reply.payload {
                Some(ApiPayload::ResolvedHttpUrl(resolved)) => {
                    Ok(prepared_download_from_resolved(resolved, batch))
                }
                _ => Ok(PreparedDownloadSubmission::Queue(QueuedDownload {
                    display_name: filename_from_url_fallback(&url),
                    filename: None,
                    final_url: None,
                    url,
                    batch,
                })),
            },
            Err(_) => Ok(PreparedDownloadSubmission::Queue(QueuedDownload {
                display_name: filename_from_url_fallback(&url),
                filename: None,
                final_url: None,
                url,
                batch,
            })),
        },
    }
}

fn prepared_download_from_resolved(
    resolved: ResolvedHttpUrl,
    batch: Option<u32>,
) -> PreparedDownloadSubmission {
    if resolved.is_torrent {
        return PreparedDownloadSubmission::Queue(QueuedDownload {
            display_name: resolved
                .remote_filename
                .clone()
                .or_else(|| resolved.redirect_filename.clone())
                .unwrap_or_else(|| resolved.url_filename.clone()),
            filename: None,
            final_url: resolved.final_url,
            url: resolved.url,
            batch,
        });
    }
    if let Some((label, remote_filename)) = prompt_candidate(&resolved) {
        PreparedDownloadSubmission::Prompt {
            url: resolved.url,
            url_filename: resolved.url_filename,
            remote_label: label,
            remote_filename,
            final_url: resolved.final_url,
            batch,
        }
    } else {
        PreparedDownloadSubmission::Queue(QueuedDownload {
            display_name: resolved.url_filename.clone(),
            filename: Some(resolved.url_filename),
            final_url: resolved.final_url,
            url: resolved.url,
            batch,
        })
    }
}

async fn authenticated(state: &SharedDaemonState, jar: &CookieJar) -> Result<bool> {
    let Some(cookie) = jar.get(AUTH_COOKIE_NAME) else {
        return Ok(false);
    };
    Ok(session_is_valid(state.as_ref(), cookie.value()).await)
}

async fn auth_redirect_with_next(
    state: &SharedDaemonState,
    jar: &CookieJar,
    next: Option<&str>,
) -> Option<Response> {
    match authenticated(state, jar).await {
        Ok(true) => None,
        _ => Some(Redirect::to(&login_path(next)).into_response()),
    }
}

fn normalize_next_path(next: Option<&str>) -> String {
    let candidate = next.unwrap_or("/").trim();
    if candidate.starts_with('/') && !candidate.starts_with("//") {
        candidate.to_string()
    } else {
        "/".into()
    }
}

fn root_next_path(next: Option<&str>) -> String {
    let next = normalize_next_path(next);
    if next == "/" { "/current".into() } else { next }
}

fn login_success_path(next: Option<&str>) -> String {
    normalize_next_path(next)
}

pub(super) fn login_path(next: Option<&str>) -> String {
    let next = normalize_next_path(next);
    if next == "/" {
        "/login".into()
    } else {
        let query = form_urlencoded::Serializer::new(String::new())
            .append_pair("next", &next)
            .finish();
        format!("/login?{query}")
    }
}

fn render_login(pin: &str, next: &str) -> String {
    let digits = pin
        .chars()
        .map(|digit| format!("<span>{}</span>", esc(&digit.to_string())))
        .collect::<String>();
    let body = format!(
        r#"<section class="card public-card">
<div id="login-loading" class="login-loading"><span class="spinner" aria-hidden="true"></span><span class="muted">Checking for an existing session…</span></div>
<div id="login-pairing" class="hidden">
<h1 class="public-title">Pair this browser</h1>
<p class="muted">Enter this PIN in the terminal UI's <strong>Web UI</strong> tab, or run <code>ariatui web pairing approve {pin}</code>.</p>
<div class="pin" aria-label="Pairing PIN {pin}">{digits}</div>
<div class="pairing-live"><span class="live-dot" id="pairing-dot"></span><span id="pairing-status">Waiting for approval</span><span class="muted" id="pairing-expiry"></span></div>
</div>
</section>"#,
        pin = esc(pin),
    );
    render_public_shell("Pair browser · AriaTUI", &body, Some(next))
}

fn render_public_shell(title: &str, body: &str, login_next: Option<&str>) -> String {
    format!(
        r##"<!doctype html>
<html lang="en" class="dark">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="theme-color" content="#000000">
<title>{}</title>
<link rel="stylesheet" href="{}/styles.css">
</head>
<body class="public">
<main class="public-main">
<div class="public-brand"><span class="brand-mark" aria-hidden="true">A</span>AriaTUI</div>
{}
</main>
<script>{}</script>
</body>
</html>"##,
        esc(title),
        ui::asset_prefix(),
        body,
        login_script(login_next)
    )
}

fn login_script(login_next: Option<&str>) -> String {
    const SCRIPT: &str = r#"
const loginNext = __LOGIN_NEXT__;
const status = document.getElementById("pairing-status");
const dot = document.getElementById("pairing-dot");
const expiry = document.getElementById("pairing-expiry");
if (status) {
  const deadline = Date.now() + __TTL__ * 1000;
  const tick = () => {
    const left = Math.max(0, Math.round((deadline - Date.now()) / 1000));
    expiry.textContent = `· expires in ${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}`;
  };
  fetch("/api/session", { credentials: "same-origin" })
    .then((response) => response.status === 204)
    .catch(() => false)
    .then((signedIn) => {
      if (signedIn) { location.replace(loginNext); return; }
      document.getElementById("login-loading").classList.add("hidden");
      document.getElementById("login-pairing").classList.remove("hidden");
      tick();
      setInterval(tick, 1000);
      setInterval(async () => {
        try {
          const data = await (await fetch("/login/status", { credentials: "same-origin" })).json();
          dot.className = "live-dot";
          if (data.status === "approved") {
            status.textContent = "Approved — opening AriaTUI";
            dot.classList.add("ok");
            location.replace(loginNext);
          } else if (data.status === "expired") {
            status.textContent = "PIN expired — getting a new one";
            location.reload();
          } else {
            status.textContent = "Waiting for approval";
          }
        } catch (_) {
          dot.className = "live-dot bad";
          status.textContent = "Daemon unreachable — retrying";
        }
      }, 1000);
    });
}
"#;
    SCRIPT
        .replace(
            "__LOGIN_NEXT__",
            &serde_json::to_string(&normalize_next_path(login_next)).unwrap(),
        )
        .replace("__TTL__", &PAIRING_TTL_SECS.to_string())
}

fn extension_add_path(url: &str, batch: Option<u32>) -> String {
    let mut serializer = form_urlencoded::Serializer::new(String::new());
    serializer.append_pair("url", url);
    if let Some(batch) = batch {
        serializer.append_pair("batch", &batch.to_string());
    }
    format!("/extension/add?{}", serializer.finish())
}

/// Human wording for a batch number, used wherever a batch is shown.
fn batch_label(batch: Option<u32>) -> String {
    match batch {
        Some(number) => number.to_string(),
        None => "unassigned".into(),
    }
}

/// Reads an optional batch number out of a form or query value. The outer
/// option distinguishes malformed input from a valid unassigned batch.
fn optional_batch_token(value: Option<&str>) -> Option<Option<u32>> {
    match value {
        Some(value) => parse_queue_batch_token(value),
        None => Some(None),
    }
}

fn render_extension_add_shell(title: &str, body: &str, close_on_load: bool) -> String {
    let close_script = if close_on_load {
        r#"<script>
setTimeout(() => {
  try { window.close(); } catch (_) {}
}, 900);
</script>"#
    } else {
        ""
    };
    format!(
        r##"<!doctype html>
<html lang="en" class="dark">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="theme-color" content="#000000">
<title>{}</title>
<link rel="stylesheet" href="{}/styles.css">
</head>
<body class="public">
<main class="public-main">
<section class="card public-card">{}</section>
</main>
{}
</body>
</html>"##,
        esc(title),
        ui::asset_prefix(),
        body,
        close_script
    )
}

fn render_extension_add_prompt(
    url: &str,
    url_filename: &str,
    remote_label: &str,
    remote_filename: &str,
    final_url: Option<&str>,
    batch: Option<u32>,
    error: Option<&str>,
) -> String {
    let mut body = String::new();
    body.push_str(r#"<h1 class="public-title">Choose a filename</h1>"#);
    if let Some(error) = error {
        let _ = write!(body, "<p class=\"error\">{}</p>", esc(error));
    }
    let _ = write!(
        body,
        r#"<p class="muted truncate" title="{source}">{source}</p>
<form method="post" action="/extension/add" class="stack">
<input type="hidden" name="url" value="{url}" />
<label class="choice"><input type="radio" name="filename_choice" value="{remote}" checked><span><small>{remote_label}</small><span class="truncate">{remote}</span></span></label>
<label class="choice"><input type="radio" name="filename_choice" value="{url_name}"><span><small>From URL</small><span class="truncate">{url_name}</span></span></label>
<label class="choice"><input type="radio" name="filename_choice" value="__custom__" id="custom-choice"><span><small>Custom</small><input class="input" type="text" name="custom_filename" value="{remote}" id="custom-name" aria-label="Custom filename"></span></label>
<label class="field-label" for="extension-batch">Batch <span class="muted">· lower numbers download first; blank is unassigned</span></label>
<input class="input" id="extension-batch" type="number" name="batch" min="0" max="9999" value="{batch}" placeholder="unassigned">
<button class="btn btn-primary" type="submit">Add download</button>
</form>
<script>
const custom = document.getElementById("custom-name");
custom.addEventListener("input", () => {{ document.getElementById("custom-choice").checked = true; }});
custom.addEventListener("focus", () => {{ document.getElementById("custom-choice").checked = true; }});
</script>"#,
        source = esc(final_url.unwrap_or(url)),
        url = esc(url),
        url_name = esc(url_filename),
        remote = esc(remote_filename),
        remote_label = esc(remote_label),
        batch = batch.map(|batch| batch.to_string()).unwrap_or_default(),
    );
    render_extension_add_shell("Choose Filename", &body, false)
}

fn render_extension_add_prompt_from_submission(
    url: &str,
    batch: Option<u32>,
    error: &str,
) -> String {
    let body = format!(
        r#"<h1 class="public-title">Download not queued</h1>
<p class="error">{}</p>
<a class="btn btn-outline" href="{}">Back</a>"#,
        esc(error),
        esc(&extension_add_path(url, batch))
    );
    render_extension_add_shell("Download Not Queued", &body, false)
}

fn render_extension_add_done(
    display_name: &str,
    final_url: Option<&str>,
    batch: Option<u32>,
) -> String {
    let body = format!(
        r#"<h1 class="public-title"><span class="live-dot ok"></span> Queued</h1>
<p class="truncate">{}</p>
<p class="muted truncate">{}</p>
<p class="muted">Batch: <strong>{}</strong></p>"#,
        esc(display_name),
        esc(final_url.unwrap_or("This window will close automatically.")),
        esc(&batch_label(batch)),
    );
    render_extension_add_shell("Queued", &body, true)
}

fn render_extension_add_error(message: &str) -> String {
    let body = format!(
        r#"<h1 class="public-title">Download not queued</h1>
<p class="error">{}</p>"#,
        esc(message)
    );
    render_extension_add_shell("Download Not Queued", &body, false)
}

fn qbt_torrent_list(snapshot: &Snapshot) -> Vec<serde_json::Value> {
    snapshot
        .torrents
        .downloads
        .iter()
        .map(qbt_torrent_json)
        .collect()
}

fn qbt_torrent_map(snapshot: &Snapshot) -> serde_json::Map<String, serde_json::Value> {
    snapshot
        .torrents
        .downloads
        .iter()
        .map(|torrent| (torrent.info_hash.clone(), qbt_torrent_json(torrent)))
        .collect()
}

fn qbt_categories_json(categories: &HashMap<String, String>) -> serde_json::Value {
    let mut response = serde_json::Map::new();
    for (name, save_path) in categories {
        response.insert(
            name.clone(),
            serde_json::json!({
                "name": name,
                "savePath": save_path,
            }),
        );
    }
    serde_json::Value::Object(response)
}

fn qbt_torrent_json(
    torrent: &crate::daemon::snapshot::TorrentDownloadSnapshot,
) -> serde_json::Value {
    let progress = if torrent.total_bytes > 0 {
        torrent.completed_bytes as f64 / torrent.total_bytes as f64
    } else {
        0.0
    };
    serde_json::json!({
        "hash": torrent.info_hash,
        "name": torrent.name,
        "state": qbt_state(&torrent.status),
        "progress": progress,
        "size": torrent.total_bytes,
        "completed": torrent.completed_bytes,
        "downloaded": torrent.completed_bytes,
        "uploaded": 0,
        "dlspeed": torrent.download_speed_bps,
        "upspeed": torrent.upload_speed_bps,
        "num_seeds": torrent.live_peers,
        "num_complete": torrent.live_peers,
        "num_leechs": 0,
        "num_incomplete": 0,
        "save_path": torrent.output_folder,
        "content_path": torrent.output_folder,
        "category": "",
        "tags": "",
        "seq_dl": torrent.sequential_download,
        "f_l_piece_prio": false,
        "eta": -1,
        "ratio": 0.0,
        "priority": 0,
        "added_on": 0,
        "completion_on": if torrent.status == DownloadStatus::Complete { 1 } else { 0 },
    })
}

fn qbt_select_torrents(
    snapshot: &Snapshot,
    hashes: &str,
) -> Vec<crate::daemon::snapshot::TorrentDownloadSnapshot> {
    if hashes == "all" {
        return snapshot.torrents.downloads.clone();
    }
    let wanted = hashes
        .split('|')
        .map(str::trim)
        .filter(|hash| !hash.is_empty())
        .collect::<Vec<_>>();
    snapshot
        .torrents
        .downloads
        .iter()
        .filter(|torrent| {
            wanted
                .iter()
                .any(|hash| hash.eq_ignore_ascii_case(&torrent.info_hash))
        })
        .cloned()
        .collect()
}

fn qbt_state(status: &DownloadStatus) -> &'static str {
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

fn parse_qbt_bool(value: &str) -> bool {
    matches!(value.trim(), "true" | "1" | "on" | "yes")
}

pub(super) fn expand_tilde_web(value: &str) -> PathBuf {
    if let Some(stripped) = value.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(stripped);
    }
    PathBuf::from(value)
}

fn prompt_candidate(resolved: &crate::daemon::ResolvedHttpUrl) -> Option<(&'static str, String)> {
    resolved
        .remote_filename
        .clone()
        .map(|filename| ("server filename", filename))
        .or_else(|| {
            resolved
                .redirect_filename
                .clone()
                .map(|filename| ("redirect target", filename))
        })
}

fn esc(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::{
        path::Path,
        sync::Arc,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use axum::{
        body::{Body, to_bytes},
        http::{Request, StatusCode, header},
    };
    use tower::ServiceExt;

    use crate::{
        config::AppConfig,
        daemon::{AppContext, DaemonState},
        paths::AppPaths,
        state::PersistedState,
        web::{
            AUTH_COOKIE_NAME, approve_pairing_pin, create_or_get_pairing,
            issue_session_cookie_value,
        },
    };

    fn test_paths(root: &Path) -> AppPaths {
        let config_dir = root.join("config");
        let state_dir = root.join("state");
        let runtime_dir = root.join("runtime");
        let user_service_dir = config_dir.join("systemd/user");
        AppPaths {
            config_dir: config_dir.clone(),
            state_dir: state_dir.clone(),
            runtime_dir: runtime_dir.clone(),
            config_file: config_dir.join("config.toml"),
            state_file: state_dir.join("state.toml"),
            socket_path: runtime_dir.join("daemon.sock"),
            daemon_marker_file: runtime_dir.join(".daemon"),
            snapshot_cache_file: runtime_dir.join(".snapshot"),
            history_file: state_dir.join("history.json"),
            torrent_session_dir: state_dir.join("rqbit-session"),
            aria2_session_file: state_dir.join("aria2.session"),
            retry_state_file: state_dir.join("retry-state.json"),
            queue_state_file: state_dir.join("queue-state.json"),
            user_service_dir: user_service_dir.clone(),
            user_service_file: user_service_dir.join("ariatui-daemon.service"),
            system_service_file: root.join("ariatui-daemon.service"),
        }
    }

    async fn test_state(name: &str) -> SharedDaemonState {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("ariatui-web-tests-{name}-{nonce}"));
        let paths = test_paths(&root);
        let app = Arc::new(AppContext::new(
            paths,
            AppConfig::default(),
            PersistedState::default(),
            "/tmp/ariatui".into(),
            "test-build".into(),
        ));
        Arc::new(DaemonState::new(app).await.unwrap())
    }

    async fn response_json(response: Response) -> serde_json::Value {
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    async fn response_text(response: Response) -> String {
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        String::from_utf8(body.to_vec()).unwrap()
    }

    #[test]
    fn browser_extension_page_carries_batch_number() {
        let html = render_extension_add_prompt(
            "https://example.com/file",
            "file",
            "server filename",
            "release.iso",
            None,
            Some(7),
            None,
        );
        assert!(html.contains(r#"name="batch""#));
        assert!(html.contains(r#"value="7""#));

        let done = render_extension_add_done("release.iso", None, Some(7));
        assert!(done.contains("Batch: <strong>7</strong>"));
    }

    #[test]
    fn batch_tokens_parse_numbers_unassigned_and_garbage() {
        assert_eq!(optional_batch_token(Some("5")), Some(Some(5)));
        assert_eq!(optional_batch_token(None), Some(None));
        assert_eq!(optional_batch_token(Some("")), Some(None));
        assert_eq!(optional_batch_token(Some("invalid")), None);
    }

    #[tokio::test]
    async fn api_session_accepts_bearer_and_cookie_auth() {
        let state = test_state("api-auth").await;
        let app = router(state.clone());
        let token = issue_session_cookie_value(state.as_ref(), 30)
            .await
            .unwrap();

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/session")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/session")
                    .header(header::COOKIE, format!("{AUTH_COOKIE_NAME}={token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn pairing_api_reports_pending_approved_and_expired_states() {
        let state = test_state("pairing-states").await;
        let app = router(state.clone());

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/pairings")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let created = response_json(response).await;
        let request_id = created["request_id"].as_str().unwrap().to_string();
        let pin = created["pin"].as_str().unwrap().to_string();
        assert_eq!(created["expires_in_secs"].as_u64(), Some(PAIRING_TTL_SECS));

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/pairings/{request_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response_json(response).await["status"], "pending");

        approve_pairing_pin(state.as_ref(), &pin).await.unwrap();

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/pairings/{request_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let approved = response_json(response).await;
        assert_eq!(approved["status"], "approved");
        assert!(approved["auth_token"].as_str().unwrap().starts_with("v1."));
        assert!(approved["expires_in_secs"].as_u64().unwrap() > 0);

        let (expired_request_id, _) = create_or_get_pairing(state.as_ref(), None).await.unwrap();
        state
            .web_pairings
            .lock()
            .await
            .get_mut(&expired_request_id)
            .unwrap()
            .expires_at = Instant::now() - Duration::from_secs(1);

        let response = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/pairings/{expired_request_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response_json(response).await["status"], "expired");
    }

    #[tokio::test]
    async fn unauthenticated_api_routes_return_json_401_without_redirects() {
        let state = test_state("unauthenticated").await;
        let app = router(state);

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/session")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response.headers().get(header::LOCATION).is_none());
        assert_eq!(
            response_json(response).await["error"],
            "authentication required"
        );

        let response = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/downloads")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"url":"https://example.com/file.iso"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response.headers().get(header::LOCATION).is_none());
        assert_eq!(
            response_json(response).await["error"],
            "authentication required"
        );
    }

    #[test]
    fn prepared_download_helper_keeps_the_final_url() {
        let prepared = prepared_download_from_resolved(
            ResolvedHttpUrl {
                url: "https://example.com/download".into(),
                url_filename: "download".into(),
                remote_filename: Some("server-name.iso".into()),
                redirect_filename: None,
                final_url: Some("https://cdn.example.com/server-name.iso".into()),
                is_torrent: false,
                ..Default::default()
            },
            None,
        );

        let queued = prepared
            .into_queue_with_filename(Some("server-name.iso".into()))
            .unwrap();
        assert_eq!(queued.filename.as_deref(), Some("server-name.iso"));
        assert_eq!(queued.display_name, "server-name.iso");
        assert_eq!(
            queued.final_url.as_deref(),
            Some("https://cdn.example.com/server-name.iso")
        );
    }

    #[test]
    fn prompt_download_requires_filename_for_queue_submission() {
        let prepared = prepared_download_from_resolved(
            ResolvedHttpUrl {
                url: "https://example.com/download".into(),
                url_filename: "download".into(),
                remote_filename: Some("server-name.iso".into()),
                redirect_filename: None,
                final_url: Some("https://cdn.example.com/server-name.iso".into()),
                is_torrent: false,
                ..Default::default()
            },
            None,
        );

        assert!(prepared.clone().into_queue_with_filename(None).is_err());
        let queued = prepared
            .into_queue_with_filename(Some("custom-name.iso".into()))
            .unwrap();
        assert_eq!(queued.filename.as_deref(), Some("custom-name.iso"));
        assert_eq!(queued.display_name, "custom-name.iso");
    }

    async fn ui_preview(app: &Router, token: &str, body: serde_json::Value) -> serde_json::Value {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/ui/preview")
                    .header(header::COOKIE, format!("{AUTH_COOKIE_NAME}={token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        response_json(response).await
    }

    #[tokio::test]
    async fn app_pages_redirect_to_login_then_serve_the_spa_shell() {
        let state = test_state("spa-shell").await;
        let app = router(state.clone());
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/scheduler")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            response.headers()[header::LOCATION],
            "/login?next=%2Fscheduler"
        );

        let token = issue_session_cookie_value(state.as_ref(), 30)
            .await
            .unwrap();
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/scheduler")
                    .header(header::COOKIE, format!("{AUTH_COOKIE_NAME}={token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let html = response_text(response).await;
        assert!(html.contains(r#"<script type="importmap">"#));
        assert!(html.contains(&format!("{}/app.js", ui::asset_prefix())));

        let response = app
            .oneshot(
                Request::builder()
                    .uri(format!("{}/speed.js", ui::asset_prefix()))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert!(
            response.headers()[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .contains("immutable")
        );
    }

    #[tokio::test]
    async fn ui_api_requires_a_session() {
        let state = test_state("ui-auth").await;
        let app = router(state);
        for (method, uri, body) in [
            ("GET", "/api/ui/state", ""),
            ("GET", "/api/ui/events", ""),
            ("POST", "/api/ui/action", r#"{"type":"pause_all"}"#),
            (
                "POST",
                "/api/ui/preview",
                r#"{"type":"route","name":"a.iso"}"#,
            ),
        ] {
            let response = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method(method)
                        .uri(uri)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{uri}");
        }
    }

    #[tokio::test]
    async fn ui_previews_validate_input_as_it_is_typed() {
        let state = test_state("ui-preview").await;
        let app = router(state.clone());
        let token = issue_session_cookie_value(state.as_ref(), 30)
            .await
            .unwrap();

        let limit = ui_preview(
            &app,
            &token,
            serde_json::json!({"type":"limit","value":"10 mb/s"}),
        )
        .await;
        assert_eq!(limit["bps"], 10 * 1024 * 1024);
        let limit = ui_preview(
            &app,
            &token,
            serde_json::json!({"type":"limit","value":"10 parsecs"}),
        )
        .await;
        assert_eq!(limit["ok"], false);

        let home = std::env::temp_dir().display().to_string();
        let rules = ui_preview(
            &app,
            &token,
            serde_json::json!({
                "type": "rules",
                "default_download_dir": home,
                "rules": [
                    {"pattern": "\\.(mkv", "directory": home},
                    {"pattern": "\\.iso$", "directory": home},
                ],
                "samples": ["show.mkv", "disk.iso"],
            }),
        )
        .await;
        assert!(
            rules["rule_errors"][0].is_string(),
            "broken regex is reported"
        );
        assert!(rules["rule_errors"][1].is_null());
        assert_eq!(rules["samples"][0]["fallback"], true);
        assert_eq!(
            rules["samples"][1]["index"], 1,
            "index refers to the draft rule"
        );

        let webhook = ui_preview(
            &app,
            &token,
            serde_json::json!({"type":"webhook","discord_webhook_url":"https://example.com/x","ping_mode":"specific_id","ping_id":"12ab"}),
        )
        .await;
        assert!(webhook["url_error"].is_string());
        assert!(webhook["ping_error"].is_string());

        let web = ui_preview(
            &app,
            &token,
            serde_json::json!({"type":"web_ui","bind_address":"127.0.0.1","port":0,"cookie_days":30}),
        )
        .await;
        assert!(web["bind_error"].is_null());
        assert!(web["port_error"].is_string());

        let magnet = ui_preview(
            &app,
            &token,
            serde_json::json!({"type":"download","url":"magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Big.Show.mkv"}),
        )
        .await;
        assert_eq!(magnet["kind"], "magnet");
        assert_eq!(magnet["display_name"], "Big.Show.mkv");
        assert!(
            magnet["route"]["destination"]
                .as_str()
                .unwrap()
                .ends_with("Big.Show.mkv")
        );
    }

    #[tokio::test]
    async fn extension_previews_describe_links_and_destinations() {
        let state = test_state("extension-preview").await;
        let app = router(state.clone());
        let token = issue_session_cookie_value(state.as_ref(), 30)
            .await
            .unwrap();

        let magnet = ui_preview(
            &app,
            &token,
            serde_json::json!({"type":"link","url":"magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&dn=Big.Show.mkv"}),
        )
        .await;
        assert_eq!(magnet["kind"], "magnet");
        assert_eq!(magnet["remote_filename"], "Big.Show.mkv");
        let invalid = ui_preview(
            &app,
            &token,
            serde_json::json!({"type":"link","url":"javascript:alert(1)"}),
        )
        .await;
        assert_eq!(invalid["ok"], false);

        let routed = ui_preview(
            &app,
            &token,
            serde_json::json!({"type":"destination","name":"file.iso"}),
        )
        .await;
        assert_eq!(routed["overridden"], false);
        let folder = routed["directory"].as_str().unwrap();
        assert!(routed["destination"].as_str().unwrap().starts_with(folder));
        assert!(
            routed["destination"]
                .as_str()
                .unwrap()
                .ends_with("file.iso")
        );

        let base = std::env::temp_dir().join(format!("ariatui-dest-{}", std::process::id()));
        let chosen = base.join("new-folder");
        let chosen_text = chosen.display().to_string();
        let missing_parent = ui_preview(
            &app,
            &token,
            serde_json::json!({"type":"destination","name":"file.iso","directory":chosen_text}),
        )
        .await;
        assert!(missing_parent["error"].is_string());
        std::fs::create_dir_all(&base).unwrap();
        let overridden = ui_preview(
            &app,
            &token,
            serde_json::json!({"type":"destination","name":"a/b","directory":chosen_text}),
        )
        .await;
        assert_eq!(overridden["overridden"], true);
        assert_eq!(overridden["exists"], false);
        assert_eq!(
            overridden["destination"],
            chosen.join("a/b").display().to_string()
        );
        assert!(overridden["name_error"].is_string());
        std::fs::remove_dir_all(&base).unwrap();

        let directories = ui_preview(&app, &token, serde_json::json!({"type":"directories"})).await;
        assert_eq!(directories["directories"][0]["source"], "default");
        assert_eq!(
            directories["directories"][0]["path"],
            directories["default"]
        );
    }
}
