//! Automatic retries for failed HTTP/FTP downloads.
//!
//! A failed download is resubmitted with exponential backoff (1 minute
//! doubling to an hour). After [`DAILY_AFTER`] attempts it drops to one try a
//! day and the user is notified once.

use std::{collections::HashMap, path::Path};

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    api::{DownloadItem, DownloadStatus},
    history,
};

const DAILY_AFTER: u32 = 10;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RetryEntry {
    pub source_uri: String,
    pub output_path: Option<String>,
    /// The aria2 GID of the latest attempt.
    pub current_gid: String,
    pub retries: u32,
    /// When the next attempt is due; `None` while an attempt is running.
    pub next_attempt_at: Option<DateTime<Utc>>,
    pub daily: bool,
    #[serde(default)]
    pub batch: Option<u32>,
}

impl RetryEntry {
    /// aria2 options that put a retry exactly where the first attempt went.
    pub fn options(&self) -> Map<String, Value> {
        let mut options = Map::new();
        if let Some(path) = self.output_path.as_deref().map(Path::new) {
            if let Some(parent) = path.parent() {
                options.insert("dir".into(), json!(parent.display().to_string()));
            }
            if let Some(name) = path.file_name() {
                options.insert("out".into(), json!(name.to_string_lossy()));
            }
        }
        options
    }
}

/// Persisted as `retry-state.json`, keyed by source URI + output path so
/// every attempt of one logical download shares an entry.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RetryBook {
    entries: HashMap<String, RetryEntry>,
}

pub struct Scheduled {
    pub changed: bool,
    /// GIDs whose download just switched to daily retries.
    pub went_daily: Vec<String>,
}

impl RetryBook {
    /// Forget finished downloads and schedule the next attempt for new
    /// failures.
    pub fn observe(&mut self, history: &[DownloadItem], now: DateTime<Utc>) -> Scheduled {
        let before = self.entries.len();
        let completed = history
            .iter()
            .filter(|item| item.status == DownloadStatus::Complete)
            .flat_map(|item| [Some(item.gid.clone()), history::identity(item)])
            .flatten()
            .collect::<std::collections::HashSet<_>>();
        self.entries.retain(|key, entry| {
            !completed.contains(key) && !completed.contains(&entry.current_gid)
        });
        let mut changed = before != self.entries.len();
        let mut went_daily = Vec::new();

        for item in history
            .iter()
            .filter(|item| item.status == DownloadStatus::Error)
        {
            // Torrents and metadata fetches are not retried this way.
            let Some(source_uri) = item
                .source_uri
                .clone()
                .filter(|uri| !uri.starts_with("magnet:"))
            else {
                continue;
            };
            let Some(key) = history::identity(item) else {
                continue;
            };
            let entry = self.entries.entry(key).or_insert_with(|| {
                changed = true;
                RetryEntry {
                    source_uri,
                    output_path: item.primary_path.clone(),
                    current_gid: item.gid.clone(),
                    retries: 0,
                    next_attempt_at: None,
                    daily: false,
                    batch: item.batch,
                }
            });
            if entry.batch.is_none() && item.batch.is_some() {
                entry.batch = item.batch;
                changed = true;
            }
            // Only the latest attempt's failure schedules the next one.
            if entry.current_gid != item.gid || entry.next_attempt_at.is_some() {
                continue;
            }
            if entry.retries >= DAILY_AFTER && !entry.daily {
                entry.daily = true;
                went_daily.push(item.gid.clone());
            }
            let delay = if entry.daily {
                Duration::days(1)
            } else {
                backoff(entry.retries)
            };
            entry.next_attempt_at = Some(now + delay);
            changed = true;
        }
        Scheduled {
            changed,
            went_daily,
        }
    }

    pub fn due(&self, now: DateTime<Utc>) -> Vec<(String, RetryEntry)> {
        self.entries
            .iter()
            .filter(|(_, entry)| entry.next_attempt_at.is_some_and(|due| due <= now))
            .map(|(key, entry)| (key.clone(), entry.clone()))
            .collect()
    }

    pub fn resubmitted(&mut self, key: &str, gid: String) -> bool {
        let Some(entry) = self.entries.get_mut(key) else {
            return false;
        };
        entry.current_gid = gid;
        entry.retries = entry.retries.saturating_add(1);
        entry.next_attempt_at = None;
        true
    }

    pub fn postpone(&mut self, key: &str, until: DateTime<Utc>) -> bool {
        self.entries
            .get_mut(key)
            .map(|entry| entry.next_attempt_at = Some(until))
            .is_some()
    }

    pub fn forget_gid(&mut self, gid: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|_, entry| entry.current_gid != gid);
        before != self.entries.len()
    }

    pub fn clear(&mut self) -> bool {
        let changed = !self.entries.is_empty();
        self.entries.clear();
        changed
    }
}

fn backoff(retries: u32) -> Duration {
    Duration::minutes(1 << retries.min(6)).min(Duration::hours(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(gid: &str) -> DownloadItem {
        DownloadItem {
            gid: gid.into(),
            status: DownloadStatus::Error,
            name: "release.iso".into(),
            primary_path: Some("/downloads/release.iso".into()),
            source_uri: Some("https://example.com/release.iso".into()),
            ..Default::default()
        }
    }

    #[test]
    fn backoff_grows_and_caps_at_one_hour() {
        assert_eq!(backoff(0), Duration::minutes(1));
        assert_eq!(backoff(1), Duration::minutes(2));
        assert_eq!(backoff(5), Duration::minutes(32));
        assert_eq!(backoff(6), Duration::hours(1));
        assert_eq!(backoff(50), Duration::hours(1));
    }

    #[test]
    fn failures_are_scheduled_then_resubmitted() {
        let now = Utc::now();
        let mut book = RetryBook::default();
        assert!(book.observe(&[failed("a")], now).changed);
        assert!(book.due(now).is_empty());
        let later = now + Duration::minutes(2);
        let due = book.due(later);
        assert_eq!(due.len(), 1);
        assert_eq!(
            due[0].1.options(),
            json!({"dir": "/downloads", "out": "release.iso"})
                .as_object()
                .unwrap()
                .clone()
        );
        assert!(book.resubmitted(&due[0].0, "b".into()));
        // The old attempt's failure does not schedule anything new.
        assert!(!book.observe(&[failed("a")], later).changed);
        assert!(book.due(later + Duration::hours(2)).is_empty());
    }

    #[test]
    fn completing_under_a_new_gid_clears_the_entry() {
        let now = Utc::now();
        let mut book = RetryBook::default();
        book.observe(&[failed("first")], now);
        let mut done = failed("second");
        done.status = DownloadStatus::Complete;
        assert!(book.observe(&[done], now).changed);
        assert!(book.entries.is_empty());
    }

    #[test]
    fn many_failures_switch_to_daily() {
        let now = Utc::now();
        let mut book = RetryBook::default();
        book.observe(&[failed("a")], now);
        let key = book.entries.keys().next().unwrap().clone();
        book.entries.get_mut(&key).unwrap().retries = DAILY_AFTER;
        book.entries.get_mut(&key).unwrap().next_attempt_at = None;
        let scheduled = book.observe(&[failed("a")], now);
        assert_eq!(scheduled.went_daily, vec!["a".to_string()]);
    }
}
