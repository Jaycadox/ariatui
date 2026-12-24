//! The one client for the daemon's Unix socket, used by the TUI, CLI, and
//! startup checks.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::{
        UnixStream,
        unix::{OwnedReadHalf, OwnedWriteHalf},
    },
    sync::mpsc,
    time::timeout,
};

use crate::api::{ApiError, Envelope, Payload, Request, Response, Snapshot};

#[derive(Debug, Clone)]
pub struct DaemonClient {
    socket: PathBuf,
    timeout: Duration,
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
            socket: socket.into(),
            timeout,
        }
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    async fn connect(&self) -> Result<UnixStream, ApiError> {
        match timeout(self.timeout, UnixStream::connect(&self.socket)).await {
            Ok(Ok(stream)) => Ok(stream),
            Ok(Err(error)) => Err(ApiError::unavailable(format!(
                "cannot reach the AriaTUI daemon at {}: {error}",
                self.socket.display()
            ))),
            Err(_) => Err(ApiError::unavailable(format!(
                "timed out connecting to the AriaTUI daemon at {}",
                self.socket.display()
            ))),
        }
    }

    /// Send one request. The write half is returned so the caller keeps the
    /// connection fully open for as long as it reads replies.
    async fn send(
        &self,
        request: Request,
    ) -> Result<(Lines<BufReader<OwnedReadHalf>>, OwnedWriteHalf), ApiError> {
        let stream = self.connect().await?;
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
        let (mut lines, _writer) = self.send(request).await?;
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
        let (mut lines, writer) = self.send(Request::Subscribe).await?;
        let (tx, rx) = mpsc::channel(4);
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
