//! Crash-safe file persistence shared by every state file the daemon keeps.

use std::{
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

use color_eyre::eyre::{Context, Result};
use serde::{Serialize, de::DeserializeOwned};
use tracing::warn;

/// Replace `path` with `bytes` atomically: write a sibling temp file, flush
/// it to disk, then rename it over the original.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    write_with(path, bytes, false)
}

fn write_with(path: &Path, bytes: &[u8], private: bool) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .wrap_err_with(|| format!("failed to create {}", parent.display()))?;
    }
    let tmp = temp_path(path);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    if private {
        // Never readable by others, not even for a moment.
        options.mode(0o600);
    }
    let mut file = options
        .open(&tmp)
        .wrap_err_with(|| format!("failed to write {}", tmp.display()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .wrap_err_with(|| format!("failed to write {}", tmp.display()))?;
    fs::rename(&tmp, path).wrap_err_with(|| format!("failed to replace {}", path.display()))
}

pub fn save_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    write_atomic(path, &serde_json::to_vec_pretty(value)?)
}

/// Like [`save_json`], for files that hold secrets.
pub fn save_private_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    write_with(path, &serde_json::to_vec_pretty(value)?, true)
}

/// Load a JSON state file. A missing file is the default; a corrupt one is
/// moved aside (so it can be inspected) and replaced by the default rather
/// than keeping the daemon from starting.
pub fn load_json<T: DeserializeOwned + Default>(path: &Path) -> T {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return T::default(),
        Err(error) => {
            warn!("failed to read {}: {error}", path.display());
            return T::default();
        }
    };
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return T::default();
    }
    match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(error) => {
            let backup = path.with_extension("corrupt");
            warn!(
                "{} is unreadable ({error}); moved it to {}",
                path.display(),
                backup.display()
            );
            let _ = fs::rename(path, backup);
            T::default()
        }
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    path.with_file_name(name)
}

/// A value mirrored to a JSON file. Edits mark it dirty; `flush` writes it
/// once no matter how many edits happened since the last flush.
#[derive(Debug)]
pub struct JsonFile<T> {
    path: PathBuf,
    value: T,
    dirty: bool,
}

impl<T: Serialize + DeserializeOwned + Default> JsonFile<T> {
    pub fn load(path: PathBuf) -> Self {
        let value = load_json(&path);
        Self {
            path,
            value,
            dirty: false,
        }
    }

    pub fn get(&self) -> &T {
        &self.value
    }

    /// Edit the value. The closure reports whether it changed anything.
    pub fn edit<R>(&mut self, edit: impl FnOnce(&mut T) -> R) -> R
    where
        R: Changed,
    {
        let result = edit(&mut self.value);
        self.dirty |= result.changed();
        result
    }

    pub fn flush(&mut self) {
        if !self.dirty {
            return;
        }
        match save_json(&self.path, &self.value) {
            Ok(()) => self.dirty = false,
            Err(error) => warn!("failed to save {}: {error:#}", self.path.display()),
        }
    }
}

/// What an edit closure returns to say whether the file needs rewriting.
pub trait Changed {
    fn changed(&self) -> bool;
}

impl Changed for bool {
    fn changed(&self) -> bool {
        *self
    }
}

impl<T> Changed for (bool, T) {
    fn changed(&self) -> bool {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_files_are_set_aside() {
        let dir = std::env::temp_dir().join(format!("ariatui-persist-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        fs::write(&path, b"{ not json").unwrap();
        let value: std::collections::HashMap<String, u32> = load_json(&path);
        assert!(value.is_empty());
        assert!(dir.join("state.corrupt").exists());

        save_json(&path, &std::collections::HashMap::from([("a", 1)])).unwrap();
        let value: std::collections::HashMap<String, u32> = load_json(&path);
        assert_eq!(value["a"], 1);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn secrets_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ariatui-private-{}", std::process::id()));
        let path = dir.join("secret.json");
        save_private_json(&path, &1).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        fs::remove_dir_all(&dir).unwrap();
    }
}
