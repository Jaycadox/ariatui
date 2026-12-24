//! Pairing a phone: the address it should use, packed into an `ariatui://`
//! link that desktop UIs show as a QR code.
//!
//! The code carries no secret. Access still depends on where the phone
//! connects from, so each route also says what would stop it from working and
//! which request fixes that.

use std::{
    net::{IpAddr, Ipv4Addr},
    sync::LazyLock,
};

use color_eyre::eyre::{Result, eyre};
use ipnet::{IpNet, Ipv4Net};
use qrcode::{Color, EcLevel, QrCode};
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{access, validate_bind_address};
use crate::api::{LanAddress, PairVia, Request, SettingsPatch, WebUiPatch, WebUiSnapshot};

/// This machine's name, as people know it.
pub static HOST_NAME: LazyLock<String> = LazyLock::new(|| {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_string())
        .ok()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "AriaTUI".into())
});

/// Identifies this machine to a phone, so pairing again over another route
/// updates the entry it has. Hashed because the raw machine ID is private.
pub static DEVICE_ID: LazyLock<String> = LazyLock::new(|| {
    let machine = std::fs::read_to_string("/etc/machine-id").unwrap_or_default();
    let seed = match machine.trim() {
        "" => HOST_NAME.as_str(),
        machine => machine,
    };
    Sha256::digest(format!("ariatui-device:{seed}"))[..5]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
});

/// One way for a phone to reach this machine.
#[derive(Debug, Clone, Serialize)]
pub struct Route {
    pub via: PairVia,
    /// The address the phone will use, once known.
    pub url: Option<String>,
    /// What the QR code says. Only set when the phone could connect.
    pub link: Option<String>,
    pub problem: Option<String>,
    pub fix: Option<Fix>,
}

/// A request that clears a route's problem.
#[derive(Debug, Clone, Serialize)]
pub struct Fix {
    pub label: String,
    pub request: Request,
}

type Problem = (String, Option<Fix>);

fn fix(label: impl Into<String>, patch: WebUiPatch) -> Option<Fix> {
    Some(Fix {
        label: label.into(),
        request: Request::UpdateSettings(SettingsPatch {
            web_ui: Some(patch),
            ..Default::default()
        }),
    })
}

pub fn routes(web: &WebUiSnapshot) -> Vec<Route> {
    PairVia::ALL.iter().map(|via| route(web, *via)).collect()
}

pub fn route(web: &WebUiSnapshot, via: PairVia) -> Route {
    let url = address(web, via);
    let (problem, fix) = match problem(web, via) {
        Some((problem, fix)) => (Some(problem), fix),
        None => (None, None),
    };
    Route {
        via,
        link: url
            .as_deref()
            .filter(|_| problem.is_none())
            .map(|url| link(web, url)),
        url,
        problem,
        fix,
    }
}

fn address(web: &WebUiSnapshot, via: PairVia) -> Option<String> {
    let http = |ip: &str| format!("http://{ip}:{}", web.port);
    match via {
        PairVia::Lan => web.lan.as_ref().map(|lan| http(&lan.ip)),
        PairVia::Tailscale => web
            .tailscale
            .ips
            .iter()
            .find(|ip| ip.parse::<Ipv4Addr>().is_ok())
            .map(|ip| http(ip)),
        PairVia::Https => web.tailscale.https_url.clone(),
    }
}

/// The first thing that would stop a phone from connecting this way.
fn problem(web: &WebUiSnapshot, via: PairVia) -> Option<Problem> {
    if !web.enabled {
        let patch = WebUiPatch {
            enabled: Some(true),
            ..Default::default()
        };
        return Some((
            "The web UI is off, and phones connect through it.".into(),
            fix("Turn on the web UI", patch),
        ));
    }
    if via != PairVia::Lan {
        if !web.tailscale.running {
            return Some(("Tailscale isn't running on this machine.".into(), None));
        }
        if !web.allow_tailnet {
            let patch = WebUiPatch {
                allow_tailnet: Some(true),
                ..Default::default()
            };
            return Some((
                "Devices on your tailnet aren't let in.".into(),
                fix("Let tailnet devices in", patch),
            ));
        }
    }
    let bind = validate_bind_address(&web.bind_address).ok()?;
    if via == PairVia::Https {
        if !(bind.is_unspecified() || bind.is_loopback()) {
            return Some(listen_everywhere(web));
        }
        return web.tailscale.https_url.is_none().then(|| {
            (
                "Tailscale isn't serving AriaTUI over HTTPS yet.".into(),
                Some(Fix {
                    label: "Set up HTTPS".into(),
                    request: Request::EnableHttps,
                }),
            )
        });
    }
    let Some(ip) = address_ip(web, via) else {
        let what = match via {
            PairVia::Lan => "This machine has no local network address.",
            _ => "Tailscale hasn't given this machine an address yet.",
        };
        return Some((what.into(), None));
    };
    if !bind.is_unspecified() && bind != ip {
        return Some(listen_everywhere(web));
    }
    let lan = web.lan.as_ref().filter(|_| via == PairVia::Lan)?;
    let network: IpNet = lan.network.parse().ok()?;
    let trusted = access::parse_networks(&web.trusted_networks).unwrap_or_default();
    if trusted.iter().any(|known| known.contains(&network)) {
        return None;
    }
    let mut networks = web.trusted_networks.clone();
    networks.push(lan.network.clone());
    let patch = WebUiPatch {
        trusted_networks: Some(networks),
        ..Default::default()
    };
    Some((
        format!(
            "{} isn't a trusted network. Trusting it lets every device on it control AriaTUI.",
            lan.network
        ),
        fix(format!("Trust {}", lan.network), patch),
    ))
}

fn address_ip(web: &WebUiSnapshot, via: PairVia) -> Option<IpAddr> {
    let url = reqwest::Url::parse(&address(web, via)?).ok()?;
    url.host_str()?.parse().ok()
}

fn listen_everywhere(web: &WebUiSnapshot) -> Problem {
    let patch = WebUiPatch {
        bind_address: Some("0.0.0.0".into()),
        ..Default::default()
    };
    (
        format!(
            "The web UI only listens on {}, which a phone can't reach this way.",
            web.bind_address
        ),
        fix("Listen on every address", patch),
    )
}

fn link(web: &WebUiSnapshot, url: &str) -> String {
    let query = reqwest::Url::parse_with_params(
        "ariatui://pair",
        [
            ("id", web.device_id.as_str()),
            ("name", web.host_name.as_str()),
        ],
    )
    .expect("a constant base always parses");
    // `:` and `/` are legal in a query; leaving them alone keeps the code small.
    format!("{query}&url={url}")
}

/// A QR code as rows of dark modules, without the quiet zone.
pub fn qr(text: &str) -> Result<Vec<Vec<bool>>> {
    let code = QrCode::with_error_correction_level(text, EcLevel::L)
        .map_err(|error| eyre!("could not make a QR code: {error}"))?;
    Ok(code
        .to_colors()
        .chunks(code.width())
        .map(|row| row.iter().map(|module| *module == Color::Dark).collect())
        .collect())
}

/// One SVG path covering the dark modules, in module units.
pub fn qr_svg_path(modules: &[Vec<bool>]) -> String {
    let mut path = String::new();
    for (y, row) in modules.iter().enumerate() {
        let mut x = 0;
        while x < row.len() {
            let run = row[x..].iter().take_while(|dark| **dark).count();
            if run > 0 {
                path.push_str(&format!("M{x} {y}h{run}v1h-{run}z"));
            }
            x += run.max(1);
        }
    }
    path
}

/// Blank modules around a QR code drawn in a terminal.
const TERMINAL_MARGIN: isize = 2;

/// The code as half-block characters, two modules per row. Draw it black on
/// white: scanners expect that whatever the terminal theme is.
pub fn qr_text(modules: &[Vec<bool>]) -> Vec<String> {
    let size = modules.len() as isize;
    let dark = |x: isize, y: isize| {
        (0..size).contains(&x) && (0..size).contains(&y) && modules[y as usize][x as usize]
    };
    let span = -TERMINAL_MARGIN..size + TERMINAL_MARGIN;
    span.clone()
        .step_by(2)
        .map(|y| {
            span.clone()
                .map(|x| match (dark(x, y), dark(x, y + 1)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                })
                .collect()
        })
        .collect()
}

/// This machine's address on the local network: the interface carrying the
/// default route if it is a real one, not a VPN, container, or VM bridge.
pub fn lan_address() -> Option<LanAddress> {
    let routes = std::fs::read_to_string("/proc/net/route").unwrap_or_default();
    let metrics = default_route_metrics(&routes);
    interfaces()
        .into_iter()
        .filter(|(_, net)| net.addr().is_private())
        .min_by_key(|(name, _)| {
            let physical = std::path::Path::new("/sys/class/net")
                .join(name)
                .join("device")
                .exists();
            let metric = metrics
                .iter()
                .find(|(interface, _)| interface == name)
                .map_or(u32::MAX, |(_, metric)| *metric);
            (!physical, metric)
        })
        .map(|(_, net)| LanAddress {
            ip: net.addr().to_string(),
            network: net.trunc().to_string(),
        })
}

/// `(interface, metric)` for each default route in `/proc/net/route`.
fn default_route_metrics(routes: &str) -> Vec<(String, u32)> {
    routes
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            let default = fields.get(1) == Some(&"00000000") && fields.get(7) == Some(&"00000000");
            default.then(|| Some((fields[0].to_string(), fields.get(6)?.parse().ok()?)))?
        })
        .collect()
}

/// IPv4 interfaces that are up, excluding loopback and point-to-point tunnels.
fn interfaces() -> Vec<(String, Ipv4Net)> {
    let mut found = Vec::new();
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: getifaddrs fills `list` with a linked list that stays valid
    // until freeifaddrs; address pointers are checked for null and family
    // before being read as IPv4.
    unsafe {
        if libc::getifaddrs(&mut list) != 0 {
            return found;
        }
        let mut next = list;
        while let Some(entry) = next.as_ref() {
            next = entry.ifa_next;
            let flags = entry.ifa_flags as libc::c_int;
            let usable = flags & libc::IFF_UP != 0
                && flags & libc::IFF_RUNNING != 0
                && flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) == 0;
            if !usable || entry.ifa_addr.is_null() || entry.ifa_netmask.is_null() {
                continue;
            }
            if libc::c_int::from((*entry.ifa_addr).sa_family) != libc::AF_INET {
                continue;
            }
            let ipv4 = |address: *const libc::sockaddr| {
                let raw = (*address.cast::<libc::sockaddr_in>()).sin_addr.s_addr;
                Ipv4Addr::from(u32::from_be(raw))
            };
            let name = std::ffi::CStr::from_ptr(entry.ifa_name)
                .to_string_lossy()
                .into_owned();
            if let Ok(net) = Ipv4Net::with_netmask(ipv4(entry.ifa_addr), ipv4(entry.ifa_netmask)) {
                found.push((name, net));
            }
        }
        libc::freeifaddrs(list);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::TailscaleStatus;

    fn web() -> WebUiSnapshot {
        WebUiSnapshot {
            enabled: true,
            bind_address: "0.0.0.0".into(),
            port: 39123,
            allow_tailnet: true,
            trusted_networks: vec!["192.168.0.0/16".into()],
            host_name: "my desktop".into(),
            device_id: "ab12".into(),
            lan: Some(LanAddress {
                ip: "192.168.1.5".into(),
                network: "192.168.1.0/24".into(),
            }),
            tailscale: TailscaleStatus {
                running: true,
                ips: vec!["fd7a:115c:a1e0::1".into(), "100.64.0.9".into()],
                https_url: Some("https://box.tail1.ts.net:39124".into()),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn each_route_links_to_its_own_address() {
        let links = routes(&web())
            .into_iter()
            .map(|route| route.link.expect("ready"))
            .collect::<Vec<_>>();
        assert_eq!(
            links,
            [
                "ariatui://pair?id=ab12&name=my+desktop&url=http://192.168.1.5:39123",
                "ariatui://pair?id=ab12&name=my+desktop&url=http://100.64.0.9:39123",
                "ariatui://pair?id=ab12&name=my+desktop&url=https://box.tail1.ts.net:39124",
            ]
        );
    }

    #[test]
    fn an_untrusted_lan_is_not_opened_silently() {
        let mut web = web();
        web.trusted_networks = vec!["10.0.0.0/8".into()];
        let route = route(&web, PairVia::Lan);
        assert!(route.link.is_none());
        let Request::UpdateSettings(patch) = route.fix.unwrap().request else {
            panic!("expected a settings change");
        };
        assert_eq!(
            patch.web_ui.unwrap().trusted_networks.unwrap(),
            ["10.0.0.0/8", "192.168.1.0/24"]
        );
    }

    #[test]
    fn problems_name_what_is_missing() {
        let mut off = web();
        off.enabled = false;
        assert!(routes(&off).iter().all(|route| route.link.is_none()));

        let mut loopback = web();
        loopback.bind_address = "127.0.0.1".into();
        assert!(route(&loopback, PairVia::Lan).fix.is_some());
        assert!(route(&loopback, PairVia::Tailscale).fix.is_some());
        assert!(route(&loopback, PairVia::Https).link.is_some());

        let mut plain = web();
        plain.tailscale.https_url = None;
        assert!(matches!(
            route(&plain, PairVia::Https).fix.unwrap().request,
            Request::EnableHttps
        ));

        let mut stopped = web();
        stopped.tailscale.running = false;
        assert!(route(&stopped, PairVia::Tailscale).fix.is_none());
        assert!(route(&stopped, PairVia::Lan).link.is_some());
    }

    #[test]
    fn qr_renderings_agree() {
        let modules = qr("ariatui://pair?url=http://100.64.0.9:39123").unwrap();
        let dark = modules.iter().flatten().filter(|dark| **dark).count();
        let path = qr_svg_path(&modules);
        let drawn: usize = path
            .split('h')
            .skip(1)
            .filter_map(|part| part.split('v').next()?.parse::<usize>().ok())
            .sum();
        assert_eq!(drawn, dark);
        let text = qr_text(&modules).concat();
        let blocks = text.chars().map(|ch| match ch {
            '█' => 2,
            '▀' | '▄' => 1,
            _ => 0,
        });
        assert_eq!(blocks.sum::<usize>(), dark);
    }

    #[test]
    fn default_routes_are_read_with_their_metric() {
        let table = "Iface\tDestination\tGateway\tFlags\tRefCnt\tUse\tMetric\tMask\tMTU\n\
            enp6s0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\t0\n\
            enp6s0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\t0\n\
            wlp7s0\t00000000\t0101A8C0\t0003\t0\t0\t600\t00000000\t0\n";
        assert_eq!(
            default_route_metrics(table),
            [("enp6s0".to_string(), 100), ("wlp7s0".to_string(), 600)]
        );
    }
}
