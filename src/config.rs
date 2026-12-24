//! `config.toml`: install-time defaults that rarely change.

use std::path::Path;

use color_eyre::eyre::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::{paths::AppPaths, persist};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub daemon: DaemonConfig,
    pub ui: UiConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonConfig {
    /// How often aria2 and the torrent engine are polled.
    pub poll_interval_ms: u64,
    pub rpc_request_timeout_secs: u64,
    /// Overrides the Unix socket location when not empty.
    pub socket_path: String,
    /// Maximum automatic HTTP connections per file. Zero leaves aria2 defaults.
    pub auto_connections: u8,
    pub aria2_bin: String,
    /// How many finished downloads aria2 itself remembers.
    pub stopped_history_limit: usize,
    /// Page size when listing aria2's waiting queue.
    pub waiting_limit: usize,
    /// aria2's and the torrent engine's base folder.
    pub download_dir: String,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            poll_interval_ms: 1000,
            rpc_request_timeout_secs: 5,
            socket_path: String::new(),
            auto_connections: 8,
            aria2_bin: "aria2c".into(),
            stopped_history_limit: 50,
            waiting_limit: 100,
            download_dir: "~/Downloads".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub show_details_by_default: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            show_details_by_default: true,
        }
    }
}

impl AppConfig {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if !path.exists() {
            let config = Self::default();
            persist::write_atomic(path, toml::to_string_pretty(&config)?.as_bytes())?;
            return Ok(config);
        }
        let contents = std::fs::read_to_string(path)
            .wrap_err_with(|| format!("failed to read {}", path.display()))?;
        toml::from_str(&contents).wrap_err_with(|| format!("failed to parse {}", path.display()))
    }

    /// Apply overrides that relocate files.
    pub fn apply_to(&self, paths: &mut AppPaths) {
        let socket = self.daemon.socket_path.trim();
        if !socket.is_empty() {
            paths.socket_path = crate::routing::expand_home(socket);
        }
    }
}
