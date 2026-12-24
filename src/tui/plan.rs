//! Today's hourly speed plan as editable ranges.

use crate::{
    api::{SchedulerSnapshot, SettingsPatch, WeekdaySchedule},
    state::Limit,
};

/// Hours `start..end` share one limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub start: usize,
    pub end: usize,
    pub limit: Option<u64>,
}

impl Range {
    pub const WHOLE_DAY: Self = Self {
        start: 0,
        end: 24,
        limit: None,
    };

    pub fn contains(&self, hour: usize) -> bool {
        (self.start..self.end).contains(&hour)
    }
}

/// The 24 hourly limits, padding a missing plan with unlimited.
pub fn hours(limits: &[Option<u64>]) -> [Option<u64>; 24] {
    std::array::from_fn(|hour| limits.get(hour).copied().flatten())
}

/// Collapse runs of equal hourly limits into ranges.
pub fn ranges(limits: &[Option<u64>]) -> Vec<Range> {
    let hours = hours(limits);
    let mut ranges: Vec<Range> = Vec::new();
    for (hour, limit) in hours.into_iter().enumerate() {
        match ranges.last_mut() {
            Some(range) if range.limit == limit => range.end = hour + 1,
            _ => ranges.push(Range {
                start: hour,
                end: hour + 1,
                limit,
            }),
        }
    }
    ranges
}

/// Today's plan with `range` applied, as a patch for the plan the scheduler
/// actually uses today (the weekday's when each day has its own plan).
pub fn patch_with(scheduler: &SchedulerSnapshot, range: Range) -> SettingsPatch {
    let mut hours = hours(&scheduler.today_limits_bps);
    for limit in hours.iter_mut().take(range.end).skip(range.start) {
        *limit = range.limit;
    }
    let limits: Vec<Limit> = hours.into_iter().map(Limit::from_bps).collect();
    if scheduler.per_day {
        SettingsPatch {
            weekday_schedule: Some(WeekdaySchedule {
                weekday: scheduler.current_weekday,
                limits,
            }),
            ..Default::default()
        }
    } else {
        SettingsPatch {
            daily_schedule: Some(limits),
            ..Default::default()
        }
    }
}

pub fn parse_hour(input: &str, allow_24: bool) -> Result<usize, String> {
    let max = if allow_24 { 24 } else { 23 };
    match input.trim().parse::<usize>() {
        Ok(hour) if hour <= max => Ok(hour),
        Ok(_) => Err(format!("hour must be between 0 and {max}")),
        Err(_) => Err("hour must be a whole number".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapses_equal_hours_into_ranges() {
        let mut limits = vec![None; 24];
        for limit in &mut limits[8..18] {
            *limit = Some(1024);
        }
        assert_eq!(
            ranges(&limits),
            vec![
                Range {
                    start: 0,
                    end: 8,
                    limit: None
                },
                Range {
                    start: 8,
                    end: 18,
                    limit: Some(1024)
                },
                Range {
                    start: 18,
                    end: 24,
                    limit: None
                },
            ]
        );
        assert_eq!(
            ranges(&[]),
            vec![Range::WHOLE_DAY],
            "a missing plan is unlimited"
        );
    }

    #[test]
    fn patches_the_plan_in_use_today() {
        let mut scheduler = SchedulerSnapshot {
            today_limits_bps: vec![Some(10); 24],
            current_weekday: 4,
            ..Default::default()
        };
        let range = Range {
            start: 22,
            end: 24,
            limit: None,
        };
        let daily = patch_with(&scheduler, range).daily_schedule.unwrap();
        assert_eq!(daily[21], Limit::bytes(10));
        assert_eq!(daily[22], Limit::UNLIMITED);

        scheduler.per_day = true;
        let patch = patch_with(&scheduler, range);
        assert!(patch.daily_schedule.is_none());
        let day = patch.weekday_schedule.unwrap();
        assert_eq!(day.weekday, 4);
        assert_eq!(day.limits[23], Limit::UNLIMITED);
    }
}
