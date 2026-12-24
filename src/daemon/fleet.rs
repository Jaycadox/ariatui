//! Your other AriaTUI machines, and sharing a schedule with them.
//!
//! Machines find each other through Tailscale and talk over the web UI's HTTP
//! API. A machine that keeps in sync pulls: it asks the one it follows every
//! so often, so nothing depends on a browser or phone staying open.

use std::{net::IpAddr, time::Duration};

use reqwest::{Client, StatusCode};
use serde::Deserialize;
use serde_json::json;

use super::DaemonHandle;
use crate::{
    api::{
        ApiError, Machine, ScheduleSource, ScheduleSync, SharedSchedule, SyncDirection,
        WebUiSnapshot,
    },
    state::DEFAULT_WEB_PORT,
    web,
};

const FIND_TIMEOUT: Duration = Duration::from_secs(2);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
const SYNC_INTERVAL: Duration = Duration::from_secs(20);
const MAX_REPLY: u64 = 64 * 1024;

#[derive(Clone)]
pub struct Fleet {
    client: Client,
}

impl Fleet {
    pub fn new() -> Self {
        Self {
            client: Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()
                .expect("an HTTP client with default TLS settings always builds"),
        }
    }

    /// Machines on the tailnet whose AriaTUI lets this one in.
    pub async fn find(&self, own: &WebUiSnapshot) -> Vec<Machine> {
        let peers = web::tailnet_peers().await.unwrap_or_default();
        let mut ports = vec![DEFAULT_WEB_PORT];
        if own.port != DEFAULT_WEB_PORT {
            ports.push(own.port);
        }
        let probes = peers.into_iter().map(|peer| {
            let ports = &ports;
            async move {
                // By name first; not every machine resolves tailnet names.
                for host in peer.dns_name.into_iter().chain(peer.ip) {
                    for port in ports {
                        let url = format!("http://{host}:{port}");
                        let probe = tokio::time::timeout(FIND_TIMEOUT, self.schedule(&url));
                        if let Ok(Ok(shared)) = probe.await {
                            return Some(Machine {
                                name: shared.host_name,
                                follows_this: shared.follows.as_deref() == Some(&own.device_id),
                                device_id: shared.device_id,
                                url,
                            });
                        }
                    }
                }
                None
            }
        });
        let mut found: Vec<Machine> = futures::future::join_all(probes)
            .await
            .into_iter()
            .flatten()
            .filter(|machine| machine.device_id != own.device_id)
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found.dedup_by(|a, b| a.device_id == b.device_id);
        found
    }

    /// Turns what someone typed or picked into an address: a full URL, a host
    /// with or without a port, or the name of a machine on the tailnet.
    async fn locate(&self, input: &str, own: &WebUiSnapshot) -> Result<String, ApiError> {
        let input = input.trim().trim_end_matches('/');
        if input.is_empty() {
            return Err(ApiError::invalid("name the other machine"));
        }
        let bare = !input.contains(['.', ':', '/']);
        if bare
            && let Some(machine) = self
                .find(own)
                .await
                .into_iter()
                .find(|machine| machine.name.eq_ignore_ascii_case(input))
        {
            return Ok(machine.url);
        }
        normalize(input)
    }

    pub async fn schedule(&self, url: &str) -> Result<SharedSchedule, ApiError> {
        let response = self
            .client
            .get(format!("{url}/api/schedule"))
            .send()
            .await
            .map_err(|_| ApiError::unavailable(format!("can't reach {}", host(url))))?;
        read(response, url).await
    }

    /// Ask another machine to take or follow this one's schedule.
    async fn push(&self, url: &str, own_url: &str, keep: bool) -> Result<(), ApiError> {
        let body = json!({
            "method": "sync_schedule",
            "params": { "machine": own_url, "direction": "pull", "keep": keep },
        });
        let response = self
            .client
            .post(format!("{url}/api/request?brief=true"))
            .json(&body)
            .send()
            .await
            .map_err(|_| ApiError::unavailable(format!("can't reach {}", host(url))))?;
        read::<serde_json::Value>(response, url).await.map(|_| ())
    }

    /// Carry out a sync request, returning the change this machine must make.
    pub async fn sync(
        &self,
        request: ScheduleSync,
        own: &WebUiSnapshot,
    ) -> Result<Option<ScheduleChange>, ApiError> {
        let url = self.locate(&request.machine, own).await?;
        let shared = self.schedule(&url).await?;
        if shared.device_id == own.device_id {
            return Err(ApiError::invalid("that is this machine"));
        }
        if request.direction == SyncDirection::Push {
            let own_url = own
                .tailscale
                .url
                .as_ref()
                .or(own.tailscale.https_url.as_ref())
                .ok_or_else(|| {
                    ApiError::unavailable(
                        "other machines can't reach this one over Tailscale; turn on its web UI and let tailnet devices in",
                    )
                })?;
            self.push(&url, own_url, request.keep).await?;
            return Ok(None);
        }
        if request.keep && shared.follows.as_deref() == Some(&own.device_id) {
            return Err(ApiError::invalid(format!(
                "{} already follows this machine's schedule",
                shared.host_name
            )));
        }
        let source = request.keep.then(|| ScheduleSource {
            name: shared.host_name.clone(),
            device_id: shared.device_id.clone(),
            url,
            error: None,
        });
        Ok(Some(ScheduleChange::Take { shared, source }))
    }
}

/// A change to this machine's schedule, applied by the engine.
#[derive(Debug)]
pub enum ScheduleChange {
    /// Use this schedule, and keep following where it came from if named.
    Take {
        shared: SharedSchedule,
        source: Option<ScheduleSource>,
    },
    /// What the followed machine said when last asked.
    Synced {
        url: String,
        result: Result<SharedSchedule, ApiError>,
    },
    /// Keep the current schedule, but as this machine's own.
    Stop,
}

/// Keep the schedule matching the machine it follows.
pub async fn follow(handle: DaemonHandle) {
    let mut ticker = tokio::time::interval(SYNC_INTERVAL);
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        ticker.tick().await;
        let snapshot = handle.snapshot();
        let Some(source) = &snapshot.scheduler.source else {
            continue;
        };
        let result = handle.fleet.schedule(&source.url).await.and_then(|shared| {
            // An address can be handed to a different machine.
            if shared.device_id == source.device_id {
                Ok(shared)
            } else {
                Err(ApiError::unavailable(format!(
                    "{} answers there now, not {}",
                    shared.host_name, source.name
                )))
            }
        });
        let news = match &result {
            Ok(shared) => source.error.is_some() || !shared.matches(&snapshot.scheduler),
            Err(error) => source.error.as_ref() != Some(&error.message),
        };
        if news {
            let url = source.url.clone();
            let _ = handle
                .change_schedule(ScheduleChange::Synced { url, result })
                .await;
        }
    }
}

/// Completes a typed address: a host with or without a scheme and port.
pub fn normalize(input: &str) -> Result<String, ApiError> {
    let bad = || ApiError::invalid(format!("'{input}' is not a machine's name or address"));
    let has_scheme = input.contains("://");
    let text = match has_scheme {
        true => input.to_string(),
        // A lone IPv6 address needs brackets before it can take a port.
        false if input.parse::<IpAddr>().is_ok_and(|ip| ip.is_ipv6()) => {
            format!("http://[{input}]")
        }
        false => format!("http://{input}"),
    };
    let url = reqwest::Url::parse(&text).map_err(|_| bad())?;
    let host = url.host_str().filter(|host| !host.is_empty());
    let (Some(host), "http" | "https") = (host, url.scheme()) else {
        return Err(bad());
    };
    let port = match (url.port(), has_scheme) {
        (Some(port), _) => format!(":{port}"),
        (None, true) => String::new(),
        (None, false) => format!(":{DEFAULT_WEB_PORT}"),
    };
    Ok(format!("{}://{host}{port}", url.scheme()))
}

/// The part of an address worth showing: a tailnet name without its suffix.
fn host(url: &str) -> String {
    let host = reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| url.to_string());
    match host.strip_suffix(".ts.net") {
        Some(name) => name.split('.').next().unwrap_or(name).to_string(),
        None => host,
    }
}

async fn read<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
    url: &str,
) -> Result<T, ApiError> {
    #[derive(Deserialize)]
    struct Failure {
        error: ApiError,
    }
    let status = response.status();
    if response
        .content_length()
        .is_some_and(|size| size > MAX_REPLY)
    {
        return Err(ApiError::unavailable(format!(
            "{} sent an unexpected reply",
            host(url)
        )));
    }
    let body = response
        .bytes()
        .await
        .map_err(|_| ApiError::unavailable(format!("lost the connection to {}", host(url))))?;
    if status == StatusCode::NOT_FOUND {
        return Err(ApiError::unavailable(format!(
            "{} runs an older AriaTUI; update it first",
            host(url)
        )));
    }
    if !status.is_success() {
        return Err(match serde_json::from_slice::<Failure>(&body) {
            Ok(failure) => ApiError::new(
                failure.error.code,
                format!("{}: {}", host(url), failure.error.message),
            ),
            Err(_) => ApiError::unavailable(format!("{} answered {status}", host(url))),
        });
    }
    serde_json::from_slice(&body)
        .map_err(|_| ApiError::unavailable(format!("{} doesn't look like AriaTUI", host(url))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_completed() {
        for (input, expected) in [
            ("laptop", "http://laptop:39123"),
            ("nas.lan:8080", "http://nas.lan:8080"),
            ("100.64.0.2", "http://100.64.0.2:39123"),
            ("fd7a::1", "http://[fd7a::1]:39123"),
            ("https://box.t.ts.net/current", "https://box.t.ts.net"),
            ("http://box:39124", "http://box:39124"),
        ] {
            assert_eq!(normalize(input).unwrap(), expected, "{input}");
        }
        assert!(normalize("ftp://box").is_err());
        assert!(normalize("not a host").is_err());
    }

    #[test]
    fn errors_name_the_machine() {
        assert_eq!(host("http://laptop.tail1.ts.net:39123"), "laptop");
        assert_eq!(host("http://nas.lan:39123"), "nas.lan");
    }
}
