//! The one client for a daemon, used by the TUI, CLI, and startup checks. It
//! reaches this machine's daemon over its Unix socket, and other servers over
//! the web UI's HTTP API.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::mpsc,
    time::timeout,
};

use crate::{
    api::{ApiError, Envelope, Payload, Request, Response, Snapshot},
    links,
    routing::expand_home,
    servers::Server,
};

/// The server sends a sign of life every 15 seconds.
const STREAM_SILENCE: Duration = Duration::from_secs(40);

#[derive(Debug, Clone)]
pub struct DaemonClient {
    target: Target,
    timeout: Duration,
}

#[derive(Debug, Clone)]
enum Target {
    Socket(PathBuf),
    Server {
        server: Server,
        http: reqwest::Client,
    },
}

/// A successful reply.
#[derive(Debug, Clone)]
pub struct Reply {
    pub payload: Option<Payload>,
    pub snapshot: Option<Snapshot>,
}

impl DaemonClient {
    pub fn new(socket: impl Into<PathBuf>, timeout: Duration) -> Self {
        Self {
            target: Target::Socket(socket.into()),
            timeout,
        }
    }

    pub fn remote(server: Server, timeout: Duration) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(6))
            .build()
            .expect("an HTTP client with default TLS settings always builds");
        Self {
            target: Target::Server { server, http },
            timeout,
        }
    }

    /// The socket, unless this talks to another server.
    pub fn socket(&self) -> Option<&Path> {
        match &self.target {
            Target::Socket(path) => Some(path),
            Target::Server { .. } => None,
        }
    }

    /// Where the daemon is, for messages.
    pub fn place(&self) -> String {
        match &self.target {
            Target::Socket(path) => path.display().to_string(),
            Target::Server { server, .. } => server.url.clone(),
        }
    }

    async fn connect(&self, socket: &Path) -> Result<UnixStream, ApiError> {
        match timeout(self.timeout, UnixStream::connect(socket)).await {
            Ok(Ok(stream)) => Ok(stream),
            Ok(Err(error)) => Err(ApiError::unavailable(format!(
                "cannot reach the AriaTUI daemon at {}: {error}",
                socket.display()
            ))),
            Err(_) => Err(ApiError::unavailable(format!(
                "timed out connecting to the AriaTUI daemon at {}",
                socket.display()
            ))),
        }
    }

    /// Send one request. The write half is returned so the caller keeps the
    /// connection fully open for as long as it reads replies.
    async fn send(
        &self,
        socket: &Path,
        request: Request,
    ) -> Result<(Lines<BufReader<OwnedReadHalf>>, OwnedWriteHalf), ApiError> {
        let stream = self.connect(socket).await?;
        let (reader, mut writer) = stream.into_split();
        let mut line = serde_json::to_vec(&Envelope {
            id: format!("{}", std::process::id()),
            request,
        })
        .map_err(|error| ApiError::invalid(error.to_string()))?;
        line.push(b'\n');
        writer
            .write_all(&line)
            .await
            .map_err(|error| ApiError::unavailable(format!("daemon connection failed: {error}")))?;
        Ok((BufReader::new(reader).lines(), writer))
    }

    pub async fn request(&self, request: Request) -> Result<Reply, ApiError> {
        let request = attach_torrent(request).await?;
        let socket = match &self.target {
            Target::Socket(socket) => socket,
            Target::Server { server, http } => {
                return ask_server(server, http, self.timeout, &request).await;
            }
        };
        let (mut lines, _writer) = self.send(socket, request).await?;
        let line = match timeout(self.timeout, lines.next_line()).await {
            Ok(Ok(Some(line))) => line,
            Ok(Ok(None)) => return Err(ApiError::unavailable("the daemon closed the connection")),
            Ok(Err(error)) => {
                return Err(ApiError::unavailable(format!(
                    "daemon connection failed: {error}"
                )));
            }
            Err(_) => return Err(ApiError::unavailable("timed out waiting for the daemon")),
        };
        decode(&line)
    }

    pub async fn snapshot(&self) -> Result<Snapshot, ApiError> {
        self.request(Request::GetSnapshot)
            .await?
            .snapshot
            .ok_or_else(|| ApiError::unavailable("the daemon returned no snapshot"))
    }

    /// Stream snapshots as they change. The channel closes when the daemon
    /// goes away; reconnecting is up to the caller.
    pub async fn subscribe(&self) -> Result<mpsc::Receiver<Snapshot>, ApiError> {
        let (tx, rx) = mpsc::channel(4);
        let socket = match &self.target {
            Target::Socket(socket) => socket,
            Target::Server { server, http } => {
                let request = http
                    .get(format!("{}/api/events?delta=true", server.url))
                    .header("accept", "text/event-stream");
                let response = checked(server, request.send().await).await?;
                tokio::spawn(follow(response, tx));
                return Ok(rx);
            }
        };
        let (mut lines, writer) = self.send(socket, Request::Subscribe).await?;
        tokio::spawn(async move {
            let _writer = writer;
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(Reply {
                    snapshot: Some(snapshot),
                    ..
                }) = decode(&line)
                else {
                    break;
                };
                if tx.send(snapshot).await.is_err() {
                    break;
                }
            }
        });
        Ok(rx)
    }
}

/* ------------------------------------------------------------------------ */
/* Other servers                                                            */
/* ------------------------------------------------------------------------ */

async fn ask_server(
    server: &Server,
    http: &reqwest::Client,
    limit: Duration,
    request: &Request,
) -> Result<Reply, ApiError> {
    #[derive(Deserialize)]
    struct Answer {
        payload: Option<Payload>,
        state: Option<Snapshot>,
    }
    let strange = |_| {
        ApiError::unavailable(format!(
            "{} sent a reply this version doesn't understand; is it a different AriaTUI version?",
            server.name
        ))
    };
    if matches!(request, Request::GetSnapshot) {
        let sent = http.get(format!("{}/api/state", server.url));
        let response = checked(server, sent.timeout(limit).send().await).await?;
        return Ok(Reply {
            payload: None,
            snapshot: Some(response.json().await.map_err(strange)?),
        });
    }
    // Only what changes something needs the new state back.
    let brief = !request.is_mutation();
    let sent = http
        .post(format!("{}/api/request?brief={brief}", server.url))
        .json(request)
        .timeout(limit);
    let response = checked(server, sent.send().await).await?;
    let answer: Answer = response.json().await.map_err(strange)?;
    Ok(Reply {
        payload: answer.payload,
        snapshot: answer.state,
    })
}

/// The response if it is a good one, or why not.
async fn checked(
    server: &Server,
    result: reqwest::Result<reqwest::Response>,
) -> Result<reqwest::Response, ApiError> {
    #[derive(Deserialize)]
    struct Failure {
        error: ApiError,
    }
    let response = result.map_err(|error| {
        ApiError::unavailable(if error.is_timeout() {
            format!("{} took too long to answer", server.name)
        } else {
            format!("can't reach {} at {}", server.name, server.url)
        })
    })?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let body = response.bytes().await.unwrap_or_default();
    Err(match serde_json::from_slice::<Failure>(&body) {
        Ok(failure) => failure.error,
        Err(_) => ApiError::unavailable(format!("{} answered {status}", server.name)),
    })
}

/// Turn the server's event stream back into whole snapshots.
async fn follow(mut response: reqwest::Response, snapshots: mpsc::Sender<Snapshot>) {
    let mut state = Map::new();
    let mut buffer = Vec::new();
    let mut searched = 0;
    while let Ok(Ok(Some(chunk))) = timeout(STREAM_SILENCE, response.chunk()).await {
        buffer.extend_from_slice(&chunk);
        // An event ends with an empty line, and its JSON is on one line.
        while let Some(end) = find(&buffer[searched..], b"\n\n") {
            let event = buffer.drain(..searched + end + 2).collect::<Vec<_>>();
            searched = 0;
            let mut delta = false;
            let mut data = None;
            for line in event.split(|byte| *byte == b'\n') {
                if let Some(name) = line.strip_prefix(b"event:") {
                    delta = name.trim_ascii() == b"delta";
                } else if let Some(body) = line.strip_prefix(b"data:") {
                    data = serde_json::from_slice::<Map<String, Value>>(body).ok();
                }
            }
            let Some(data) = data else { continue };
            if delta {
                merge(&mut state, data);
            } else {
                state = data;
            }
            let Ok(snapshot) = Snapshot::deserialize(Value::Object(state.clone())) else {
                return;
            };
            if snapshots.send(snapshot).await.is_err() {
                return;
            }
        }
        searched = buffer.len().saturating_sub(1);
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// Apply one `delta` event; see `web/stream.rs` for what it holds.
fn merge(state: &mut Map<String, Value>, delta: Map<String, Value>) {
    for (key, value) in delta {
        let Some(list) = key.strip_suffix("_delta") else {
            state.insert(key, value);
            continue;
        };
        let id = if list == "qbt_torrents" {
            "hash"
        } else {
            "gid"
        };
        let Some(Value::Array(old)) = state.remove(list) else {
            continue;
        };
        let name = |item: &Value| item[id].as_str().unwrap_or_default().to_string();
        let mut order = old.iter().map(name).collect::<Vec<_>>();
        let mut items = old
            .into_iter()
            .map(|item| (name(&item), item))
            .collect::<std::collections::HashMap<_, _>>();
        for change in value["changed"].as_array().into_iter().flatten() {
            // A torrent brings only the fields that changed.
            match (items.get_mut(&name(change)), change) {
                (Some(Value::Object(item)), Value::Object(fields)) => {
                    item.extend(fields.clone());
                }
                _ => {
                    items.insert(name(change), change.clone());
                }
            }
        }
        if let Some(new) = value["order"].as_array() {
            order = new
                .iter()
                .filter_map(|id| id.as_str().map(str::to_string))
                .collect();
        }
        let items = order.iter().filter_map(|id| items.remove(id)).collect();
        state.insert(list.to_string(), Value::Array(items));
    }
}

/// Read a `.torrent` file named instead of a link. The daemon may not be able
/// to, and relative paths only mean something here.
async fn attach_torrent(mut request: Request) -> Result<Request, ApiError> {
    let (url, file) = match &mut request {
        Request::AddDownload(add) => (&mut add.url, &mut add.torrent_file),
        Request::InspectTorrent { url, file } => (url, file),
        _ => return Ok(request),
    };
    if file.is_none() && links::is_torrent_path(url) {
        let path = expand_home(url.trim());
        let bytes = tokio::fs::read(&path).await.map_err(|error| {
            ApiError::invalid(format!("can't read {}: {error}", path.display()))
        })?;
        *file = Some(BASE64.encode(bytes));
        url.clear();
    }
    Ok(request)
}

fn decode(line: &str) -> std::result::Result<Reply, ApiError> {
    let response: Response = serde_json::from_str(line).map_err(|error| {
        ApiError::unavailable(format!(
            "unexpected daemon reply ({error}); is the daemon from a different AriaTUI version?"
        ))
    })?;
    if response.ok {
        Ok(Reply {
            payload: response.payload,
            snapshot: response.snapshot,
        })
    } else {
        Err(response
            .error
            .unwrap_or_else(|| ApiError::unavailable("the daemon reported an unknown error")))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn deltas_rebuild_the_whole_state() {
        let object = |value: Value| value.as_object().unwrap().clone();
        let mut state = object(json!({
            "global": { "num_active": 1 },
            "current_downloads": [{ "gid": "a", "name": "A" }, { "gid": "b", "name": "B" }],
            "qbt_torrents": [{ "hash": "x", "name": "X", "seeds": 1 }],
        }));
        merge(
            &mut state,
            object(json!({
                "global": { "num_active": 2 },
                "current_downloads_delta": { "changed": [{ "gid": "c", "name": "C" }], "order": ["c", "b"] },
                "qbt_torrents_delta": { "changed": [{ "hash": "x", "seeds": 5 }] },
            })),
        );
        let snapshot = Snapshot::deserialize(Value::Object(state)).unwrap();
        assert_eq!(snapshot.global.num_active, 2);
        let names = snapshot.current_downloads.iter().map(|d| d.name.as_str());
        assert_eq!(names.collect::<Vec<_>>(), ["C", "B"]);
        let torrent = &snapshot.qbt_torrents[0];
        assert_eq!((torrent.name.as_str(), torrent.seeds), ("X", 5));
    }
}
