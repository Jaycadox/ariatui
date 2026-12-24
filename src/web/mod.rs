//! The optional web UI and its JSON API.

pub mod access;
mod app;
pub mod pairing;
mod qbt;
mod stream;
mod tailscale;

use std::{
    collections::BTreeMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{Router, extract::DefaultBodyLimit, middleware};
use color_eyre::eyre::{Result, bail};
use tokio::{net::TcpListener, sync::oneshot, sync::watch, task::JoinHandle};
use tracing::{info, warn};

use crate::{
    api::{ApiError, LanAddress, TailscaleStatus, WebClient, WebUiStatus},
    daemon::DaemonHandle,
};

/// What the web server reports back into the daemon snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WebRuntime {
    pub status: WebUiStatus,
    pub url: String,
    pub last_error: Option<String>,
    pub tailscale: TailscaleStatus,
    pub lan: Option<LanAddress>,
    pub recent_clients: Vec<WebClient>,
}

/// State shared by every route handler.
#[derive(Clone)]
pub struct WebState {
    handle: DaemonHandle,
    /// qBittorrent API categories; clients recreate them on connect.
    categories: Arc<Mutex<BTreeMap<String, String>>>,
}

pub fn validate_bind_address(input: &str) -> Result<IpAddr> {
    match input.trim().parse() {
        Ok(ip) => Ok(ip),
        Err(_) => bail!(ApiError::invalid(
            "bind address must be an IP address such as 0.0.0.0, 127.0.0.1, or ::"
        )),
    }
}

/// The URL a browser on this machine should open.
pub fn local_url(bind: IpAddr, port: u16) -> String {
    let host = match bind {
        ip if ip.is_unspecified() => "127.0.0.1".to_string(),
        IpAddr::V6(ip) => format!("[{ip}]"),
        IpAddr::V4(ip) => ip.to_string(),
    };
    format!("http://{host}:{port}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Listen {
    bind: IpAddr,
    port: u16,
}

struct Server {
    listen: Listen,
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

impl Server {
    async fn stop(self) {
        let _ = self.shutdown.send(());
        if tokio::time::timeout(Duration::from_secs(3), self.task)
            .await
            .is_err()
        {
            warn!("web server did not stop in time");
        }
    }
}

/// Keep the web server matching the settings: start, stop, or rebind it as
/// they change, and retry a failed bind every few seconds.
pub async fn supervise(handle: DaemonHandle, runtime: watch::Sender<WebRuntime>) -> Result<()> {
    let runtime = Arc::new(runtime);
    let gate = access::Gate::new(handle.clone(), runtime.clone());
    let state = WebState {
        handle: handle.clone(),
        categories: Arc::default(),
    };
    let mut snapshots = handle.subscribe();
    let mut server: Option<Server> = None;
    let mut failed: Option<Listen> = None;
    let mut retry = tokio::time::interval(Duration::from_secs(5));
    let mut network_poll = tokio::time::interval(Duration::from_secs(30));
    let mut polled_for: Option<Option<Listen>> = None;

    loop {
        let desired = {
            let snapshot = snapshots.borrow_and_update();
            let web = &snapshot.web_ui;
            match (web.enabled, validate_bind_address(&web.bind_address)) {
                (true, Ok(bind)) => Some(Listen {
                    bind,
                    port: web.port,
                }),
                _ => None,
            }
        };

        if let Some(running) = server.take() {
            if running.task.is_finished() || Some(running.listen) != desired {
                running.stop().await;
            } else {
                server = Some(running);
            }
        }
        if failed != desired {
            failed = None;
        }

        match desired {
            None => update(&runtime, |r| {
                r.status = WebUiStatus::Disabled;
                r.url.clear();
                r.last_error = None;
            }),
            Some(listen) if server.is_none() && failed.is_none() => {
                match start(listen, &gate, &state).await {
                    Ok(started) => {
                        info!(
                            "web UI listening on {}",
                            SocketAddr::new(listen.bind, listen.port)
                        );
                        update(&runtime, |r| {
                            r.status = WebUiStatus::Listening;
                            r.url = local_url(listen.bind, listen.port);
                            r.last_error = None;
                        });
                        server = Some(started);
                    }
                    Err(error) => {
                        warn!("failed to start the web UI: {error}");
                        failed = Some(listen);
                        update(&runtime, |r| {
                            r.status = WebUiStatus::Failed;
                            r.url = local_url(listen.bind, listen.port);
                            r.last_error = Some(error.to_string());
                        });
                    }
                }
            }
            Some(_) => {}
        }

        // The tailnet URL depends on the listener, so refresh it right away
        // when the listener changes rather than on the next poll.
        if polled_for != Some(desired) {
            network_poll.reset_immediately();
        }
        tokio::select! {
            changed = snapshots.changed() => if changed.is_err() { return Ok(()) },
            _ = retry.tick(), if failed.is_some() => failed = None,
            _ = handle.network_changed() => network_poll.reset_immediately(),
            _ = network_poll.tick() => {
                polled_for = Some(desired);
                let status = tailscale_status(desired).await;
                let lan = pairing::lan_address();
                update(&runtime, |r| {
                    r.tailscale = status;
                    r.lan = lan;
                });
            }
        }
    }
}

fn update(runtime: &watch::Sender<WebRuntime>, change: impl FnOnce(&mut WebRuntime)) {
    runtime.send_if_modified(|current| {
        let before = current.clone();
        change(current);
        *current != before
    });
}

async fn start(listen: Listen, gate: &access::Gate, state: &WebState) -> std::io::Result<Server> {
    let listener = TcpListener::bind((listen.bind, listen.port)).await?;
    let app = router(gate.clone(), state.clone());
    let (shutdown, stopped) = oneshot::channel::<()>();
    let task = tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = stopped.await;
        })
        .await
    });
    Ok(Server {
        listen,
        shutdown,
        task,
    })
}

fn router(gate: access::Gate, state: WebState) -> Router {
    app::routes()
        .merge(qbt::routes())
        .layer(middleware::from_fn_with_state(
            state.clone(),
            qbt::pass_through,
        ))
        .layer(DefaultBodyLimit::max(qbt::MAX_UPLOAD))
        .with_state(state)
        .layer(middleware::from_fn_with_state(gate, access::guard))
}

pub use tailscale::peers as tailnet_peers;

/// Have Tailscale offer the web UI over HTTPS to the tailnet.
pub async fn serve_https(port: u16) -> Result<(), ApiError> {
    tailscale::serve_https(port)
        .await
        .map_err(|error| ApiError::unavailable(format!("{error:#}")))
}

async fn tailscale_status(listen: Option<Listen>) -> TailscaleStatus {
    match tailscale::self_status().await {
        Ok(status) => {
            let running = status.backend_state == "Running";
            // Tailnet devices can only reach a listener bound to every
            // interface or to one of this machine's tailnet addresses.
            let reachable = listen
                .filter(|listen| listen.bind.is_unspecified() || status.ips.contains(&listen.bind));
            let url = match (running, reachable, &status.dns_name) {
                (true, Some(listen), Some(name)) => Some(format!("http://{name}:{}", listen.port)),
                _ => None,
            };
            let https_url = match (running, listen) {
                (true, Some(listen)) => tailscale::serve_config()
                    .await
                    .ok()
                    .and_then(|config| config.https_url(listen.port)),
                _ => None,
            };
            TailscaleStatus {
                running,
                state: status.backend_state,
                dns_name: status.dns_name,
                ips: status.ips.iter().map(IpAddr::to_string).collect(),
                url,
                https_url,
            }
        }
        Err(error) => TailscaleStatus {
            running: false,
            state: format!("{error:#}"),
            ..Default::default()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_urls_are_clickable() {
        assert_eq!(
            local_url("0.0.0.0".parse().unwrap(), 39123),
            "http://127.0.0.1:39123"
        );
        assert_eq!(local_url("::1".parse().unwrap(), 80), "http://[::1]:80");
        assert_eq!(
            local_url("100.1.2.3".parse().unwrap(), 1),
            "http://100.1.2.3:1"
        );
        assert!(validate_bind_address("localhost").is_err());
    }
}
