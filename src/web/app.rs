//! The browser app: static assets, the state it renders, the live state
//! stream, requests, and side-effect-free previews.

use std::{collections::HashMap, convert::Infallible, sync::LazyLock};

use axum::{
    Extension, Json, Router,
    extract::{Path, Query, State},
    http::{StatusCode, header},
    response::{
        Html, IntoResponse, Redirect, Response,
        sse::{Event, KeepAlive, Sse},
    },
    routing::{get, post},
};
use chrono::{Datelike, Local, Timelike};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    WebState, access, local_url, pairing,
    stream::{DeltaStream, Message},
    validate_bind_address,
};
use crate::{
    api::{ApiError, DownloadStatus, ErrorCode, Request, SharedSchedule, Snapshot, WebClient},
    eta::{ProjectionPhaseEnd, project_scheduled_eta},
    links, routing,
    routing::RoutingRule,
    units, webhook,
    webhook::PingMode,
};

/// Paths the app owns; each serves the app shell and routes client-side.
const APP_PATHS: [&str; 7] = [
    "/current",
    "/history",
    "/scheduler",
    "/torrents",
    "/routing",
    "/webhooks",
    "/web-ui",
];

struct Asset {
    path: &'static str,
    body: &'static str,
}

macro_rules! assets {
    ($($path:literal),* $(,)?) => {
        &[$(Asset { path: $path, body: include_str!(concat!("ui/", $path)) }),*]
    };
}

const INDEX_HTML: &str = include_str!("ui/index.html");
const ASSETS: &[Asset] = assets![
    "styles.css",
    "app.js",
    "lib.js",
    "components.js",
    "downloads.js",
    "activity.js",
    "speed.js",
    "settings.js",
    "torrents.js",
    "add.js",
    "files.js",
    "qbt-settings.js",
    "vendor/preact.js",
    "vendor/hooks.js",
    "vendor/htm.js",
];

/// A content hash of every asset, so asset URLs can be cached forever and
/// still change whenever the binary ships different files.
static ASSET_VERSION: LazyLock<String> = LazyLock::new(|| {
    let mut hasher = Sha256::new();
    for asset in ASSETS {
        hasher.update(asset.path.as_bytes());
        hasher.update(asset.body.as_bytes());
    }
    hasher.finalize()[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
});

fn asset_prefix() -> String {
    format!("/assets/{}", *ASSET_VERSION)
}

pub fn routes() -> Router<WebState> {
    let mut router = Router::new()
        .route("/", get(|| async { Redirect::to("/current") }))
        .route("/assets/{version}/{*path}", get(asset))
        .route("/api/whoami", get(whoami))
        .route("/api/state", get(state))
        .route("/api/schedule", get(schedule))
        .route("/api/events", get(events))
        .route("/api/request", post(request))
        .route("/api/preview", post(preview))
        .route("/api/downloads/{gid}/projection", get(projection));
    for path in APP_PATHS {
        router = router.route(path, get(app_shell));
    }
    router
}

async fn asset(Path((version, path)): Path<(String, String)>) -> Response {
    let Some(asset) = ASSETS.iter().find(|asset| asset.path == path) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let mime = if path.ends_with(".css") {
        "text/css; charset=utf-8"
    } else {
        "text/javascript; charset=utf-8"
    };
    let cache = if version == *ASSET_VERSION {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [(header::CONTENT_TYPE, mime), (header::CACHE_CONTROL, cache)],
        asset.body,
    )
        .into_response()
}

async fn app_shell() -> Response {
    let html = INDEX_HTML.replace("__ASSETS__", &asset_prefix());
    ([(header::CACHE_CONTROL, "no-cache")], Html(html)).into_response()
}

async fn whoami(Extension(client): Extension<WebClient>) -> Json<WebClient> {
    Json(client)
}

/// Seconds left per gid, following the schedule and the queue.
pub(super) fn eta_seconds(snapshot: &Snapshot) -> HashMap<&str, u64> {
    let now = Local::now();
    snapshot
        .current_downloads
        .iter()
        .filter(|item| item.total_bytes > 0)
        .filter_map(|item| {
            project_scheduled_eta(now, snapshot, item)
                .map(|projection| projection.eta_seconds)
                .or(item.eta_seconds)
                .map(|eta| (item.gid.as_str(), eta))
        })
        .collect()
}

/// Add what the client cannot work out itself to a serialized snapshot.
pub(super) fn describe(value: &mut Value, eta: HashMap<&str, u64>, client: &WebClient) {
    let now = Local::now();
    value["eta"] = json!(eta);
    value["clock"] = json!({
        "weekday": now.weekday().num_days_from_monday(),
        "hour": now.hour(),
        "minute": now.minute(),
    });
    value["client"] = json!(client);
}

fn state_json(snapshot: &Snapshot, client: &WebClient) -> Value {
    let mut value = json!(snapshot);
    describe(&mut value, eta_seconds(snapshot), client);
    value
}

/// This machine's schedule, for others to copy or follow.
async fn schedule(State(web): State<WebState>) -> Json<SharedSchedule> {
    Json(SharedSchedule::of(&web.handle.snapshot()))
}

async fn state(
    State(web): State<WebState>,
    Extension(client): Extension<WebClient>,
) -> Json<Value> {
    Json(state_json(&web.handle.snapshot(), &client))
}

#[derive(Debug, Default, Deserialize)]
struct EventsQuery {
    /// Send changes rather than the whole state each time; see [`stream`].
    #[serde(default)]
    delta: bool,
    /// The `history_id` the client still holds.
    history: Option<String>,
}

fn delta_events(web: WebState, client: WebClient, known_history: Option<String>) -> Response {
    let start = (
        web.handle.subscribe(),
        DeltaStream::new(client, known_history),
    );
    let stream = futures::stream::unfold(start, |(mut snapshots, mut deltas)| async move {
        loop {
            if deltas.is_started() {
                snapshots.changed().await.ok()?;
            }
            let snapshot = snapshots.borrow_and_update().clone();
            let event = match deltas.next(&snapshot) {
                Some(Message::Full(body)) => Event::default().data(body),
                Some(Message::Delta(body)) => Event::default().event("delta").data(body),
                None => continue,
            };
            return Some((Ok::<_, Infallible>(event), (snapshots, deltas)));
        }
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

/// Server-sent events carrying the full state whenever it changes.
async fn events(
    State(web): State<WebState>,
    Query(query): Query<EventsQuery>,
    Extension(client): Extension<WebClient>,
) -> Response {
    if query.delta {
        return delta_events(web, client, query.history);
    }
    let snapshots = web.handle.subscribe();
    let stream = futures::stream::unfold((snapshots, true), move |(mut snapshots, first)| {
        let client = client.clone();
        async move {
            if !first {
                snapshots.changed().await.ok()?;
            }
            let body = state_json(&snapshots.borrow_and_update(), &client).to_string();
            Some((
                Ok::<_, Infallible>(Event::default().data(body)),
                (snapshots, false),
            ))
        }
    });
    Sse::new(stream)
        .keep_alive(KeepAlive::default())
        .into_response()
}

fn error_response(error: ApiError) -> Response {
    let status = match error.code {
        ErrorCode::InvalidInput => StatusCode::BAD_REQUEST,
        ErrorCode::NotFound => StatusCode::NOT_FOUND,
        ErrorCode::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::Forbidden => StatusCode::FORBIDDEN,
        ErrorCode::Internal => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({ "ok": false, "error": error }))).into_response()
}

#[derive(Debug, Default, Deserialize)]
struct RequestQuery {
    /// Leave the state out of the reply, for clients following the stream.
    #[serde(default)]
    brief: bool,
}

async fn request(
    State(web): State<WebState>,
    Query(query): Query<RequestQuery>,
    Extension(client): Extension<WebClient>,
    Json(request): Json<Request>,
) -> Response {
    if matches!(request, Request::Subscribe) {
        return error_response(ApiError::invalid("use GET /api/events to follow changes"));
    }
    match web.handle.request(request).await {
        Ok(payload) => {
            let mut reply = json!({ "ok": true, "payload": payload });
            if !query.brief {
                reply["state"] = state_json(&web.handle.snapshot(), &client);
            }
            Json(reply).into_response()
        }
        Err(error) => error_response(error),
    }
}

/* ------------------------------------------------------------------------ */
/* Previews                                                                 */
/* ------------------------------------------------------------------------ */

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Preview {
    /// Parse a typed speed.
    Limit { value: String },
    /// Validate draft folder rules and route sample names through them.
    Rules {
        default_download_dir: String,
        rules: Vec<RoutingRule>,
        #[serde(default)]
        samples: Vec<String>,
    },
    /// What the server says about a link.
    Link { url: String },
    /// Where a file name would be saved, optionally into a chosen folder.
    Destination {
        name: String,
        #[serde(default)]
        directory: Option<String>,
    },
    /// The routes a phone can be paired over, with their QR codes.
    Pairing,
    /// Folders worth offering when choosing where a download goes.
    Directories,
    Webhook {
        discord_webhook_url: String,
        ping_mode: PingMode,
        #[serde(default)]
        ping_id: String,
    },
    WebUi {
        bind_address: String,
        port: u32,
        #[serde(default)]
        trusted_networks: Vec<String>,
        #[serde(default)]
        allowed_hosts: Vec<String>,
    },
}

fn error_text<T>(result: color_eyre::Result<T>) -> Option<String> {
    result.err().map(|error| error.to_string())
}

async fn preview(State(web): State<WebState>, Json(preview): Json<Preview>) -> Json<Value> {
    let snapshot = web.handle.snapshot();
    Json(match preview {
        Preview::Limit { value } => match units::parse_limit(&value) {
            Ok(bps) => json!({
                "ok": true,
                "bps": bps,
                "canonical": units::format_limit(bps),
                "label": bps.map_or_else(|| "Unlimited".into(), units::format_bytes_per_sec),
            }),
            Err(error) => json!({ "ok": false, "error": error.to_string() }),
        },
        Preview::Rules {
            default_download_dir,
            rules,
            samples,
        } => rules_preview(&default_download_dir, &rules, &samples),
        Preview::Link { url } => match web.handle.resolve(&url).await {
            Ok(resolved) => json!({ "ok": true, "resolved": resolved }),
            Err(error) => json!({ "ok": false, "error": error.message }),
        },
        Preview::Destination { name, directory } => {
            destination_preview(&snapshot, &name, directory.as_deref())
        }
        Preview::Directories => directories_preview(&snapshot),
        Preview::Pairing => pairing_preview(&snapshot),
        Preview::Webhook {
            discord_webhook_url,
            ping_mode,
            ping_id,
        } => json!({
            "url_error": error_text(webhook::validate_url(&discord_webhook_url)),
            "ping_error": error_text(webhook::validate_ping_id(ping_mode, &ping_id)),
        }),
        Preview::WebUi {
            bind_address,
            port,
            trusted_networks,
            allowed_hosts,
        } => {
            let bind = validate_bind_address(&bind_address);
            let port_ok = (1..=65535).contains(&port);
            json!({
                "bind_error": error_text(validate_bind_address(&bind_address)),
                "port_error": (!port_ok).then_some("port must be between 1 and 65535"),
                "network_errors": trusted_networks
                    .iter()
                    .map(|network| error_text(access::parse_network(network)))
                    .collect::<Vec<_>>(),
                "host_errors": allowed_hosts
                    .iter()
                    .map(|host| error_text(access::validate_host(host)))
                    .collect::<Vec<_>>(),
                "url": match bind {
                    Ok(bind) if port_ok => Some(local_url(bind, port as u16)),
                    _ => None,
                },
            })
        }
    })
}

fn rules_preview(default_dir: &str, rules: &[RoutingRule], samples: &[String]) -> Value {
    let rule_errors = rules
        .iter()
        .map(|rule| error_text(routing::validate_rule(rule)))
        .collect::<Vec<_>>();
    let describe = |input: &str| {
        routing::validate_directory(input).map(|path| {
            if path.exists() {
                format!("Folder exists: {}", path.display())
            } else {
                format!("Will be created: {}", path.display())
            }
        })
    };
    // Route through the valid rules only, so one typo does not hide where
    // everything else would go; indexes still refer to the draft list.
    let valid = rules
        .iter()
        .zip(&rule_errors)
        .enumerate()
        .filter(|(_, (_, error))| error.is_none())
        .map(|(index, (rule, _))| (index, rule.clone()))
        .collect::<Vec<_>>();
    let valid_rules = valid
        .iter()
        .map(|(_, rule)| rule.clone())
        .collect::<Vec<_>>();
    let samples = samples
        .iter()
        .map(|name| name.trim())
        .filter(|name| !name.is_empty())
        .map(|name| {
            let route = routing::route(default_dir, &valid_rules, name);
            json!({
                "name": name,
                "rule": route.rule.map(|index| valid[index].0),
                "destination": route.directory.join(name).display().to_string(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "rule_errors": rule_errors,
        "directories": rules.iter().map(|rule| describe(&rule.directory).ok()).collect::<Vec<_>>(),
        "fallback": match describe(default_dir) {
            Ok(text) => json!({ "text": text }),
            Err(error) => json!({ "error": error.to_string() }),
        },
        "samples": samples,
    })
}

fn destination_preview(snapshot: &Snapshot, name: &str, directory: Option<&str>) -> Value {
    let name = name.trim();
    let name_error = error_text(links::validate_filename(name));
    let routed_name = if name.is_empty() { "download" } else { name };
    let directory = directory.map(str::trim).filter(|value| !value.is_empty());
    let (folder, rule, error) = match directory {
        Some(directory) => match routing::validate_directory(directory) {
            Ok(path) => (Some(path), None, None),
            Err(error) => (None, None, Some(error.to_string())),
        },
        None => {
            let route = routing::route(
                &snapshot.routing.default_download_dir,
                &snapshot.routing.rules,
                routed_name,
            );
            (Some(route.directory), route.rule, None)
        }
    };
    json!({
        "name": name,
        "overridden": directory.is_some(),
        "rule": rule,
        "directory": folder.as_ref().map(|path| path.display().to_string()),
        "exists": folder.as_ref().is_some_and(|path| path.is_dir()),
        "destination": folder.as_ref().map(|path| path.join(routed_name).display().to_string()),
        "error": error,
        "name_error": name_error,
    })
}

fn pairing_preview(snapshot: &Snapshot) -> Value {
    let routes = pairing::routes(&snapshot.web_ui)
        .into_iter()
        .map(|route| {
            let modules = route
                .link
                .as_deref()
                .and_then(|link| pairing::qr(link).ok());
            let mut value = json!(route);
            value["label"] = json!(route.via.label());
            value["qr"] = json!(modules.map(|modules| json!({
                "size": modules.len(),
                "path": pairing::qr_svg_path(&modules),
            })));
            value
        })
        .collect::<Vec<_>>();
    json!({ "routes": routes })
}

fn directories_preview(snapshot: &Snapshot) -> Value {
    let default = routing::expand_home(&snapshot.routing.default_download_dir)
        .display()
        .to_string();
    let mut seen = std::collections::HashSet::new();
    let mut entries = Vec::new();
    let mut push = |path: String, source: &str| {
        if !path.is_empty() && seen.insert(path.clone()) {
            entries.push(json!({ "path": path, "source": source }));
        }
    };
    push(default.clone(), "default");
    for rule in &snapshot.routing.rules {
        push(
            routing::expand_home(&rule.directory).display().to_string(),
            "rule",
        );
    }
    snapshot
        .current_downloads
        .iter()
        .chain(&snapshot.history_downloads)
        .filter(|item| !item.is_torrent())
        .filter_map(|item| std::path::Path::new(item.primary_path.as_deref()?).parent())
        .take(40)
        .for_each(|parent| push(parent.display().to_string(), "recent"));
    entries.truncate(16);
    let qbt = &snapshot.qbittorrent;
    json!({
        "default": default,
        "directories": entries,
        "qbittorrent": {
            "link": qbt.link,
            "error": qbt.error,
            "takes_torrents": qbt.takes_torrents,
            "vpn": qbt.network.vpn.then_some(&qbt.network.interface),
            "default_save_path": qbt.default_save_path,
            "categories": qbt.categories,
            "tags": qbt.tags,
        },
    })
}

/* ------------------------------------------------------------------------ */
/* ETA projection                                                           */
/* ------------------------------------------------------------------------ */

async fn projection(State(web): State<WebState>, Path(gid): Path<String>) -> Json<Value> {
    let snapshot = web.handle.snapshot();
    let Some(item) = snapshot
        .current_downloads
        .iter()
        .find(|item| item.gid == gid)
    else {
        return Json(json!({ "projection": null, "held": false }));
    };
    let projection = project_scheduled_eta(Local::now(), &snapshot, item).map(|projection| {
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
    Json(json!({ "projection": projection, "held": held }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ClientKind;

    #[test]
    fn every_asset_is_served_under_the_versioned_prefix() {
        let index = INDEX_HTML.replace("__ASSETS__", &asset_prefix());
        for asset in ASSETS {
            assert!(!asset.body.is_empty(), "{} is empty", asset.path);
        }
        assert!(index.contains(&format!("{}/app.js", asset_prefix())));
        assert!(!index.contains("__ASSETS__"));
    }

    #[test]
    fn state_json_adds_eta_clock_and_client() {
        let client = WebClient {
            ip: "127.0.0.1".into(),
            kind: ClientKind::Local,
            device: None,
            user: None,
            last_seen_unix: 0,
        };
        let value = state_json(&Snapshot::default(), &client);
        assert!(value["clock"]["hour"].is_u64());
        assert!(value["eta"].is_object());
        assert_eq!(value["client"]["kind"], "local");
    }

    #[test]
    fn rule_preview_indexes_refer_to_the_draft() {
        let tmp = std::env::temp_dir().display().to_string();
        let rules = vec![
            RoutingRule {
                pattern: r"\.(mkv".into(),
                directory: tmp.clone(),
            },
            RoutingRule {
                pattern: r"\.iso$".into(),
                directory: tmp.clone(),
            },
        ];
        let value = rules_preview(&tmp, &rules, &["show.mkv".into(), "disk.iso".into()]);
        assert!(value["rule_errors"][0].is_string());
        assert!(value["rule_errors"][1].is_null());
        assert!(value["samples"][0]["rule"].is_null());
        assert_eq!(value["samples"][1]["rule"], 1);
    }
}
