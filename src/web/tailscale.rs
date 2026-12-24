//! A tiny client for tailscaled's LocalAPI, which answers "which tailnet
//! device and user is this address?" and "what is this machine called?".
//!
//! tailscaled lets any local user make these read-only queries over its
//! Unix socket, so no credentials are needed.

use std::{net::IpAddr, path::Path, time::Duration};

use color_eyre::eyre::{Result, bail, eyre};
use serde::Deserialize;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    time::timeout,
};

const SOCKETS: [&str; 2] = [
    "/run/tailscale/tailscaled.sock",
    "/var/run/tailscale/tailscaled.sock",
];
const TIMEOUT: Duration = Duration::from_secs(2);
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
        #[serde(default)]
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
    fn parses_http_responses() {
        let (status, body) =
            parse_response(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{}").unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"{}");
        assert!(parse_response(b"garbage").is_err());
        assert_eq!(short_name("laptop.tail1234.ts.net."), "laptop");
    }
}
