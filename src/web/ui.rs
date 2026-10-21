//! The browser single-page app: static assets, the JSON state it renders,
//! the live state stream, mutations, and side-effect-free live previews.

use std::{collections::HashMap, convert::Infallible, sync::LazyLock, time::Duration};

use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, Uri, header},
    response::{
        Html, IntoResponse, Redirect, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use axum_extra::extract::CookieJar;
use chrono::{Datelike, Local, Timelike};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::server::{
    ApiErrorResponse, PreparedDownloadSubmission, authenticated_api_token, login_path,
    prepare_download_submission,
};
use crate::{
    daemon::{
        ApiPayload, ApiRequest, DownloadStatus, QueueBatchTarget, SharedDaemonState, Snapshot,
        reconcile::validate_download_filename,
    },
    download_uri::{DownloadUriKind, classify_download_uri, magnet_display_name},
    eta::{ProjectionPhaseEnd, project_scheduled_eta},
    routing::{
        DownloadRoutingRule, describe_directory_input, expand_home, match_rule,
        validate_directory_input, validate_rule,
    },
    state::{
        CancelBehaviorPreference, ManualOrScheduled, TorrentStreamingMode, validate_queue_batch,
    },
    units::{self, format_bytes_per_sec, format_limit},
    web::{session_is_valid, validate_bind_address, validate_cookie_days},
    webhook::{WebhookPingMode, validate_discord_webhook_url, validate_ping_id},
};

/// Paths the app owns; each serves the app shell and routes client-side.
pub const APP_PATHS: [&str; 7] = [
    "/current",
    "/history",
    "/scheduler",
    "/torrents",
    "/routing",
    "/webhooks",
    "/web-ui",
];

/// How often the live stream checks for a changed state.
const STREAM_INTERVAL: Duration = Duration::from_millis(750);

struct Asset {
    path: &'static str,
    mime: &'static str,
    body: &'static str,
}

const INDEX_HTML: &str = include_str!("ui/index.html");

const ASSETS: &[Asset] = &[
    Asset {
        path: "styles.css",
        mime: "text/css; charset=utf-8",
        body: include_str!("ui/styles.css"),
    },
    Asset {
        path: "app.js",
        mime: "text/javascript; charset=utf-8",
        body: include_str!("ui/app.js"),
    },
    Asset {
        path: "lib.js",
        mime: "text/javascript; charset=utf-8",
        body: include_str!("ui/lib.js"),
    },
    Asset {
        path: "components.js",
        mime: "text/javascript; charset=utf-8",
        body: include_str!("ui/components.js"),
    },
    Asset {
        path: "downloads.js",
        mime: "text/javascript; charset=utf-8",
        body: include_str!("ui/downloads.js"),
    },
    Asset {
        path: "activity.js",
        mime: "text/javascript; charset=utf-8",
        body: include_str!("ui/activity.js"),
    },
    Asset {
        path: "speed.js",
        mime: "text/javascript; charset=utf-8",
        body: include_str!("ui/speed.js"),
    },
    Asset {
        path: "settings.js",
        mime: "text/javascript; charset=utf-8",
        body: include_str!("ui/settings.js"),
    },
    Asset {
        path: "vendor/preact.js",
        mime: "text/javascript; charset=utf-8",
        body: include_str!("ui/vendor/preact.js"),
    },
    Asset {
        path: "vendor/hooks.js",
        mime: "text/javascript; charset=utf-8",
        body: include_str!("ui/vendor/hooks.js"),
    },
    Asset {
        path: "vendor/htm.js",
        mime: "text/javascript; charset=utf-8",
        body: include_str!("ui/vendor/htm.js"),
    },
];

/// A content hash of every asset, so asset URLs can be cached forever and
/// still change whenever the binary ships different files.
static ASSET_VERSION: LazyLock<String> = LazyLock::new(|| {
    let mut hasher = Sha256::new();
    for asset in ASSETS {
        hasher.update(asset.path.as_bytes());
        hasher.update(asset.body.as_bytes());
    }
    hasher
        .finalize()
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect()
});

pub fn asset_prefix() -> String {
    format!("/assets/{}", *ASSET_VERSION)
}

pub fn router() -> Router<SharedDaemonState> {
    let mut router = Router::new()
        .route("/assets/{version}/{*path}", get(asset))
        .route("/api/ui/state", get(ui_state))
        .route("/api/ui/events", get(ui_events))
        .route("/api/ui/action", post(ui_action))
        .route("/api/ui/preview", post(ui_preview))
        .route("/api/ui/downloads/{gid}", get(ui_download_detail));
    for path in APP_PATHS {
        router = router.route(path, get(app_shell));
    }
    router
}

async fn asset(Path((version, path)): Path<(String, String)>) -> Response {
    let Some(asset) = ASSETS.iter().find(|asset| asset.path == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let cache = if version == *ASSET_VERSION {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, asset.mime),
            (header::CACHE_CONTROL, cache),
        ],
        asset.body,
    )
        .into_response()
}

async fn app_shell(
    State(state): State<SharedDaemonState>,
    headers: HeaderMap,
    jar: CookieJar,
    uri: Uri,
) -> Response {
    if authenticated_api_token(&state, &headers, &jar)
        .await
        .is_none()
    {
        let next = uri
            .path_and_query()
            .map(|value| value.as_str())
            .unwrap_or("/current");
        return Redirect::to(&login_path(Some(next))).into_response();
    }
    ([(header::CACHE_CONTROL, "no-cache")], Html(render_index())).into_response()
}

fn render_index() -> String {
    INDEX_HTML.replace("__ASSETS__", &asset_prefix())
}

fn unauthorized() -> Response {
    ApiErrorResponse::unauthorized("authentication required").into_response()
}

/// The JSON the app renders: the daemon snapshot plus values the browser
/// cannot derive itself.
pub fn state_json(snapshot: &Snapshot) -> Value {
    let now = Local::now();
    let eta = snapshot
        .current_downloads
        .iter()
        // An unknown size has no meaningful ETA.
        .filter(|item| item.total_bytes > 0)
        .filter_map(|item| {
            project_scheduled_eta(now, snapshot, item)
                .map(|projection| projection.eta_seconds)
                .or(item.eta_seconds)
                .map(|eta| (item.gid.as_str(), eta))
        })
        .collect::<HashMap<_, _>>();
    let mut value = serde_json::to_value(snapshot).unwrap_or_else(|_| json!({}));
    if let Some(object) = value.as_object_mut() {
        object.insert("eta".into(), json!(eta));
        object.insert(
            "clock".into(),
            json!({
                "weekday": now.weekday().num_days_from_monday(),
                "hour": now.hour(),
                "minute": now.minute(),
            }),
        );
    }
    value
}

async fn ui_state(
    State(state): State<SharedDaemonState>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Response {
    if authenticated_api_token(&state, &headers, &jar)
        .await
        .is_none()
    {
        return unauthorized();
    }
    Json(state_json(&state.snapshot().await)).into_response()
}

struct Feed {
    state: SharedDaemonState,
    token: String,
    last: String,
    first: bool,
    done: bool,
}

/// Server-sent events carrying the full state whenever it changes, and an
/// `unauthorized` event when the session ends.
async fn ui_events(
    State(state): State<SharedDaemonState>,
    headers: HeaderMap,
    jar: CookieJar,
) -> Response {
    let Some(token) = authenticated_api_token(&state, &headers, &jar).await else {
        return unauthorized();
    };
    let feed = Feed {
        state,
        token,
        last: String::new(),
        first: true,
        done: false,
    };
    let stream = futures::stream::unfold(feed, |mut feed| async move {
        if feed.done {
            return None;
        }
        loop {
            if !feed.first {
                tokio::time::sleep(STREAM_INTERVAL).await;
            }
            feed.first = false;
            if !session_is_valid(feed.state.as_ref(), &feed.token).await {
                feed.done = true;
                let event = Event::default().event("unauthorized").data("{}");
                return Some((Ok::<_, Infallible>(event), feed));
            }
            let body = state_json(&feed.state.snapshot().await).to_string();
            if body != feed.last {
                let event = Event::default().data(&body);
                feed.last = body;
                return Some((Ok(event), feed));
            }
        }
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum UiAction {
    Add {
        url: String,
        #[serde(default)]
        batch: Option<u32>,
        #[serde(default)]
        filename: Option<String>,
        /// Overrides the routing rules' folder.
        #[serde(default)]
        directory: Option<String>,
    },
    Pause {
        gid: String,
    },
    Resume {
        gid: String,
    },
    Cancel {
        gid: String,
        delete_files: bool,
        #[serde(default)]
        remember: Option<CancelBehaviorPreference>,
    },
    Reorder {
        gid: String,
        target: String,
        position: String,
    },
    SetBatch {
        gid: String,
        batch: Option<u32>,
    },
    SetSlots {
        slots: u8,
    },
    HoldBatch {
        batch: QueueBatchTarget,
    },
    StartBatch {
        batch: QueueBatchTarget,
    },
    PauseAll,
    ResumeAll,
    RemoveHistory {
        gid: String,
    },
    PurgeHistory,
    SetMode {
        mode: ManualOrScheduled,
    },
    SetManual {
        value: String,
        #[serde(default)]
        activate: bool,
    },
    SetUsual {
        value: String,
    },
    SetSchedule {
        per_day: bool,
        daily: Vec<Option<u64>>,
        weekly: Vec<Vec<Option<u64>>>,
    },
    SetRules {
        default_download_dir: String,
        rules: Vec<DownloadRoutingRule>,
    },
    SetTorrents {
        mode: TorrentStreamingMode,
        head_size_mib: u32,
        tail_size_mib: u32,
    },
    SetWebhooks {
        discord_webhook_url: String,
        ping_mode: WebhookPingMode,
        ping_id: String,
    },
    TestWebhook,
    SetWebUi {
        enabled: bool,
        bind_address: String,
        port: u16,
        cookie_days: u32,
    },
    ApprovePin {
        pin: String,
    },
    RevokeSessions,
}

fn bad_request(message: impl std::fmt::Display) -> Response {
    ApiErrorResponse::bad_request(&message.to_string()).into_response()
}

async fn ui_action(
    State(state): State<SharedDaemonState>,
    headers: HeaderMap,
    jar: CookieJar,
    Json(action): Json<UiAction>,
) -> Response {
    if authenticated_api_token(&state, &headers, &jar)
        .await
        .is_none()
    {
        return unauthorized();
    }
    match run_action(&state, action).await {
        Ok(result) => Json(json!({
            "ok": true,
            "result": result,
            "state": state_json(&state.snapshot().await),
        }))
        .into_response(),
        Err(response) => response,
    }
}

async fn exec(state: &SharedDaemonState, request: ApiRequest) -> Result<(), Response> {
    state
        .execute(request)
        .await
        .map(|_| ())
        .map_err(bad_request)
}

async fn run_action(state: &SharedDaemonState, action: UiAction) -> Result<Value, Response> {
    match action {
        UiAction::Add {
            url,
            batch,
            filename,
            directory,
        } => {
            let directory = directory
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            let prepared = prepare_download_submission(state, &url, batch)
                .await
                .map_err(IntoResponse::into_response)?;
            if filename.is_none()
                && let PreparedDownloadSubmission::Prompt { .. } = &prepared
            {
                return Ok(json!({ "needs_filename": true }));
            }
            let queued = prepared
                .into_queue_with_filename(filename)
                .map_err(IntoResponse::into_response)?;
            let name = queued.display_name.clone();
            exec(
                state,
                ApiRequest::AddHttpUrl {
                    url: queued.url,
                    filename: queued.filename,
                    batch: queued.batch,
                    directory,
                },
            )
            .await?;
            Ok(json!({ "queued": name }))
        }
        UiAction::Pause { gid } => exec(state, ApiRequest::Pause { gid, force: true })
            .await
            .map(|_| Value::Null),
        UiAction::Resume { gid } => exec(state, ApiRequest::Resume { gid })
            .await
            .map(|_| Value::Null),
        UiAction::Cancel {
            gid,
            delete_files,
            remember,
        } => {
            if let Some(behavior) = remember {
                exec(state, ApiRequest::SetRememberedCancelBehavior { behavior }).await?;
            }
            exec(state, ApiRequest::Cancel { gid, delete_files })
                .await
                .map(|_| Value::Null)
        }
        UiAction::Reorder {
            gid,
            target,
            position,
        } => {
            let snapshot = state.snapshot().await;
            let downloads = &snapshot.current_downloads;
            let source = downloads.iter().position(|item| item.gid == gid);
            let target = downloads.iter().position(|item| item.gid == target);
            if let (Some(source), Some(target)) = (source, target)
                && source != target
            {
                let desired = if position == "after" {
                    target + usize::from(source > target)
                } else {
                    target.saturating_sub(usize::from(source < target))
                }
                .min(downloads.len().saturating_sub(1));
                let offset = desired as i32 - source as i32;
                if offset != 0 {
                    exec(state, ApiRequest::ChangePosition { gid, offset }).await?;
                }
            }
            Ok(Value::Null)
        }
        UiAction::SetBatch { gid, batch } => {
            validate_queue_batch(batch).map_err(bad_request)?;
            exec(state, ApiRequest::SetDownloadBatch { gid, batch })
                .await
                .map(|_| Value::Null)
        }
        UiAction::SetSlots { slots } => exec(state, ApiRequest::SetQueueSlots { slots })
            .await
            .map(|_| Value::Null),
        UiAction::HoldBatch { batch } => exec(state, ApiRequest::HoldQueueBatch { target: batch })
            .await
            .map(|_| Value::Null),
        UiAction::StartBatch { batch } => {
            exec(state, ApiRequest::StartQueueBatch { target: batch })
                .await
                .map(|_| Value::Null)
        }
        UiAction::PauseAll => exec(state, ApiRequest::PauseAll).await.map(|_| Value::Null),
        UiAction::ResumeAll => exec(state, ApiRequest::ResumeAll)
            .await
            .map(|_| Value::Null),
        UiAction::RemoveHistory { gid } => exec(state, ApiRequest::RemoveHistory { gid })
            .await
            .map(|_| Value::Null),
        UiAction::PurgeHistory => exec(state, ApiRequest::PurgeHistory)
            .await
            .map(|_| Value::Null),
        UiAction::SetMode { mode } => exec(state, ApiRequest::SetMode { mode })
            .await
            .map(|_| Value::Null),
        UiAction::SetManual { value, activate } => {
            let limit_bps = units::parse_limit(&value).map_err(bad_request)?;
            exec(state, ApiRequest::SetManualLimit { limit_bps }).await?;
            if activate {
                exec(
                    state,
                    ApiRequest::SetMode {
                        mode: ManualOrScheduled::Manual,
                    },
                )
                .await?;
            }
            Ok(Value::Null)
        }
        UiAction::SetUsual { value } => {
            let limit_bps = units::parse_limit(&value).map_err(bad_request)?;
            exec(state, ApiRequest::SetUsualInternetSpeed { limit_bps })
                .await
                .map(|_| Value::Null)
        }
        UiAction::SetSchedule {
            per_day,
            daily,
            weekly,
        } => exec(
            state,
            ApiRequest::SetScheduleConfig {
                per_day,
                daily_bps: daily,
                weekly_bps: weekly,
            },
        )
        .await
        .map(|_| Value::Null),
        UiAction::SetRules {
            default_download_dir,
            rules,
        } => exec(
            state,
            ApiRequest::SetDownloadRouting {
                default_download_dir,
                rules,
            },
        )
        .await
        .map(|_| Value::Null),
        UiAction::SetTorrents {
            mode,
            head_size_mib,
            tail_size_mib,
        } => exec(
            state,
            ApiRequest::SetTorrentStreamingSettings {
                mode,
                head_size_mib,
                tail_size_mib,
            },
        )
        .await
        .map(|_| Value::Null),
        UiAction::SetWebhooks {
            discord_webhook_url,
            ping_mode,
            ping_id,
        } => {
            validate_discord_webhook_url(&discord_webhook_url).map_err(bad_request)?;
            validate_ping_id(ping_mode, Some(&ping_id)).map_err(bad_request)?;
            exec(
                state,
                ApiRequest::SetWebhookSettings {
                    discord_webhook_url,
                    ping_mode,
                    ping_id: Some(ping_id),
                },
            )
            .await
            .map(|_| Value::Null)
        }
        UiAction::TestWebhook => exec(state, ApiRequest::TriggerWebhookTest)
            .await
            .map(|_| Value::Null),
        UiAction::SetWebUi {
            enabled,
            bind_address,
            port,
            cookie_days,
        } => exec(
            state,
            ApiRequest::SetWebUiSettings {
                enabled,
                bind_address,
                port,
                cookie_days,
            },
        )
        .await
        .map(|_| Value::Null),
        UiAction::ApprovePin { pin } => exec(state, ApiRequest::ApproveWebUiPin { pin })
            .await
            .map(|_| Value::Null),
        UiAction::RevokeSessions => exec(state, ApiRequest::RevokeAllWebUiSessions)
            .await
            .map(|_| Value::Null),
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum UiPreview {
    /// Parses a typed speed.
    Limit { value: String },
    /// Validates draft folder rules and routes sample filenames through them.
    Rules {
        default_download_dir: String,
        rules: Vec<DownloadRoutingRule>,
        #[serde(default)]
        samples: Vec<String>,
    },
    /// Classifies a typed link, resolves its filename, and routes it.
    Download {
        url: String,
        #[serde(default)]
        batch: Option<u32>,
    },
    /// Where a filename would be saved.
    Route { name: String },
    /// What the server says about a link: its filename candidates, size, and
    /// kind, without routing or queueing anything.
    Link { url: String },
    /// Where a filename would be saved, optionally into a chosen folder.
    Destination {
        name: String,
        #[serde(default)]
        directory: Option<String>,
    },
    /// Folders worth offering when choosing where a download goes.
    Directories,
    Webhook {
        discord_webhook_url: String,
        ping_mode: WebhookPingMode,
        ping_id: String,
    },
    WebUi {
        bind_address: String,
        port: u32,
        cookie_days: u32,
    },
}

fn error_text(result: color_eyre::eyre::Result<impl Sized>) -> Option<String> {
    result.err().map(|error| error.to_string())
}

async fn ui_preview(
    State(state): State<SharedDaemonState>,
    headers: HeaderMap,
    jar: CookieJar,
    Json(preview): Json<UiPreview>,
) -> Response {
    if authenticated_api_token(&state, &headers, &jar)
        .await
        .is_none()
    {
        return unauthorized();
    }
    Json(run_preview(&state, preview).await).into_response()
}

fn route_json(snapshot: &Snapshot, name: &str) -> Value {
    route_with(
        &snapshot.routing.default_download_dir,
        &snapshot.routing.rules,
        name,
    )
}

fn route_with(default_dir: &str, rules: &[DownloadRoutingRule], name: &str) -> Value {
    match match_rule(default_dir, rules, name) {
        Ok(route) => json!({
            "name": name,
            "index": route.index,
            "pattern": route.rule.pattern,
            "fallback": route.rule.pattern == "*",
            "destination": route.resolved_directory.join(name).display().to_string(),
        }),
        Err(error) => json!({ "name": name, "error": error.to_string() }),
    }
}

async fn run_preview(state: &SharedDaemonState, preview: UiPreview) -> Value {
    match preview {
        UiPreview::Limit { value } => match units::parse_limit(&value) {
            Ok(bps) => json!({
                "ok": true,
                "bps": bps,
                "canonical": format_limit(bps),
                "label": bps.map(format_bytes_per_sec).unwrap_or_else(|| "Unlimited".into()),
            }),
            Err(error) => json!({ "ok": false, "error": error.to_string() }),
        },
        UiPreview::Rules {
            default_download_dir,
            rules,
            samples,
        } => {
            let rule_errors = rules
                .iter()
                .map(|rule| {
                    error_text(validate_rule(rule, false))
                        .or_else(|| error_text(describe_directory_input(&rule.directory)))
                })
                .collect::<Vec<_>>();
            let directories = rules
                .iter()
                .map(|rule| describe_directory_input(&rule.directory).ok())
                .collect::<Vec<_>>();
            let fallback = describe_directory_input(&default_download_dir);
            // Routing previews skip broken rules so one typo does not hide
            // where everything else would go.
            let valid = rules
                .iter()
                .zip(&rule_errors)
                .filter(|(_, error)| error.is_none())
                .map(|(rule, _)| rule.clone())
                .collect::<Vec<_>>();
            let positions = rule_errors
                .iter()
                .enumerate()
                .filter(|(_, error)| error.is_none())
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            let samples = samples
                .iter()
                .filter(|sample| !sample.trim().is_empty())
                .map(|sample| {
                    let mut routed = route_with(&default_download_dir, &valid, sample);
                    if let Some(index) = routed["index"].as_u64() {
                        routed["index"] = json!(
                            positions
                                .get(index as usize)
                                .copied()
                                .unwrap_or(rules.len())
                        );
                    }
                    routed
                })
                .collect::<Vec<_>>();
            json!({
                "rule_errors": rule_errors,
                "directories": directories,
                "fallback": match fallback {
                    Ok(text) => json!({ "text": text }),
                    Err(error) => json!({ "error": error.to_string() }),
                },
                "samples": samples,
            })
        }
        UiPreview::Download { url, batch } => {
            if url.trim().is_empty() {
                return json!({ "ok": false, "empty": true });
            }
            let snapshot = state.snapshot().await;
            match prepare_download_submission(state, &url, batch).await {
                Ok(PreparedDownloadSubmission::Queue(queued)) => {
                    let kind = if queued.url.starts_with("magnet:") {
                        "magnet"
                    } else {
                        "link"
                    };
                    json!({
                        "ok": true,
                        "kind": kind,
                        "needs_filename": false,
                        "display_name": queued.display_name,
                        "final_url": queued.final_url,
                        "route": route_json(&snapshot, &queued.display_name),
                    })
                }
                Ok(PreparedDownloadSubmission::Prompt {
                    url_filename,
                    remote_label,
                    remote_filename,
                    final_url,
                    ..
                }) => json!({
                    "ok": true,
                    "kind": "link",
                    "needs_filename": true,
                    "display_name": remote_filename,
                    "final_url": final_url,
                    "choices": [
                        { "label": remote_label, "name": remote_filename, "route": route_json(&snapshot, &remote_filename) },
                        { "label": "from URL", "name": url_filename, "route": route_json(&snapshot, &url_filename) },
                    ],
                    "route": route_json(&snapshot, &remote_filename),
                }),
                Err(error) => json!({ "ok": false, "error": error.message }),
            }
        }
        UiPreview::Route { name } => route_json(&state.snapshot().await, &name),
        UiPreview::Link { url } => link_json(state, &url).await,
        UiPreview::Destination { name, directory } => {
            destination_json(&state.snapshot().await, &name, directory.as_deref())
        }
        UiPreview::Directories => directories_json(&state.snapshot().await),
        UiPreview::Webhook {
            discord_webhook_url,
            ping_mode,
            ping_id,
        } => json!({
            "url_error": error_text(validate_discord_webhook_url(&discord_webhook_url)),
            "ping_error": error_text(validate_ping_id(ping_mode, Some(&ping_id))),
        }),
        UiPreview::WebUi {
            bind_address,
            port,
            cookie_days,
        } => json!({
            "bind_error": error_text(validate_bind_address(&bind_address)),
            "port_error": (!(1..=65535).contains(&port)).then_some("port must be between 1 and 65535"),
            "cookie_error": error_text(validate_cookie_days(cookie_days)),
            "url": super::format_listener_url(bind_address.trim(), port.clamp(1, 65535) as u16),
        }),
    }
}

async fn link_json(state: &SharedDaemonState, url: &str) -> Value {
    let url = url.trim();
    let kind = match classify_download_uri(url) {
        Ok(kind) => kind,
        Err(error) => return json!({ "ok": false, "error": error.to_string() }),
    };
    if matches!(kind, DownloadUriKind::Magnet) {
        return json!({
            "ok": true,
            "kind": "magnet",
            "remote_filename": magnet_display_name(url),
        });
    }
    match state
        .execute(ApiRequest::ResolveHttpUrl { url: url.into() })
        .await
    {
        Ok(reply) => match reply.payload {
            Some(ApiPayload::ResolvedHttpUrl(resolved)) => json!({
                "ok": true,
                "kind": if resolved.is_torrent { "torrent" } else { "link" },
                "url_filename": resolved.url_filename,
                "remote_filename": resolved.remote_filename,
                "redirect_filename": resolved.redirect_filename,
                "final_url": resolved.final_url,
                "total_bytes": resolved.total_bytes,
                "content_type": resolved.content_type,
            }),
            _ => json!({ "ok": true, "kind": "link", "unresolved": true }),
        },
        // The link may still download; aria2 retries what a probe cannot.
        Err(error) => json!({
            "ok": true,
            "kind": "link",
            "unresolved": true,
            "warning": error.to_string(),
        }),
    }
}

fn destination_json(snapshot: &Snapshot, name: &str, directory: Option<&str>) -> Value {
    let name = name.trim();
    let name_error = error_text(validate_download_filename(name));
    let directory = directory.map(str::trim).filter(|value| !value.is_empty());
    let Some(directory) = directory else {
        let mut routed = route_json(snapshot, if name.is_empty() { "download" } else { name });
        if let Some(object) = routed.as_object_mut() {
            if let Some(path) = object.get("destination").and_then(Value::as_str) {
                let folder = std::path::Path::new(path)
                    .parent()
                    .map(|parent| parent.display().to_string())
                    .unwrap_or_default();
                object.insert("directory".into(), json!(folder));
            }
            object.insert("overridden".into(), json!(false));
            object.insert("name_error".into(), json!(name_error));
        }
        return routed;
    };
    match validate_directory_input(directory) {
        Ok(path) => json!({
            "name": name,
            "overridden": true,
            "directory": path.display().to_string(),
            "exists": path.is_dir(),
            "destination": path.join(name).display().to_string(),
            "name_error": name_error,
        }),
        Err(error) => json!({
            "name": name,
            "overridden": true,
            "error": error.to_string(),
            "name_error": name_error,
        }),
    }
}

fn directories_json(snapshot: &Snapshot) -> Value {
    let mut seen = std::collections::HashSet::new();
    let mut entries = Vec::new();
    let mut push = |path: String, source: &str| {
        if !path.is_empty() && seen.insert(path.clone()) {
            entries.push(json!({ "path": path, "source": source }));
        }
    };
    push(
        expand_home(&snapshot.routing.default_download_dir)
            .display()
            .to_string(),
        "default",
    );
    for rule in &snapshot.routing.rules {
        push(expand_home(&rule.directory).display().to_string(), "rule");
    }
    let recent = snapshot
        .current_downloads
        .iter()
        .chain(snapshot.history_downloads.iter())
        .filter_map(|item| item.primary_path.as_deref())
        .filter_map(|path| std::path::Path::new(path).parent())
        .map(|parent| parent.display().to_string())
        .take(40);
    for path in recent {
        push(path, "recent");
    }
    json!({
        "default": expand_home(&snapshot.routing.default_download_dir).display().to_string(),
        "directories": entries.into_iter().take(16).collect::<Vec<_>>(),
    })
}

/// The scheduled-ETA projection behind one download's details.
async fn ui_download_detail(
    State(state): State<SharedDaemonState>,
    headers: HeaderMap,
    jar: CookieJar,
    Path(gid): Path<String>,
) -> Response {
    if authenticated_api_token(&state, &headers, &jar)
        .await
        .is_none()
    {
        return unauthorized();
    }
    let snapshot = state.snapshot().await;
    let Some(item) = snapshot
        .current_downloads
        .iter()
        .find(|item| item.gid == gid)
    else {
        return Json(json!({ "projection": null })).into_response();
    };
    let now = Local::now();
    let projection = project_scheduled_eta(now, &snapshot, item).map(|projection| {
        let phases = projection
            .phases
            .iter()
            .map(|phase| {
                let (end, peer) = match &phase.end {
                    ProjectionPhaseEnd::HourBoundary => ("schedule", None),
                    ProjectionPhaseEnd::PeerCompleted { name } => ("peer", Some(name.clone())),
                    ProjectionPhaseEnd::SelectedCompleted => ("done", None),
                };
                json!({
                    "start": phase.start_offset_seconds,
                    "duration": phase.duration_seconds,
                    "speed": phase.projected_item_speed_bps,
                    "aggregate": phase.projected_aggregate_speed_bps,
                    "peer_count": phase.peer_count,
                    "peer_names": phase.peer_names,
                    "end": end,
                    "finished_peer": peer,
                })
            })
            .collect::<Vec<_>>();
        json!({
            "eta": projection.eta_seconds,
            "speed_now": projection.projected_now_speed_bps,
            "phase_count": projection.phase_count,
            "phases": phases,
        })
    });
    let held = item.queue_held || item.status == DownloadStatus::Paused;
    Json(json!({ "projection": projection, "held": held })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_asset_is_served_under_the_versioned_prefix() {
        let index = render_index();
        assert!(index.contains(&format!("{}/app.js", asset_prefix())));
        assert!(index.contains(&format!("{}/vendor/preact.js", asset_prefix())));
        assert!(!index.contains("__ASSETS__"));
        for asset in ASSETS {
            assert!(!asset.body.is_empty(), "{} is empty", asset.path);
        }
    }

    #[test]
    fn state_json_adds_eta_and_clock() {
        let snapshot = Snapshot::empty(
            "socket".into(),
            "state".into(),
            "config".into(),
            "binary".into(),
            "build".into(),
        );
        let value = state_json(&snapshot);
        assert!(value["clock"]["hour"].is_u64());
        assert!(value["eta"].is_object());
        assert_eq!(
            value["scheduler"]["weekly_limits_bps"]
                .as_array()
                .unwrap()
                .len(),
            7
        );
    }
}
