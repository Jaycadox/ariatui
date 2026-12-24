//! The other AriaTUI servers this user manages from here.
//!
//! The TUI and CLI talk to their own machine's daemon by default. Any server
//! in this list can take its place, over the web UI's HTTP API. Access works
//! as it does for browsers and phones: by where the connection comes from.

use std::path::Path;

use color_eyre::eyre::Result;
use serde::{Deserialize, Serialize};

use crate::{
    api::ApiError,
    daemon::fleet::{Fleet, normalize},
    persist,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Server {
    pub name: String,
    pub url: String,
    /// The machine itself, whatever its address is.
    pub device_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerBook {
    pub servers: Vec<Server>,
}

impl ServerBook {
    pub fn load(path: &Path) -> Self {
        persist::load_json(path)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        persist::save_json(path, self)
    }

    /// Add a server, or update the address of one that is already there.
    pub fn add(&mut self, server: Server) {
        match self
            .servers
            .iter_mut()
            .find(|known| known.device_id == server.device_id)
        {
            Some(known) => *known = server,
            None => self.servers.push(server),
        }
    }

    pub fn find(&self, name: &str) -> Option<&Server> {
        self.servers
            .iter()
            .find(|server| server.name.eq_ignore_ascii_case(name.trim()))
    }

    pub fn remove(&mut self, name: &str) -> bool {
        let before = self.servers.len();
        self.servers
            .retain(|server| !server.name.eq_ignore_ascii_case(name.trim()));
        self.servers.len() != before
    }
}

/// Understands addresses and the links from pairing QR codes.
fn address(input: &str) -> Result<String, ApiError> {
    let input = input.trim();
    if input.is_empty() {
        return Err(ApiError::invalid("type a server's name or address"));
    }
    if input.starts_with("ariatui:") {
        let url = reqwest::Url::parse(input).ok().and_then(|link| {
            let mut pairs = link.query_pairs();
            pairs.find_map(|(key, value)| (key == "url").then(|| value.into_owned()))
        });
        return url
            .ok_or_else(|| ApiError::invalid("that pairing link has no address"))
            .and_then(|url| normalize(&url));
    }
    normalize(input.trim_end_matches('/'))
}

/// Ask an address who it is.
pub async fn identify(input: &str, name: &str) -> Result<Server, ApiError> {
    let url = address(input)?;
    let shared = Fleet::new().schedule(&url).await?;
    let name = match name.trim() {
        "" => shared.host_name,
        name => name.to_string(),
    };
    Ok(Server {
        name,
        url,
        device_id: shared.device_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(name: &str, url: &str, id: &str) -> Server {
        Server {
            name: name.into(),
            url: url.into(),
            device_id: id.into(),
        }
    }

    #[test]
    fn a_machine_is_kept_once_whatever_its_address() {
        let mut book = ServerBook::default();
        book.add(server("nas", "http://nas:39123", "1"));
        book.add(server("nas", "http://100.64.0.9:39123", "1"));
        book.add(server("desk", "http://desk:39123", "2"));
        assert_eq!(book.servers.len(), 2);
        assert_eq!(book.find("NAS").unwrap().url, "http://100.64.0.9:39123");
        assert_eq!(address("box").unwrap(), "http://box:39123");
        assert!(book.remove("Nas") && !book.remove("nas"));
    }

    #[test]
    fn pairing_links_are_addresses_too() {
        let link = "ariatui://pair?id=ab&name=my+desktop&url=http://192.168.1.5:39123";
        assert_eq!(address(link).unwrap(), "http://192.168.1.5:39123");
        assert!(address("ariatui://pair?id=ab").is_err());
        assert!(address(" ").is_err());
    }
}
