//! Finding qBittorrent on this machine.
//!
//! Linux says which user owns each listening socket, so the ports of a running
//! qBittorrent can be found without reading its (usually private) settings.

use std::{collections::BTreeSet, fs, os::unix::fs::MetadataExt, path::Path};

/// Where containers and other setups usually publish the web UI.
const USUAL_PORTS: [u16; 4] = [8080, 8081, 8090, 8999];
/// A user with more listeners than this is a person, not a service.
const MAX_PORTS: usize = 48;

/// Addresses on this machine worth asking, most likely first.
pub fn candidates(own_port: u16) -> Vec<String> {
    let processes = processes();
    if processes.is_empty() {
        return Vec::new();
    }
    let listeners = ["/proc/net/tcp", "/proc/net/tcp6"]
        .into_iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .flat_map(|table| listeners(&table))
        .collect::<Vec<_>>();
    let mut ports = Vec::new();
    for process in &processes {
        let sockets = sockets(process.pid);
        let owned = listeners.iter().filter(|listener| match &sockets {
            // One of our own user's processes: these are exactly its sockets.
            Some(sockets) => sockets.contains(&listener.inode),
            // Another user's, usually one that only runs qBittorrent.
            None => listener.uid == process.uid,
        });
        ports.extend(owned.map(|listener| listener.port).take(MAX_PORTS));
    }
    // A container's sockets belong to something else entirely.
    let open = |port: &u16| listeners.iter().any(|listener| listener.port == *port);
    ports.extend(USUAL_PORTS.into_iter().filter(open));
    let mut seen = BTreeSet::from([own_port]);
    ports.retain(|port| seen.insert(*port));
    ports
        .into_iter()
        .map(|port| format!("http://127.0.0.1:{port}"))
        .collect()
}

struct Process {
    pid: u32,
    uid: u32,
}

/// Every running qBittorrent: headless ones first, then the oldest.
fn processes() -> Vec<Process> {
    let mut found = Vec::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        // Linux cuts process names off at 15 characters.
        let headless = match fs::read_to_string(path.join("comm")) {
            Ok(name) if name.trim() == "qbittorrent-nox" => true,
            Ok(name) if name.trim() == "qbittorrent" => false,
            _ => continue,
        };
        if let Ok(meta) = fs::metadata(&path) {
            let uid = meta.uid();
            found.push((!headless, pid, Process { pid, uid }));
        }
    }
    found.sort_by_key(|(graphical, pid, _)| (*graphical, *pid));
    found.into_iter().map(|(_, _, process)| process).collect()
}

/// The inodes of a process's sockets, if it lets us look.
fn sockets(pid: u32) -> Option<BTreeSet<u64>> {
    let entries = fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
    let inode = |link: std::path::PathBuf| {
        let name = link.to_str()?.strip_prefix("socket:[")?;
        name.strip_suffix(']')?.parse().ok()
    };
    Some(
        entries
            .flatten()
            .filter_map(|entry| fs::read_link(entry.path()).ok())
            .filter_map(inode)
            .collect(),
    )
}

#[derive(Debug, PartialEq)]
struct Listener {
    uid: u32,
    port: u16,
    inode: u64,
}

/// The listening sockets in a `/proc/net/tcp` table.
fn listeners(table: &str) -> Vec<Listener> {
    const LISTEN: &str = "0A";
    let read = |line: &str| {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        let port = fields.get(1)?.rsplit(':').next()?;
        (*fields.get(3)? == LISTEN).then_some(())?;
        Some(Listener {
            uid: fields.get(7)?.parse().ok()?,
            port: u16::from_str_radix(port, 16).ok()?,
            inode: fields.get(9)?.parse().ok()?,
        })
    };
    table.lines().skip(1).filter_map(read).collect()
}

/// Whether a network interface carries a VPN tunnel.
pub fn is_tunnel(interface: &str) -> bool {
    const NAMES: [&str; 8] = [
        "wg", "tun", "tap", "proton", "ppp", "nordlynx", "mullvad", "utun",
    ];
    let system = Path::new("/sys/class/net").join(interface);
    NAMES.iter().any(|name| interface.starts_with(name))
        || system.join("tun_flags").exists()
        || fs::read_to_string(system.join("uevent"))
            .is_ok_and(|uevent| uevent.contains("DEVTYPE=wireguard"))
}

pub fn interface_exists(interface: &str) -> bool {
    interface.is_empty() || Path::new("/sys/class/net").join(interface).exists()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_listening_ports_and_their_owners() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000:2327 00000000:0000 0A 00000000:00000000 00:00000000 00000000   942        0 77 1
   1: 0100007F:1F90 0100007F:9999 01 00000000:00000000 00:00000000 00000000  1000        0 1 1";
        let expected = Listener {
            uid: 942,
            port: 8999,
            inode: 77,
        };
        assert_eq!(listeners(table), [expected]);
    }

    #[test]
    fn knows_tunnels_by_name() {
        assert!(is_tunnel("wg-proton"));
        assert!(is_tunnel("tun0"));
        assert!(!is_tunnel("enp6s0"));
        assert!(interface_exists(""));
    }
}
