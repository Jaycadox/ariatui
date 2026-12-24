//! The daemon's single-instance lock, which doubles as a marker telling
//! clients which daemon is running.

use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, Write},
    os::fd::AsRawFd,
    path::Path,
};

use color_eyre::eyre::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunningDaemon {
    pub pid: u32,
    pub build_id: String,
    pub executable: String,
}

/// Held for the daemon's lifetime; the kernel releases it when the process
/// exits, however it exits.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    pub fn acquire(path: &Path, info: &RunningDaemon) -> Result<Self> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .wrap_err_with(|| format!("failed to open {}", path.display()))?;
        if !try_lock(&file) {
            let holder = read_info(&mut file)
                .map(|info| format!(" (pid {})", info.pid))
                .unwrap_or_default();
            bail!("another AriaTUI daemon is already running{holder}");
        }
        file.set_len(0)?;
        file.rewind()?;
        file.write_all(&serde_json::to_vec(info)?)?;
        file.sync_all()?;
        Ok(Self { _file: file })
    }
}

/// The running daemon's info, or `None` when no daemon holds the lock.
pub fn running(path: &Path) -> Option<RunningDaemon> {
    let mut file = File::open(path).ok()?;
    if try_lock(&file) {
        // We got the lock, so nobody is running. Dropping the file unlocks.
        return None;
    }
    read_info(&mut file)
}

fn try_lock(file: &File) -> bool {
    // SAFETY: flock on a file descriptor we own.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

fn read_info(file: &mut File) -> Option<RunningDaemon> {
    let mut contents = String::new();
    file.rewind().ok()?;
    file.read_to_string(&mut contents).ok()?;
    serde_json::from_str(&contents).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_lock_fails_and_reports_the_holder() {
        let path = std::env::temp_dir().join(format!("ariatui-lock-{}", std::process::id()));
        let info = RunningDaemon {
            pid: 42,
            build_id: "test".into(),
            executable: "/bin/ariatui".into(),
        };
        assert!(running(&path).is_none());
        let lock = InstanceLock::acquire(&path, &info).unwrap();
        assert_eq!(running(&path).unwrap().pid, 42);
        let error = InstanceLock::acquire(&path, &info).unwrap_err();
        assert!(error.to_string().contains("pid 42"));
        drop(lock);
        assert!(running(&path).is_none());
        let _ = std::fs::remove_file(path);
    }
}
