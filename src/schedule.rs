//! Which speed limit applies right now.

use chrono::{DateTime, Datelike, Local, Timelike};

use crate::{
    api::SchedulerSnapshot,
    state::{DayPlan, Settings, SpeedMode, day_bps},
};

pub const WEEKDAY_NAMES: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// The limit in force at `now` (bytes per second; `None` is unlimited).
pub fn effective_limit(now: DateTime<Local>, settings: &Settings) -> Option<u64> {
    match settings.mode {
        SpeedMode::Manual => settings.manual_limit.bps(),
        SpeedMode::Scheduled => {
            let weekday = now.weekday().num_days_from_monday() as usize;
            settings.effective_week()[weekday][now.hour() as usize].bps()
        }
    }
}

pub fn snapshot(now: DateTime<Local>, settings: &Settings) -> SchedulerSnapshot {
    let hour = now.hour() as u8;
    let weekday = now.weekday().num_days_from_monday() as u8;
    let week = settings.effective_week();
    SchedulerSnapshot {
        mode: settings.mode,
        manual_limit_bps: settings.manual_limit.bps(),
        usual_internet_speed_bps: settings.usual_internet_speed.bps(),
        effective_limit_bps: effective_limit(now, settings),
        current_hour: hour,
        current_weekday: weekday,
        next_change_at_local: next_change_label(&week, weekday, hour),
        remembered_cancel_behavior: settings.remembered_cancel_behavior,
        per_day: settings.schedule_per_day,
        today_limits_bps: day_bps(&week[usize::from(weekday)]),
        daily_limits_bps: day_bps(&settings.schedule),
        weekly_limits_bps: settings.weekly_plan().iter().map(day_bps).collect(),
        source: settings.schedule_source.clone(),
    }
}

/// The next hour whose limit differs from the current one, looking at most a
/// week ahead: `HH:00`, `Ddd HH:00` past today, or `none`.
fn next_change_label(week: &[DayPlan; 7], weekday: u8, hour: u8) -> String {
    let start = usize::from(weekday) * 24 + usize::from(hour);
    let current = week[usize::from(weekday)][usize::from(hour)];
    (1..7 * 24)
        .map(|offset| (start + offset) % (7 * 24))
        .find(|slot| week[slot / 24][slot % 24] != current)
        .map(|slot| {
            if slot / 24 == usize::from(weekday) && slot > start {
                format!("{:02}:00", slot % 24)
            } else {
                format!("{} {:02}:00", WEEKDAY_NAMES[slot / 24], slot % 24)
            }
        })
        .unwrap_or_else(|| "none".into())
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;
    use crate::state::Limit;

    #[test]
    fn resolves_manual_and_hour_slot() {
        let mut settings = Settings {
            mode: SpeedMode::Scheduled,
            manual_limit: Limit::bytes(1024 * 1024),
            ..Settings::default()
        };
        for (hour, limit) in settings.schedule.iter_mut().enumerate() {
            *limit = Limit::bytes((hour as u64 + 1) * 1024);
        }
        let now = Local.with_ymd_and_hms(2026, 4, 7, 10, 30, 0).unwrap();
        let snapshot = snapshot(now, &settings);
        assert_eq!(snapshot.current_hour, 10);
        assert_eq!(snapshot.current_weekday, 1, "2026-04-07 is a Tuesday");
        assert_eq!(snapshot.effective_limit_bps, Some(11 * 1024));
        assert_eq!(snapshot.next_change_at_local, "11:00");
        settings.mode = SpeedMode::Manual;
        assert_eq!(effective_limit(now, &settings), Some(1024 * 1024));
    }

    #[test]
    fn per_day_plan_applies_to_its_weekday_and_finds_the_next_change() {
        let mut settings = Settings {
            mode: SpeedMode::Scheduled,
            schedule_per_day: true,
            ..Settings::default()
        };
        let mut week = [[Limit::UNLIMITED; 24]; 7];
        week[1][10] = Limit::bytes(1024 * 1024);
        week[3][2] = Limit::bytes(2 * 1024 * 1024);
        settings.weekly_schedule = week.to_vec();

        let tuesday = Local.with_ymd_and_hms(2026, 4, 7, 10, 30, 0).unwrap();
        let resolved = snapshot(tuesday, &settings);
        assert_eq!(resolved.effective_limit_bps, Some(1024 * 1024));
        assert_eq!(resolved.next_change_at_local, "11:00");

        let later = Local.with_ymd_and_hms(2026, 4, 7, 12, 0, 0).unwrap();
        let resolved = snapshot(later, &settings);
        assert_eq!(resolved.effective_limit_bps, None);
        assert_eq!(resolved.next_change_at_local, "Thu 02:00");

        settings.schedule_per_day = false;
        let resolved = snapshot(tuesday, &settings);
        assert_eq!(resolved.effective_limit_bps, None);
        assert_eq!(resolved.next_change_at_local, "none");
    }
}
