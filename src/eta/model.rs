//! What is learned about the line and about past forecasts.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

/// How much a new minute counts once an hour has been seen a few times.
const LEARN: f64 = 0.04;
const MAX_RATIOS: usize = 60;
/// How much wider ranges are than the simulation says until there is proof.
const UNPROVEN: f64 = 1.5;

/// The line's speed in one hour of the day, as the logarithm of bytes per
/// second.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hour {
    pub mean: f64,
    pub minutes: f64,
}

/// Kept between restarts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Learned {
    pub hours: Vec<Hour>,
    /// The share of a limit that downloads reach.
    pub efficiency: f64,
    /// Spread of a minute's speed around its hour's, as a logarithm.
    pub swing: f64,
    /// How alike the speed is one minute and five minutes later.
    pub after_one: f64,
    pub after_five: f64,
    /// For short, medium, and long downloads: how forecasts turned out.
    pub record: [Record; 3],
}

impl Default for Learned {
    fn default() -> Self {
        Self {
            hours: vec![Hour::default(); 24],
            efficiency: 0.93,
            swing: 0.25,
            after_one: 0.7,
            after_five: 0.45,
            record: Default::default(),
        }
    }
}

/// Past forecasts next to what happened, as `ln(actual / forecast)` and that
/// same error in units of the range that was given.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub errors: VecDeque<(f32, f32)>,
}

impl Record {
    fn add(&mut self, error: f64, in_ranges: f64) {
        self.errors.push_back((error as f32, in_ranges as f32));
        while self.errors.len() > MAX_RATIOS {
            self.errors.pop_front();
        }
    }

    /// How much to stretch forecasts, and how much to widen their ranges, so
    /// that they would have been right. Few examples only nudge.
    pub fn correction(&self) -> (f64, f64) {
        let count = self.errors.len() as f64;
        if count < 3.0 {
            return (1.0, UNPROVEN);
        }
        let trust = count / (count + 12.0);
        let mut errors = self
            .errors
            .iter()
            .map(|e| f64::from(e.0))
            .collect::<Vec<_>>();
        let mut widths = self
            .errors
            .iter()
            .map(|e| f64::from(e.1).abs())
            .collect::<Vec<_>>();
        errors.sort_by(f64::total_cmp);
        widths.sort_by(f64::total_cmp);
        // A bias smaller than the errors' own scatter is probably chance.
        let scatter = (quantile(&errors, 0.75) - quantile(&errors, 0.25)) / count.sqrt();
        let bias = quantile(&errors, 0.5);
        let bias = bias.signum() * (bias.abs() - scatter).max(0.0) * trust;
        // Aim past four in five: the past never holds every kind of day.
        let width = quantile(&widths, 0.87);
        (
            bias.exp().clamp(0.6, 1.8),
            (UNPROVEN + (width - UNPROVEN) * trust).clamp(0.8, 6.0),
        )
    }
}

impl Learned {
    pub fn repair(&mut self) {
        self.hours.resize(24, Hour::default());
        let finite = |value: f64, fallback: f64| if value.is_finite() { value } else { fallback };
        self.efficiency = finite(self.efficiency, 0.93).clamp(0.4, 1.0);
        self.swing = finite(self.swing, 0.25).clamp(0.03, 1.2);
        self.after_one = finite(self.after_one, 0.7).clamp(0.05, 0.98);
        self.after_five = finite(self.after_five, 0.45).clamp(0.02, 0.97);
        for hour in &mut self.hours {
            if !hour.mean.is_finite() || !hour.minutes.is_finite() {
                *hour = Hour::default();
            }
        }
    }

    /// A minute in which the line itself was what held downloads back.
    pub fn saw_line(&mut self, hour: usize, bps: f64) {
        let entry = &mut self.hours[hour % 24];
        // An outage is not a slow line; don't let one drag the hour down.
        let seen = bps.max(1.0).ln();
        let seen = if entry.minutes > 5.0 {
            seen.max(entry.mean - 1.8)
        } else {
            seen
        };
        entry.minutes = (entry.minutes + 1.0).min(5_000.0);
        let weight = LEARN.max(1.0 / entry.minutes);
        entry.mean += (seen - entry.mean) * weight;
    }

    /// The usual speed at an hour. Hours nobody downloaded in lean on their
    /// neighbours and on the day as a whole.
    pub fn usual(&self, hour: usize) -> Option<f64> {
        let own = self.hours[hour % 24].minutes;
        let mut total = 0.0;
        let mut weight = 0.0;
        for (other, entry) in self.hours.iter().enumerate() {
            if entry.minutes <= 0.0 {
                continue;
            }
            let apart = (other as i64 - hour as i64).rem_euclid(24);
            let apart = apart.min(24 - apart) as f64;
            // The hour's own past says it all once there is enough of it.
            let near = if apart == 0.0 {
                1.0
            } else {
                ((-apart * apart / 3.0).exp() + 0.02) / (1.0 + own / 8.0)
            };
            let known = entry.minutes.min(240.0) * near;
            total += entry.mean * known;
            weight += known;
        }
        (weight > 0.0).then(|| (total / weight).exp())
    }

    pub fn minutes(&self) -> f64 {
        self.hours.iter().map(|hour| hour.minutes).sum()
    }

    pub fn saw_efficiency(&mut self, share: f64) {
        self.efficiency += (share.clamp(0.4, 1.0) - self.efficiency) * 0.05;
    }

    /// Learn how much the speed swings from the last minutes of a busy line.
    pub fn saw_swings(&mut self, minutes: &VecDeque<f64>) {
        if minutes.len() < 12 {
            return;
        }
        let mut logs = minutes
            .iter()
            .map(|bps| bps.max(1.0).ln())
            .collect::<Vec<_>>();
        let mut sorted = logs.clone();
        sorted.sort_by(f64::total_cmp);
        let floor = quantile(&sorted, 0.5) - 1.8;
        for log in &mut logs {
            *log = log.max(floor);
        }
        let mean = logs.iter().sum::<f64>() / logs.len() as f64;
        let variance = logs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / logs.len() as f64;
        self.swing += (variance.sqrt().clamp(0.03, 1.2) - self.swing) * 0.05;
        if variance > 1e-4 {
            let alike = |apart: usize| {
                let pairs = logs.windows(apart + 1);
                let count = pairs.len() as f64;
                let sum = pairs
                    .map(|w| (w[0] - mean) * (w[apart] - mean))
                    .sum::<f64>();
                sum / count / variance
            };
            // A short record makes lasting spells look shorter than they are.
            let missing = 1.0 / logs.len() as f64 * 6.0;
            self.after_one += ((alike(1) + missing).clamp(0.05, 0.98) - self.after_one) * 0.05;
            self.after_five += ((alike(5) + missing).clamp(0.02, 0.97) - self.after_five) * 0.05;
        }
    }

    /// Splits the swings into short ones and spells: `(short, spells, how long
    /// a spell lasts)`.
    pub fn swings(&self) -> (f64, f64, f64) {
        let fall = (self.after_one / self.after_five.min(self.after_one * 0.97)).ln();
        let memory = (240.0 / fall).clamp(120.0, 7_200.0);
        let spells = (self.after_one * (60.0 / memory).exp()).clamp(0.05, 1.0);
        (
            self.swing * (1.0 - spells).sqrt(),
            self.swing * spells.sqrt(),
            memory,
        )
    }

    pub fn record_for(&mut self, seconds: f64) -> &mut Record {
        &mut self.record[bucket(seconds)]
    }

    pub fn correction(&self, seconds: f64) -> (f64, f64) {
        self.record[bucket(seconds)].correction()
    }

    /// A download took `actual` seconds where `likely` was forecast, with a
    /// range reaching from `early` to `late`.
    pub fn judge(&mut self, actual: f64, early: f64, likely: f64, late: f64) {
        let error = (actual / likely).ln();
        let half = if error > 0.0 {
            (late / likely).ln()
        } else {
            (likely / early).ln()
        };
        if error.is_finite() {
            let in_ranges = (error / half.max(0.02)).clamp(-8.0, 8.0);
            self.record_for(likely)
                .add(error.clamp(-1.5, 1.5), in_ranges);
        }
    }
}

fn bucket(seconds: f64) -> usize {
    match seconds {
        s if s < 900.0 => 0,
        s if s < 7_200.0 => 1,
        _ => 2,
    }
}

/// A quantile of sorted values, between them if need be.
pub fn quantile(sorted: &[f64], at: f64) -> f64 {
    let place = at * (sorted.len() - 1) as f64;
    let (low, high) = (place.floor() as usize, place.ceil() as usize);
    if sorted[low] == sorted[high] {
        return sorted[low];
    }
    sorted[low] + (sorted[high] - sorted[low]) * (place - low as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unseen_hours_lean_on_their_neighbours() {
        let mut learned = Learned::default();
        assert_eq!(learned.usual(3), None);
        for _ in 0..60 {
            learned.saw_line(3, 1000.0);
            learned.saw_line(20, 100.0);
        }
        let near = learned.usual(4).unwrap();
        assert!(near > 800.0, "{near}");
        let evening = learned.usual(19).unwrap();
        assert!(evening < 130.0, "{evening}");
        let between = learned.usual(12).unwrap();
        assert!((150.0..700.0).contains(&between), "{between}");
    }

    #[test]
    fn forecasts_that_ran_short_are_stretched() {
        let mut learned = Learned::default();
        for _ in 0..40 {
            learned.judge(1300.0, 950.0, 1000.0, 1050.0);
        }
        let (stretch, widen) = learned.correction(1000.0);
        assert!((1.15..1.3).contains(&stretch), "{stretch}");
        assert!(widen > 2.0, "{widen}");
        // Other lengths are judged by their own past.
        assert_eq!(learned.correction(60.0), (1.0, UNPROVEN));
    }

    #[test]
    fn damaged_files_are_repaired() {
        let mut learned = Learned {
            hours: vec![Hour {
                mean: f64::NAN,
                minutes: 3.0,
            }],
            efficiency: f64::INFINITY,
            ..Default::default()
        };
        learned.repair();
        assert_eq!(learned.hours.len(), 24);
        assert_eq!(learned.usual(0), None);
        assert_eq!(learned.efficiency, 0.93);
    }
}
