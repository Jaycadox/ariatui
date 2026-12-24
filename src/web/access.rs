//! Who may use the web UI.
//!
//! There are no passwords, PINs, or sessions. A request is let in because of
//! where it comes from:
//!
//! - this machine (loopback);
//! - a device on the user's Tailscale network, confirmed by asking the local
//!   tailscaled who owns the address (Tailscale already authenticated that
//!   device and user);
//! - an address in one of the user's trusted networks.
//!
//! `tailscale serve` proxies tailnet HTTPS from loopback, so requests it
//! forwards are judged by the device behind them, not as this machine.
//!
//! Trusting addresses means a malicious web page open in a trusted browser
//! is the remaining threat, so the gate also refuses DNS-rebound `Host`
//! names and cross-site requests that change anything.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, Method, StatusCode, header},
    middleware::Next,
    response::{Html, IntoResponse, Response},
};
use color_eyre::eyre::{Result, bail};
use ipnet::IpNet;
use serde_json::json;
use tokio::sync::watch;

use super::{WebRuntime, tailscale};
use crate::{
    api::{ApiError, ClientKind, WebClient, WebUiSnapshot},
    daemon::DaemonHandle,
};

/// Tailscale assigns every device an address in these ranges.
const TAILNET_V4: IpNet = IpNet::V4(
    match ipnet::Ipv4Net::new(Ipv4Addr::new(100, 64, 0, 0), 10) {
        Ok(net) => net,
        Err(_) => panic!("valid prefix"),
    },
);
const TAILNET_V6: IpNet = IpNet::V6(
    match ipnet::Ipv6Net::new(Ipv6Addr::new(0xfd7a, 0x115c, 0xa1e0, 0, 0, 0, 0, 0), 48) {
        Ok(net) => net,
        Err(_) => panic!("valid prefix"),
    },
);

/// Host names that cannot be registered publicly, so a DNS-rebinding page
/// can never use them.
const PRIVATE_SUFFIXES: [&str; 7] = [
    ".localhost",
    ".ts.net",
    ".local",
    ".lan",
    ".home.arpa",
    ".internal",
    ".intranet",
];

const WHOIS_TTL: Duration = Duration::from_secs(300);
const WHOIS_FAILURE_TTL: Duration = Duration::from_secs(10);
const RECENT_CLIENTS: usize = 12;
/// How stale a recent client's `last_seen` may get before it is refreshed;
/// keeps every request from republishing the daemon snapshot.
const LAST_SEEN_GRANULARITY: i64 = 60;

pub fn parse_networks(values: &[String]) -> Result<Vec<IpNet>> {
    values.iter().map(|value| parse_network(value)).collect()
}

pub fn parse_network(value: &str) -> Result<IpNet> {
    let value = value.trim();
    if let Ok(net) = value.parse::<IpNet>() {
        return Ok(net.trunc());
    }
    if let Ok(ip) = value.parse::<IpAddr>() {
        return Ok(IpNet::from(ip));
    }
    bail!(ApiError::invalid(format!(
        "'{value}' is not a network (use CIDR like 192.168.1.0/24, or a single address)"
    )))
}

pub fn validate_hosts(values: &[String]) -> Result<()> {
    for value in values {
        validate_host(value)?;
    }
    Ok(())
}

pub fn validate_host(value: &str) -> Result<()> {
    let host = value.trim().strip_prefix("*.").unwrap_or(value.trim());
    let valid = !host.is_empty()
        && host
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-'));
    if !valid {
        bail!(ApiError::invalid(format!(
            "'{value}' is not a host name (use a name like downloads.example.com or *.example.com)"
        )));
    }
    Ok(())
}

/// The access rules in force, taken from the latest settings.
#[derive(Debug, Clone)]
struct Policy {
    allow_tailnet: bool,
    trusted: Vec<IpNet>,
    allowed_hosts: Vec<String>,
}

impl Policy {
    fn from(web: &WebUiSnapshot) -> Self {
        Self {
            allow_tailnet: web.allow_tailnet,
            // Settings are validated on save, so nothing is dropped here.
            trusted: web
                .trusted_networks
                .iter()
                .filter_map(|value| parse_network(value).ok())
                .collect(),
            allowed_hosts: web
                .allowed_hosts
                .iter()
                .map(|host| host.trim().to_ascii_lowercase())
                .collect(),
        }
    }

    fn host_allowed(&self, host: &str) -> bool {
        let host = strip_port(host).trim_end_matches('.').to_ascii_lowercase();
        if host.parse::<IpAddr>().is_ok() || !host.contains('.') {
            return true;
        }
        PRIVATE_SUFFIXES.iter().any(|suffix| host.ends_with(suffix))
            || self
                .allowed_hosts
                .iter()
                .any(|allowed| match allowed.strip_prefix("*.") {
                    Some(domain) => host.ends_with(&format!(".{domain}")) || host == domain,
                    None => host == *allowed,
                })
    }
}

fn strip_port(host: &str) -> &str {
    if let Some(rest) = host.strip_prefix('[') {
        return rest.split(']').next().unwrap_or(rest);
    }
    match host.rsplit_once(':') {
        Some((name, port)) if !name.contains(':') && port.bytes().all(|b| b.is_ascii_digit()) => {
            name
        }
        _ => host,
    }
}

type WhoisResult = Result<Option<tailscale::Peer>, String>;

/// Remembers tailscaled's answers for a while so every request does not
/// cost a LocalAPI round trip.
#[derive(Default)]
pub struct WhoisCache(Mutex<HashMap<IpAddr, (Instant, WhoisResult)>>);

impl WhoisCache {
    async fn lookup(&self, ip: IpAddr) -> WhoisResult {
        if let Some((at, result)) = self.0.lock().expect("whois cache poisoned").get(&ip) {
            let ttl = if result.is_ok() {
                WHOIS_TTL
            } else {
                WHOIS_FAILURE_TTL
            };
            if at.elapsed() < ttl {
                return result.clone();
            }
        }
        let result = tailscale::whois(ip)
            .await
            .map_err(|error| format!("{error:#}"));
        let mut cache = self.0.lock().expect("whois cache poisoned");
        cache.retain(|_, (at, _)| at.elapsed() < WHOIS_TTL);
        cache.insert(ip, (Instant::now(), result.clone()));
        result
    }
}

/// Decide whether `ip` may connect, and who it is.
async fn classify(ip: IpAddr, policy: &Policy, whois: &WhoisCache) -> Result<WebClient, String> {
    let client = |kind, peer: Option<tailscale::Peer>| WebClient {
        ip: ip.to_string(),
        kind,
        device: peer.as_ref().map(|peer| peer.device.clone()),
        user: peer.and_then(|peer| peer.user),
        last_seen_unix: chrono::Utc::now().timestamp(),
    };
    if ip.is_loopback() {
        return Ok(client(ClientKind::Local, None));
    }
    let on_tailnet = is_tailnet(ip);
    let mut reason = format!("{ip} is not on your tailnet or a trusted network");
    if on_tailnet && policy.allow_tailnet {
        // Fail closed: an address in the tailnet range that tailscaled cannot
        // vouch for may be spoofed on the local network.
        match whois.lookup(ip).await {
            Ok(Some(peer)) => return Ok(client(ClientKind::Tailnet, Some(peer))),
            Ok(None) => reason = format!("{ip} is not a device on this machine's tailnet"),
            Err(error) => reason = format!("could not verify {ip} with Tailscale: {error}"),
        }
    } else if on_tailnet {
        reason = format!("tailnet access is turned off, and {ip} is not in a trusted network");
    }
    if policy.trusted.iter().any(|net| net.contains(&ip)) {
        return Ok(client(ClientKind::Trusted, None));
    }
    Err(reason)
}

/// Shared state for the access middleware.
#[derive(Clone)]
pub struct Gate {
    handle: DaemonHandle,
    runtime: Arc<watch::Sender<WebRuntime>>,
    whois: Arc<WhoisCache>,
}

impl Gate {
    pub fn new(handle: DaemonHandle, runtime: Arc<watch::Sender<WebRuntime>>) -> Self {
        Self {
            handle,
            runtime,
            whois: Arc::default(),
        }
    }

    /// Add the client to the recent list, republishing only when something
    /// visible changed.
    fn remember(&self, client: &WebClient) {
        self.runtime.send_if_modified(|runtime| {
            let recent = &mut runtime.recent_clients;
            if let Some(known) = recent.iter().find(|known| known.ip == client.ip)
                && known.kind == client.kind
                && known.device == client.device
                && known.user == client.user
                && client.last_seen_unix - known.last_seen_unix < LAST_SEEN_GRANULARITY
            {
                return false;
            }
            recent.retain(|known| known.ip != client.ip);
            recent.insert(0, client.clone());
            recent.truncate(RECENT_CLIENTS);
            true
        });
    }
}

/// The middleware every route sits behind.
pub async fn guard(
    State(gate): State<Gate>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut request: Request,
    next: Next,
) -> Response {
    let policy = Policy::from(&gate.handle.snapshot().web_ui);
    let api = request.uri().path().starts_with("/api/");
    let peer = peer.ip().to_canonical();
    let ip = match served_client(peer, request.headers()) {
        Ok(served) => served.unwrap_or(peer),
        Err(reason) => return deny(api, reason),
    };
    let client = match classify(ip, &policy, &gate.whois).await {
        Ok(client) => client,
        Err(reason) => return deny(api, &reason),
    };
    if let Some(host) = request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        && !policy.host_allowed(host)
    {
        return deny(
            api,
            &format!(
                "'{host}' is not a recognised name for this server; add it under Access → Allowed hosts"
            ),
        );
    }
    if !is_safe(request.method()) && is_cross_site(request.headers()) {
        return deny(api, "cross-site requests are not allowed");
    }
    gate.remember(&client);
    request.extensions_mut().insert(client);
    next.run(request).await
}

/// The device behind a request that `tailscale serve` forwarded. Only loopback
/// connections are believed: anything else could have made the headers up.
fn served_client(peer: IpAddr, headers: &HeaderMap) -> Result<Option<IpAddr>, &'static str> {
    if !peer.is_loopback() {
        return Ok(None);
    }
    if headers.contains_key("tailscale-funnel-request") {
        return Err("AriaTUI can't be used through Tailscale Funnel, which is open to everyone");
    }
    let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    let Some(client) = text("x-forwarded-for")
        .and_then(|chain| chain.rsplit(',').next())
        .and_then(|ip| ip.trim().parse::<IpAddr>().ok())
        .map(|ip| ip.to_canonical())
    else {
        return Ok(None);
    };
    // Other reverse proxies forward addresses too, and keep being let in as
    // this machine: deciding who may use them is their job.
    let served = is_tailnet(client)
        || headers.contains_key("tailscale-user-login")
        || text("host").is_some_and(|host| strip_port(host).ends_with(".ts.net"));
    Ok(served.then_some(client))
}

fn is_tailnet(ip: IpAddr) -> bool {
    TAILNET_V4.contains(&ip) || TAILNET_V6.contains(&ip)
}

fn is_safe(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// A browser request that another site's page started. Non-browser clients
/// (curl, Sonarr) send neither header and are not affected.
fn is_cross_site(headers: &HeaderMap) -> bool {
    let header = |name| {
        headers
            .get(name)
            .and_then(|value: &header::HeaderValue| value.to_str().ok())
    };
    if let Some(origin) = header(header::ORIGIN) {
        if origin.starts_with("moz-extension://") || origin.starts_with("chrome-extension://") {
            return false;
        }
        let origin_host = reqwest::Url::parse(origin).ok().and_then(|url| {
            let host = url.host_str()?.to_string();
            Some(match url.port() {
                Some(port) => format!("{host}:{port}"),
                None => host,
            })
        });
        return match (origin_host, header(header::HOST)) {
            (Some(origin), Some(host)) => !origin.eq_ignore_ascii_case(host),
            _ => true,
        };
    }
    header(header::HeaderName::from_static("sec-fetch-site")) == Some("cross-site")
}

fn deny(api: bool, reason: &str) -> Response {
    if api {
        let body = json!({ "ok": false, "error": { "code": "forbidden", "message": reason } });
        return (StatusCode::FORBIDDEN, Json(body)).into_response();
    }
    let page = format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1"><title>Not allowed · AriaTUI</title>
<style>body{{font:15px/1.5 system-ui,sans-serif;background:#0a0a0a;color:#e5e5e5;display:grid;place-items:center;min-height:100vh;margin:0}}
main{{max-width:30rem;padding:2rem}}h1{{font-size:1.25rem}}code{{background:#1f1f1f;padding:.1em .35em;border-radius:4px}}p.muted{{color:#a3a3a3}}</style></head>
<body><main><h1>This device can't use AriaTUI</h1><p>{}</p>
<p class="muted">Connect through Tailscale, open it on the machine running AriaTUI, or add this device's network with
<code>ariatui web trust 192.168.1.0/24</code>.</p></main></body></html>"#,
        escape(reason)
    );
    (StatusCode::FORBIDDEN, Html(page)).into_response()
}

fn escape(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(allow_tailnet: bool, trusted: &[&str], hosts: &[&str]) -> Policy {
        Policy::from(&WebUiSnapshot {
            allow_tailnet,
            trusted_networks: trusted.iter().map(|s| s.to_string()).collect(),
            allowed_hosts: hosts.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        })
    }

    #[tokio::test]
    async fn loopback_and_trusted_networks_are_let_in() {
        let whois = WhoisCache::default();
        let open = policy(false, &["192.168.1.0/24"], &[]);
        let local = classify("127.0.0.1".parse().unwrap(), &open, &whois)
            .await
            .unwrap();
        assert_eq!(local.kind, ClientKind::Local);
        let lan = classify("192.168.1.20".parse().unwrap(), &open, &whois)
            .await
            .unwrap();
        assert_eq!(lan.kind, ClientKind::Trusted);
        assert!(
            classify("192.168.2.20".parse().unwrap(), &open, &whois)
                .await
                .is_err()
        );
        let tailnet_off = classify("100.100.1.1".parse().unwrap(), &open, &whois).await;
        assert!(tailnet_off.unwrap_err().contains("turned off"));
    }

    #[test]
    fn networks_parse_as_cidr_or_single_addresses() {
        assert_eq!(
            parse_network("192.168.1.7/24").unwrap().to_string(),
            "192.168.1.0/24"
        );
        assert_eq!(
            parse_network("10.0.0.5").unwrap().to_string(),
            "10.0.0.5/32"
        );
        assert!(parse_network("192.168.1.0/33").is_err());
        assert!(parse_network("lan").is_err());
    }

    #[test]
    fn tailnet_ranges() {
        assert!(TAILNET_V4.contains(&"100.64.0.10".parse::<IpAddr>().unwrap()));
        assert!(!TAILNET_V4.contains(&"100.128.0.1".parse::<IpAddr>().unwrap()));
        assert!(TAILNET_V6.contains(&"fd7a:115c:a1e0::7836:d767".parse::<IpAddr>().unwrap()));
    }

    #[test]
    fn rebinding_hosts_are_refused() {
        let policy = policy(true, &[], &["downloads.example.com", "*.home.example"]);
        for allowed in [
            "127.0.0.1:39123",
            "[::1]:39123",
            "localhost:39123",
            "computer",
            "computer.tail1234.ts.net:39123",
            "nas.lan",
            "downloads.example.com",
            "box.home.example",
        ] {
            assert!(policy.host_allowed(allowed), "{allowed}");
        }
        for refused in ["evil.com", "127.0.0.1.evil.com:39123", "example.com"] {
            assert!(!policy.host_allowed(refused), "{refused}");
        }
    }

    #[test]
    fn tailscale_serve_does_not_count_as_this_machine() {
        let headers = |pairs: &[(&'static str, &str)]| {
            let mut map = HeaderMap::new();
            for (name, value) in pairs {
                map.insert(*name, value.parse().unwrap());
            }
            map
        };
        let loopback: IpAddr = "127.0.0.1".parse().unwrap();
        let phone: IpAddr = "100.64.0.7".parse().unwrap();
        let forwarded = headers(&[("x-forwarded-for", "100.64.0.7"), ("host", "localhost")]);
        assert_eq!(served_client(loopback, &forwarded), Ok(Some(phone)));
        // Someone else can't borrow an address by sending the header.
        assert_eq!(
            served_client("192.168.1.9".parse().unwrap(), &forwarded),
            Ok(None)
        );
        let named = headers(&[
            ("x-forwarded-for", "203.0.113.5"),
            ("host", "box.t.ts.net:39124"),
        ]);
        assert!(served_client(loopback, &named).unwrap().is_some());
        let funnel = headers(&[
            ("x-forwarded-for", "203.0.113.5"),
            ("tailscale-funnel-request", "?1"),
        ]);
        assert!(served_client(loopback, &funnel).is_err());
        // Local tools, and reverse proxies the user runs themselves.
        assert_eq!(served_client(loopback, &headers(&[])), Ok(None));
        let nginx = headers(&[
            ("x-forwarded-for", "203.0.113.5"),
            ("host", "dl.example.com"),
        ]);
        assert_eq!(served_client(loopback, &nginx), Ok(None));
    }

    #[test]
    fn cross_site_detection() {
        let headers = |pairs: &[(&'static str, &str)]| {
            let mut map = HeaderMap::new();
            for (name, value) in pairs {
                map.insert(*name, value.parse().unwrap());
            }
            map
        };
        assert!(!is_cross_site(&headers(&[])));
        assert!(!is_cross_site(&headers(&[
            ("origin", "http://127.0.0.1:39123"),
            ("host", "127.0.0.1:39123")
        ])));
        assert!(!is_cross_site(&headers(&[
            ("origin", "moz-extension://abc"),
            ("host", "127.0.0.1:39123")
        ])));
        assert!(is_cross_site(&headers(&[
            ("origin", "https://evil.com"),
            ("host", "127.0.0.1:39123")
        ])));
        assert!(is_cross_site(&headers(&[
            ("origin", "null"),
            ("host", "x")
        ])));
        assert!(is_cross_site(&headers(&[("sec-fetch-site", "cross-site")])));
    }
}
