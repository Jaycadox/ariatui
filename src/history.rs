use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::api::{DownloadItem, DownloadStatus};

/// `history.json`: finished downloads, newest first. aria2 forgets finished
/// downloads quickly and the torrent engine forgets removed ones, so the
/// daemon keeps its own record.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct HistoryFile {
    pub items: Vec<DownloadItem>,
}

impl HistoryFile {
    /// Collapse duplicate attempts that older builds could leave behind.
    pub fn repair(&mut self) -> bool {
        let canonical = deduplicate(self.items.clone());
        let changed = canonical != self.items;
        self.items = canonical;
        changed
    }
}

pub fn merge_terminal_events(
    existing: &[DownloadItem],
    stopped: impl IntoIterator<Item = DownloadItem>,
) -> Vec<DownloadItem> {
    let mut by_gid = existing
        .iter()
        .cloned()
        .map(|item| (item.gid.clone(), item))
        .collect::<HashMap<_, _>>();
    let mut new_gids = Vec::new();

    for item in stopped {
        if !is_persistable(&item) {
            continue;
        }
        if !by_gid.contains_key(&item.gid) {
            new_gids.push(item.gid.clone());
        }
        by_gid.insert(item.gid.clone(), item);
    }

    let mut merged = Vec::with_capacity(by_gid.len());
    for gid in new_gids.into_iter().rev() {
        if let Some(item) = by_gid.remove(&gid) {
            merged.push(item);
        }
    }
    for item in existing {
        if let Some(item) = by_gid.remove(&item.gid) {
            merged.push(item);
        }
    }
    merged.extend(by_gid.into_values());
    deduplicate(merged)
}

pub fn remove(items: &mut Vec<DownloadItem>, gid: &str) -> bool {
    let old_len = items.len();
    items.retain(|item| item.gid != gid);
    old_len != items.len()
}

fn is_persistable(item: &DownloadItem) -> bool {
    !item.is_metadata_only && item.status.is_terminal()
}

/// Identifies the logical download shared by aria2 attempts with different GIDs.
///
/// aria2 assigns a fresh GID when an errored URI is submitted again. The source
/// and output path stay stable across those attempts, so history must use both
/// values to prevent an obsolete error from becoming a second download.
pub fn identity(item: &DownloadItem) -> Option<String> {
    let source_uri = item.source_uri.as_deref()?;
    Some(format!(
        "{source_uri}\n{}",
        item.primary_path.as_deref().unwrap_or_default()
    ))
}

fn deduplicate(items: Vec<DownloadItem>) -> Vec<DownloadItem> {
    let mut seen_gids = HashSet::new();
    let mut seen_downloads = HashSet::new();
    items
        .into_iter()
        .filter(|item| {
            if !seen_gids.insert(item.gid.clone()) {
                return false;
            }
            if !matches!(
                item.status,
                DownloadStatus::Complete | DownloadStatus::Error
            ) {
                return true;
            }
            identity(item).is_none_or(|key| seen_downloads.insert(key))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(gid: &str, status: DownloadStatus, completed_bytes: u64) -> DownloadItem {
        DownloadItem {
            gid: gid.into(),
            status,
            name: format!("{gid}.iso"),
            primary_path: Some(format!("/tmp/{gid}.iso")),
            source_uri: Some(format!("https://example.com/{gid}.iso")),
            total_bytes: 100,
            completed_bytes,
            ..Default::default()
        }
    }

    fn attempt(gid: &str, status: DownloadStatus, completed_bytes: u64) -> DownloadItem {
        let mut item = item(gid, status, completed_bytes);
        item.name = "release.iso".into();
        item.primary_path = Some("/tmp/release.iso".into());
        item.source_uri = Some("https://example.com/release.iso".into());
        item
    }

    #[test]
    fn merge_keeps_existing_when_aria2_drops_old_results() {
        let existing = vec![item("old", DownloadStatus::Complete, 100)];
        let merged = merge_terminal_events(&existing, Vec::new());
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].gid, "old");
    }

    #[test]
    fn merge_updates_existing_terminal_item() {
        let existing = vec![item("gid", DownloadStatus::Error, 25)];
        let merged =
            merge_terminal_events(&existing, vec![item("gid", DownloadStatus::Complete, 100)]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].status, DownloadStatus::Complete);
        assert_eq!(merged[0].completed_bytes, 100);
    }

    #[test]
    fn completed_retry_replaces_failed_attempt_with_a_different_gid() {
        let existing = vec![attempt("failed", DownloadStatus::Error, 25)];
        let merged = merge_terminal_events(
            &existing,
            vec![attempt("retry", DownloadStatus::Complete, 100)],
        );

        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].gid, "retry");
        assert_eq!(merged[0].status, DownloadStatus::Complete);
    }

    #[test]
    fn newest_failed_retry_replaces_older_failed_attempts() {
        let existing = vec![
            attempt("failed-2", DownloadStatus::Error, 50),
            attempt("failed-1", DownloadStatus::Error, 25),
        ];
        let merged = merge_terminal_events(
            &existing,
            vec![attempt("failed-3", DownloadStatus::Error, 75)],
        );

        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].gid, "failed-3");
        assert_eq!(merged[0].completed_bytes, 75);
    }

    #[test]
    fn separate_output_paths_remain_separate_downloads() {
        let mut first = item("first", DownloadStatus::Error, 25);
        first.primary_path = Some("/tmp/first/release.iso".into());
        let mut second = item("second", DownloadStatus::Complete, 100);
        second.primary_path = Some("/tmp/second/release.iso".into());

        let merged = merge_terminal_events(&[first], vec![second]);

        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn repair_collapses_duplicate_attempts() {
        let mut file = HistoryFile {
            items: vec![
                attempt("successful-retry", DownloadStatus::Complete, 100),
                attempt("failed-2", DownloadStatus::Error, 75),
                attempt("failed-1", DownloadStatus::Error, 25),
            ],
        };
        assert!(file.repair());
        assert_eq!(file.items.len(), 1);
        assert_eq!(file.items[0].gid, "successful-retry");
        assert!(!file.repair());
    }

    #[test]
    fn merge_ignores_non_terminal_items() {
        let merged = merge_terminal_events(&[], vec![item("active", DownloadStatus::Active, 10)]);
        assert!(merged.is_empty());
    }
}
