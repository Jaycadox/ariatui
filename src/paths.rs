use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use color_eyre::eyre::{Context, Result, eyre};
use directories::ProjectDirs;

/// Where every file AriaTUI reads or writes lives.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub state_dir: PathBuf,
    /// Per-boot files: the socket and the daemon lock. Private to the user.
    pub runtime_dir: PathBuf,
    pub config_file: PathBuf,
    pub state_file: PathBuf,
    pub socket_path: PathBuf,
    /// Held (flock) by the running daemon; contains its pid and build.
    pub daemon_lock_file: PathBuf,
    pub history_file: PathBuf,
    pub torrent_session_dir: PathBuf,
    pub aria2_session_file: PathBuf,
    pub retry_state_file: PathBuf,
    pub queue_state_file: PathBuf,
    /// How to reach qBittorrent, with its password. Private to the user.
    pub qbittorrent_file: PathBuf,
    /// What was learned about the line's speed.
    pub eta_file: PathBuf,
    /// A month of the Starlink connection, minute by minute.
    pub starlink_file: PathBuf,
    /// Other servers the TUI and CLI manage from here.
    pub servers_file: PathBuf,
    pub user_service_file: PathBuf,
    pub system_service_file: PathBuf,
}

impl AppPaths {
    pub fn discover() -> Result<Self> {
        let dirs = ProjectDirs::from("dev", "jayphen", "ariatui")
            .ok_or_else(|| eyre!("failed to determine XDG directories (is HOME set?)"))?;
        let config_dir = dirs.config_dir().to_path_buf();
        let state_dir = dirs
            .state_dir()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| dirs.data_local_dir().join("state"));
        let runtime_dir = dirs
            .runtime_dir()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| state_dir.join("run"));
        let user_service_file = config_dir
            .parent()
            .unwrap_or(&config_dir)
            .join("systemd/user/ariatui-daemon.service");
        Ok(Self::layout(
            config_dir,
            state_dir,
            runtime_dir,
            user_service_file,
        ))
    }

    fn layout(
        config_dir: PathBuf,
        state_dir: PathBuf,
        runtime_dir: PathBuf,
        user_service_file: PathBuf,
    ) -> Self {
        Self {
            config_file: config_dir.join("config.toml"),
            state_file: state_dir.join("state.toml"),
            socket_path: runtime_dir.join("daemon.sock"),
            daemon_lock_file: runtime_dir.join("daemon.lock"),
            history_file: state_dir.join("history.json"),
            torrent_session_dir: state_dir.join("rqbit-session"),
            aria2_session_file: state_dir.join("aria2.session"),
            retry_state_file: state_dir.join("retry-state.json"),
            queue_state_file: state_dir.join("queue-state.json"),
            qbittorrent_file: state_dir.join("qbittorrent.json"),
            eta_file: state_dir.join("eta-model.json"),
            starlink_file: state_dir.join("starlink-history.bin"),
            servers_file: state_dir.join("servers.json"),
            user_service_file,
            system_service_file: PathBuf::from("/etc/systemd/system/ariatui-daemon.service"),
            config_dir,
            state_dir,
            runtime_dir,
        }
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        for dir in [&self.config_dir, &self.state_dir, &self.runtime_dir] {
            fs::create_dir_all(dir)
                .wrap_err_with(|| format!("failed to create {}", dir.display()))?;
        }
        // The socket lives here; nobody else needs to list or traverse it.
        fs::set_permissions(&self.runtime_dir, fs::Permissions::from_mode(0o700))
            .wrap_err_with(|| format!("failed to secure {}", self.runtime_dir.display()))
    }
}
