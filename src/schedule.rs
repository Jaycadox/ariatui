use chrono::{DateTime, Datelike, Local, Timelike};
use color_eyre::eyre::Result;

use crate::state::{DayLimits, ManualOrScheduled, PersistedState, WeeklyLimits};

pub const WEEKDAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

#[derive(Debug, Clone)]
pub struct ResolvedSchedule {
    pub current_hour: u8,
    /// 0 is Monday.
    pub current_weekday: u8,
    pub effective_limit_bps: Option<u64>,
    pub next_change_at_local: String,
    /// Today's effective hourly plan.
    pub schedule_limits_bps: DayLimits,
    pub per_day: bool,
    pub daily_limits_bps: DayLimits,
    pub weekly_limits_bps: WeeklyLimits,
}

pub fn resolve(now: DateTime<Local>, state: &PersistedState) -> Result<ResolvedSchedule> {
    let current_hour = now.hour() as u8;
    let current_weekday = now.weekday().num_days_from_monday() as u8;
    let effective_week = state.effective_week_bps()?;
    let schedule_limits_bps = effective_week[current_weekday as usize];
    let effective_limit_bps = match state.mode {
        ManualOrScheduled::Manual => state.manual_limit_bps()?,
        ManualOrScheduled::Scheduled => schedule_limits_bps[current_hour as usize],
    };

    Ok(ResolvedSchedule {
        current_hour,
        current_weekday,
        effective_limit_bps,
        next_change_at_local: next_change_label(&effective_week, current_weekday, current_hour),
        schedule_limits_bps,
        per_day: state.schedule_per_day,
        daily_limits_bps: state.schedule_bps()?,
        weekly_limits_bps: state.weekly_schedule_bps()?,
    })
}

/// Finds the next hour whose limit differs from the current one, looking at
/// most a week ahead. Returns `HH:00`, `Ddd HH:00` past today, or `none`.
fn next_change_label(week: &WeeklyLimits, weekday: u8, hour: u8) -> String {
    let start = weekday as usize * 24 + hour as usize;
    let current = week[weekday as usize][hour as usize];
    (1..7 * 24)
        .map(|offset| (start + offset) % (7 * 24))
        .find(|slot| week[slot / 24][slot % 24] != current)
        .map(|slot| {
            if slot / 24 == weekday as usize && slot > start {
                format!("{:02}:00", slot % 24)
            } else {
                format!("{} {:02}:00", WEEKDAY_NAMES[slot / 24], slot % 24)
            }
        })
        .unwrap_or_else(|| "none".into())
}

#[cfg(test)]
mod tests {
    use chrono::{Local, TimeZone};

    use super::*;
    use crate::state::{ManualOrScheduled, PersistedState};

    #[test]
    fn resolves_manual_and_hour_slot() {
        let state = PersistedState {
            mode: ManualOrScheduled::Scheduled,
            manual_limit: "1M".into(),
            usual_internet_speed: "unlimited".into(),
            remembered_cancel_behavior: Default::default(),
            schedule: (0..24).map(|i| format!("{}K", i + 1)).collect(),
            schedule_per_day: false,
            weekly_schedule: Vec::new(),
            queue_slots: crate::state::DEFAULT_QUEUE_SLOTS,
            default_download_dir: "~/Downloads".into(),
            download_rules: vec![crate::routing::DownloadRoutingRule {
                pattern: "*".into(),
                directory: "~/Downloads".into(),
            }],
            discord_webhook_url: String::new(),
            webhook_ping_mode: crate::webhook::WebhookPingMode::None,
            webhook_ping_id: String::new(),
            web_ui_enabled: false,
            web_ui_bind_address: "0.0.0.0".into(),
            web_ui_port: 39123,
            web_ui_cookie_days: 30,
            web_ui_session_secret: String::new(),
            torrent_streaming_mode: crate::state::TorrentStreamingMode::Off,
            torrent_head_size_mib: 32,
            torrent_tail_size_mib: 4,
        };
        let now = Local.with_ymd_and_hms(2026, 4, 7, 10, 30, 0).unwrap();
        let resolved = resolve(now, &state).expect("resolve");
        assert_eq!(resolved.current_hour, 10);
        assert_eq!(resolved.effective_limit_bps, Some(11 * 1024));
        assert_eq!(resolved.next_change_at_local, "11:00");
        assert_eq!(resolved.current_weekday, 1, "2026-04-07 is a Tuesday");
    }

    #[test]
    fn per_day_plan_applies_to_its_weekday_and_finds_the_next_change() {
        let mut state = PersistedState {
            mode: ManualOrScheduled::Scheduled,
            schedule_per_day: true,
            ..PersistedState::default()
        };
        let mut weekly = vec![vec!["unlimited".to_string(); 24]; 7];
        weekly[1][10] = "1M".into();
        weekly[3][2] = "2M".into();
        state.weekly_schedule = weekly;

        let tuesday = Local.with_ymd_and_hms(2026, 4, 7, 10, 30, 0).unwrap();
        let resolved = resolve(tuesday, &state).expect("resolve");
        assert_eq!(resolved.effective_limit_bps, Some(1024 * 1024));
        assert_eq!(resolved.next_change_at_local, "11:00");

        let later = Local.with_ymd_and_hms(2026, 4, 7, 12, 0, 0).unwrap();
        let resolved = resolve(later, &state).expect("resolve");
        assert_eq!(resolved.effective_limit_bps, None);
        assert_eq!(resolved.next_change_at_local, "Thu 02:00");

        state.schedule_per_day = false;
        let resolved = resolve(tuesday, &state).expect("resolve");
        assert_eq!(resolved.effective_limit_bps, None);
        assert_eq!(resolved.next_change_at_local, "none");
    }
}
