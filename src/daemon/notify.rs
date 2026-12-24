//! Decides which download events deserve a webhook notification.

use std::collections::HashSet;

use crate::{
    api::{DownloadItem, DownloadStatus},
    units::{format_bytes, format_bytes_per_sec},
};

/// Small downloads finish too often to be worth a notification.
const MIN_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Default)]
pub struct Notifier {
    /// `None` until the first observation, which only records what already
    /// happened so a daemon restart does not replay old events.
    seen: Option<HashSet<String>>,
    restart_count: u32,
}

pub struct Message {
    pub title: String,
    pub body: String,
}

impl Notifier {
    /// Messages for events since the last call. `daily_failures` are failed
    /// downloads that just gave up on frequent retries; other failures are
    /// silent because they are about to be retried.
    pub fn observe(
        &mut self,
        history: &[DownloadItem],
        restart_count: u32,
        daily_failures: &[String],
    ) -> Vec<Message> {
        let Some(seen) = &mut self.seen else {
            self.seen = Some(
                history
                    .iter()
                    .filter(|item| !daily_failures.contains(&item.gid))
                    .map(event_key)
                    .collect(),
            );
            self.restart_count = restart_count;
            return Vec::new();
        };
        let mut messages = history
            .iter()
            .filter(|item| notable(item))
            .filter(|item| {
                item.status != DownloadStatus::Error || daily_failures.contains(&item.gid)
            })
            .filter(|item| seen.insert(event_key(item)))
            .map(describe)
            .collect::<Vec<_>>();
        // Keep the set bounded to what history still holds.
        let live = history.iter().map(event_key).collect::<HashSet<_>>();
        seen.retain(|key| live.contains(key));

        if restart_count > self.restart_count {
            self.restart_count = restart_count;
            messages.push(Message {
                title: "aria2 restarted".into(),
                body: format!("The managed aria2c process restarted (restart #{restart_count})."),
            });
        }
        messages
    }
}

fn notable(item: &DownloadItem) -> bool {
    !item.is_metadata_only
        && item.status.is_terminal()
        && item.total_bytes.max(item.completed_bytes) >= MIN_BYTES
}

fn event_key(item: &DownloadItem) -> String {
    format!(
        "{}:{}:{}",
        item.gid,
        item.status,
        item.error_code.as_deref().unwrap_or_default()
    )
}

pub fn describe(item: &DownloadItem) -> Message {
    let title = match item.status {
        DownloadStatus::Complete => "Download completed",
        DownloadStatus::Error => "Download keeps failing",
        _ => "Download removed",
    };
    let mut body = format!(
        "Name: {}\nSize: {} / {}",
        item.name,
        format_bytes(item.completed_bytes),
        format_bytes(item.total_bytes)
    );
    if item.status == DownloadStatus::Complete && item.download_speed_bps > 0 {
        body.push_str(&format!(
            "\nFinal speed: {}",
            format_bytes_per_sec(item.download_speed_bps)
        ));
    }
    for (label, value) in [
        ("Path", item.primary_path.as_deref()),
        ("Source", item.source_uri.as_deref()),
        ("Error", item.error_message.as_deref()),
    ] {
        if let Some(value) = value {
            body.push_str(&format!("\n{label}: {value}"));
        }
    }
    if item.status == DownloadStatus::Error {
        body.push_str("\nAriaTUI will now retry once a day.");
    }
    Message {
        title: title.into(),
        body,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(gid: &str) -> DownloadItem {
        DownloadItem {
            gid: gid.into(),
            status: DownloadStatus::Complete,
            name: gid.into(),
            total_bytes: MIN_BYTES,
            completed_bytes: MIN_BYTES,
            ..Default::default()
        }
    }

    #[test]
    fn existing_history_is_not_replayed() {
        let mut notifier = Notifier::default();
        assert!(notifier.observe(&[done("old")], 0, &[]).is_empty());
        let messages = notifier.observe(&[done("new"), done("old")], 0, &[]);
        assert_eq!(messages.len(), 1);
        assert!(messages[0].body.contains("new"));
        assert!(
            notifier
                .observe(&[done("new"), done("old")], 0, &[])
                .is_empty()
        );
    }

    #[test]
    fn failures_notify_only_when_they_go_daily() {
        let mut notifier = Notifier::default();
        notifier.observe(&[], 0, &[]);
        let mut failed = done("bad");
        failed.status = DownloadStatus::Error;
        assert!(notifier.observe(&[failed.clone()], 0, &[]).is_empty());
        assert_eq!(notifier.observe(&[failed], 0, &["bad".into()]).len(), 1);
    }

    #[test]
    fn restarts_notify() {
        let mut notifier = Notifier::default();
        notifier.observe(&[], 0, &[]);
        assert_eq!(notifier.observe(&[], 1, &[]).len(), 1);
        assert!(notifier.observe(&[], 1, &[]).is_empty());
    }
}
