//! The local Unix socket: one JSON request per line, one JSON reply per
//! line. Only the daemon's own user (and root) may connect.

use std::{os::unix::fs::PermissionsExt, path::Path};

use color_eyre::eyre::{Context, Result};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream, unix::OwnedWriteHalf},
};
use tracing::{debug, warn};

use super::DaemonHandle;
use crate::api::{ApiError, Envelope, ErrorCode, Request, Response};

pub fn bind(path: &Path) -> Result<UnixListener> {
    // The instance lock is held, so any socket file here is stale.
    let _ = std::fs::remove_file(path);
    let listener =
        UnixListener::bind(path).wrap_err_with(|| format!("failed to bind {}", path.display()))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub async fn serve(listener: UnixListener, handle: DaemonHandle) -> Result<()> {
    loop {
        let (stream, _) = listener.accept().await?;
        let handle = handle.clone();
        tokio::spawn(async move {
            if let Err(error) = connection(handle, stream).await {
                debug!("socket client disconnected: {error:#}");
            }
        });
    }
}

async fn connection(handle: DaemonHandle, stream: UnixStream) -> Result<()> {
    let peer = stream.peer_cred()?.uid();
    // SAFETY: geteuid has no preconditions.
    let own = unsafe { libc::geteuid() };
    let (reader, mut writer) = stream.into_split();
    if peer != own && peer != 0 {
        warn!("rejected socket connection from uid {peer}");
        let error = ApiError::new(ErrorCode::Forbidden, "this daemon belongs to another user");
        return write(&mut writer, &failure(String::new(), error)).await;
    }
    let mut lines = BufReader::new(reader).lines();
    while let Some(line) = lines.next_line().await? {
        let envelope = match serde_json::from_str::<Envelope>(&line) {
            Ok(envelope) => envelope,
            Err(error) => {
                let error = ApiError::invalid(format!("malformed request: {error}"));
                write(&mut writer, &failure(String::new(), error)).await?;
                continue;
            }
        };
        if matches!(envelope.request, Request::Subscribe) {
            return subscribe(handle, envelope.id, writer).await;
        }
        let response = respond(&handle, envelope).await;
        write(&mut writer, &response).await?;
    }
    Ok(())
}

async fn respond(handle: &DaemonHandle, envelope: Envelope) -> Response {
    let wants_snapshot =
        envelope.request.is_mutation() || matches!(envelope.request, Request::GetSnapshot);
    match handle.request(envelope.request).await {
        Ok(payload) => Response {
            id: envelope.id,
            ok: true,
            payload,
            snapshot: wants_snapshot.then(|| (*handle.snapshot()).clone()),
            error: None,
        },
        Err(error) => failure(envelope.id, error),
    }
}

/// Send the current snapshot, then another every time it changes, until the
/// client hangs up.
async fn subscribe(handle: DaemonHandle, id: String, mut writer: OwnedWriteHalf) -> Result<()> {
    let mut snapshots = handle.subscribe();
    loop {
        let snapshot = (**snapshots.borrow_and_update()).clone();
        let response = Response {
            id: id.clone(),
            ok: true,
            payload: None,
            snapshot: Some(snapshot),
            error: None,
        };
        write(&mut writer, &response).await?;
        if snapshots.changed().await.is_err() {
            return Ok(());
        }
    }
}

fn failure(id: String, error: ApiError) -> Response {
    Response {
        id,
        ok: false,
        payload: None,
        snapshot: None,
        error: Some(error),
    }
}

async fn write(writer: &mut OwnedWriteHalf, response: &Response) -> Result<()> {
    let mut line = serde_json::to_vec(response)?;
    line.push(b'\n');
    writer.write_all(&line).await?;
    Ok(())
}
