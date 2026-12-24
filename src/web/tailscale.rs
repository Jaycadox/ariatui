//! A tiny client for tailscaled's LocalAPI, which answers "which tailnet
//! device and user is this address?" and "what is this machine called?".
//!
//! tailscaled lets any local user make these read-only queries over its
//! Unix socket, so no credentials are needed.

use std::{
    collections::{BTreeMap, HashMap},
    net::IpAddr,
    path::Path,
    time::Duration,
};

use color_eyre::eyre::{Result, bail, eyre};
use serde::Deserialize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    process::Command,
    time::timeout,
};

const SOCKETS: [&str; 2] = [
    "/run/tailscale/tailscaled.sock",
    "/var/run/tailscale/tailscaled.sock",
];
const TIMEOUT: Duration = Duration::from_secs(2);
const SERVE_TIMEOUT: Duration = Duration::from_secs(12);
const MAX_RESPONSE: u64 = 1 << 20;

/// A tailnet device, as tailscaled identifies it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub device: String,
    pub user: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SelfStatus {
    pub backend_state: String,
    pub dns_name: Option<String>,
    pub ips: Vec<IpAddr>,
}

/// Who is behind a tailnet address. `Ok(None)` means tailscaled does not
/// know the address: it is not a device on this tailnet.
pub async fn whois(ip: IpAddr) -> Result<Option<Peer>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct WhoIs {
        node: Node,
        user_profile: Option<Profile>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Node {
        #[serde(default)]
        name: String,
        #[serde(default)]
        computed_name: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Profile {
        #[serde(default)]
        login_name: String,
    }

    let (status, body) = get(&format!("/localapi/v0/whois?addr={ip}")).await?;
    match status {
        200 => {
            let whois: WhoIs = serde_json::from_slice(&body)?;
            let device = if whois.node.computed_name.is_empty() {
                short_name(&whois.node.name)
            } else {
                whois.node.computed_name
            };
            Ok(Some(Peer {
                device,
                user: whois
                    .user_profile
                    .map(|profile| profile.login_name)
                    .filter(|login| !login.is_empty()),
            }))
        }
        404 => Ok(None),
        other => bail!("tailscaled answered {other} to whois"),
    }
}

pub async fn self_status() -> Result<SelfStatus> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Status {
        #[serde(default)]
        backend_state: String,
        #[serde(rename = "Self")]
        this: Option<Node>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Node {
        #[serde(rename = "DNSName", default)]
        dns_name: String,
        #[serde(rename = "TailscaleIPs", default)]
        tailscale_ips: Vec<IpAddr>,
    }

    let (status, body) = get("/localapi/v0/status?peers=false").await?;
    if status != 200 {
        bail!("tailscaled answered {status} to status");
    }
    let parsed: Status = serde_json::from_slice(&body)?;
    let node = parsed.this;
    Ok(SelfStatus {
        backend_state: parsed.backend_state,
        dns_name: node
            .as_ref()
            .map(|node| node.dns_name.trim_end_matches('.').to_string())
            .filter(|name| !name.is_empty()),
        ips: node.map(|node| node.tailscale_ips).unwrap_or_default(),
    })
}

/// What `tailscale serve` is set up to do on this machine.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct ServeConfig {
    #[serde(rename = "TCP")]
    tcp: Option<HashMap<u16, serde_json::Value>>,
    /// Keyed by `host:port`.
    web: Option<BTreeMap<String, ServeSite>>,
    allow_funnel: Option<HashMap<String, bool>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct ServeSite {
    handlers: Option<HashMap<String, ServeHandler>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct ServeHandler {
    proxy: String,
}

impl ServeConfig {
    /// The tailnet-only HTTPS address whose root proxies to `port` here.
    pub fn https_url(&self, port: u16) -> Option<String> {
        let sites = self.web.as_ref()?;
        let (site, _) = sites.iter().find(|(site, config)| {
            let root = config.handlers.as_ref().and_then(|paths| paths.get("/"));
            root.is_some_and(|root| proxies_to(&root.proxy, port))
                && self.serves_https(site)
                && !self.is_public(site)
        })?;
        Some(format!("https://{}", site.trim_end_matches(":443")))
    }

    fn serves_https(&self, site: &str) -> bool {
        let port = site.rsplit(':').next().and_then(|port| port.parse().ok());
        port.zip(self.tcp.as_ref())
            .and_then(|(port, tcp): (u16, _)| tcp.get(&port))
            .is_some_and(|listener| listener["HTTPS"] == true)
    }

    /// Whether Funnel offers the site to the whole internet.
    fn is_public(&self, site: &str) -> bool {
        self.allow_funnel
            .as_ref()
            .is_some_and(|sites| sites.get(site) == Some(&true))
    }

    /// The first port from `start` that nothing is served on.
    fn free_port(&self, start: u16) -> Option<u16> {
        (start..=u16::MAX).find(|port| !self.tcp.as_ref().is_some_and(|tcp| tcp.contains_key(port)))
    }
}

fn proxies_to(target: &str, port: u16) -> bool {
    let target = target.split_once("://").map_or(target, |(_, rest)| rest);
    let target = target.trim_end_matches('/');
    ["127.0.0.1", "localhost", "[::1]"]
        .iter()
        .any(|host| target == format!("{host}:{port}"))
}

pub async fn serve_config() -> Result<ServeConfig> {
    let (status, body) = get("/localapi/v0/serve-config").await?;
    if status != 200 {
        bail!("tailscaled answered {status} to serve-config");
    }
    // No configuration at all is `null`.
    Ok(serde_json::from_slice::<Option<ServeConfig>>(&body)?.unwrap_or_default())
}

/// Serve local `port` over HTTPS to the tailnet. It gets a port of its own, so
/// nothing already being served is replaced.
pub async fn serve_https(port: u16) -> Result<()> {
    let https = serve_config()
        .await?
        .free_port(port.saturating_add(1))
        .ok_or_else(|| eyre!("no free port to serve on"))?;
    let run = Command::new("tailscale")
        .args(["serve", "--bg", &format!("--https={https}")])
        .arg(format!("http://127.0.0.1:{port}"))
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    // It waits forever when the tailnet has HTTPS certificates turned off.
    let output = timeout(SERVE_TIMEOUT, run).await.map_err(|_| {
        eyre!(
            "tailscale serve did not finish; check that HTTPS certificates are on under DNS in the Tailscale admin console"
        )
    })??;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        bail!("tailscale serve failed: {}", error.trim());
    }
    Ok(())
}

/// Another of this user's computers that is online on the tailnet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailnetPeer {
    pub dns_name: Option<String>,
    pub ip: Option<String>,
}

pub async fn peers() -> Result<Vec<TailnetPeer>> {
    let (status, body) = get("/localapi/v0/status").await?;
    if status != 200 {
        bail!("tailscaled answered {status} to status");
    }
    parse_peers(&body)
}

fn parse_peers(body: &[u8]) -> Result<Vec<TailnetPeer>> {
    #[derive(Deserialize)]
    struct Status {
        #[serde(rename = "Self")]
        this: Option<Node>,
        #[serde(rename = "Peer")]
        peers: Option<HashMap<String, Node>>,
    }
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Node {
        #[serde(rename = "DNSName")]
        dns_name: String,
        #[serde(rename = "TailscaleIPs")]
        ips: Option<Vec<IpAddr>>,
        #[serde(rename = "UserID")]
        user: i64,
        #[serde(rename = "Online")]
        online: bool,
    }
    let status: Status = serde_json::from_slice(body)?;
    // Other people's shared machines aren't ours to look around on.
    let user = status.this.map(|node| node.user);
    Ok(status
        .peers
        .unwrap_or_default()
        .into_values()
        .filter(|node| node.online && Some(node.user) == user)
        .map(|node| TailnetPeer {
            dns_name: Some(node.dns_name.trim_end_matches('.').to_string())
                .filter(|name| !name.is_empty()),
            ip: node
                .ips
                .into_iter()
                .flatten()
                .find(IpAddr::is_ipv4)
                .map(|ip| ip.to_string()),
        })
        .collect())
}

fn short_name(fqdn: &str) -> String {
    fqdn.split('.').next().unwrap_or(fqdn).to_string()
}

async fn get(path: &str) -> Result<(u16, Vec<u8>)> {
    let socket = SOCKETS
        .iter()
        .map(Path::new)
        .find(|path| path.exists())
        .ok_or_else(|| eyre!("tailscaled is not running (no LocalAPI socket)"))?;
    timeout(TIMEOUT, async {
        let mut stream = UnixStream::connect(socket).await?;
        // HTTP/1.0 keeps the reply simple: no chunking, closed when done.
        let request = format!("GET {path} HTTP/1.0\r\nHost: local-tailscaled.sock\r\n\r\n");
        stream.write_all(request.as_bytes()).await?;
        let mut response = Vec::new();
        stream.take(MAX_RESPONSE).read_to_end(&mut response).await?;
        parse_response(&response)
    })
    .await
    .map_err(|_| eyre!("tailscaled did not answer in time"))?
}

fn parse_response(response: &[u8]) -> Result<(u16, Vec<u8>)> {
    let split = response
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| eyre!("malformed LocalAPI response"))?;
    let head = std::str::from_utf8(&response[..split])?;
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| eyre!("malformed LocalAPI status line"))?;
    Ok((status, response[split + 4..].to_vec()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peers_are_your_own_machines_that_are_online() {
        let peers = parse_peers(
            br#"{"Self": {"UserID": 1}, "Peer": {
                "a": {"UserID": 1, "Online": true, "DNSName": "laptop.t.ts.net.", "TailscaleIPs": ["fd7a::1", "100.64.0.2"]},
                "b": {"UserID": 1, "Online": false, "DNSName": "old.t.ts.net."},
                "c": {"UserID": 2, "Online": true, "DNSName": "friend.x.ts.net."}
            }}"#,
        )
        .unwrap();
        assert_eq!(
            peers,
            [TailnetPeer {
                dns_name: Some("laptop.t.ts.net".into()),
                ip: Some("100.64.0.2".into()),
            }]
        );
        assert!(
            parse_peers(br#"{"Self": null, "Peer": null}"#)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn finds_the_https_address_serving_a_port() {
        let config: ServeConfig = serde_json::from_str(
            r#"{
                "TCP": {"443": {"HTTPS": true}, "8443": {"HTTPS": true}, "39124": {"HTTPS": true}, "80": {"HTTP": true}},
                "Web": {
                    "box.t.ts.net:443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:3000"}}},
                    "box.t.ts.net:80": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:39123"}}},
                    "box.t.ts.net:8443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:39123"}}},
                    "box.t.ts.net:39124": {"Handlers": {"/": {"Proxy": "http://localhost:39123/"}}}
                },
                "AllowFunnel": {"box.t.ts.net:8443": true}
            }"#,
        )
        .unwrap();
        // Not the plain HTTP one, nor the one Funnel makes public.
        assert_eq!(
            config.https_url(39123).as_deref(),
            Some("https://box.t.ts.net:39124")
        );
        assert_eq!(
            config.https_url(3000).as_deref(),
            Some("https://box.t.ts.net")
        );
        assert_eq!(config.https_url(4000), None);
        assert_eq!(config.free_port(39124), Some(39125));

        let empty: Option<ServeConfig> = serde_json::from_str("null").unwrap();
        assert_eq!(empty.unwrap_or_default().free_port(39124), Some(39124));
    }

    #[test]
    fn parses_http_responses() {
        let (status, body) =
            parse_response(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{}").unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"{}");
        assert!(parse_response(b"garbage").is_err());
        assert_eq!(short_name("laptop.tail1234.ts.net."), "laptop");
    }
}
