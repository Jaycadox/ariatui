//! The connection's past, one record a minute.
//!
//! The dish remembers fifteen minutes. This keeps a month, in a file of
//! fixed-size records that is only ever appended to and trimmed now and then.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
};

use tracing::warn;

use super::model::{History, Totals, Window};

const RECORD: usize = 28;
const KEPT: usize = 31 * 24 * 60;
const POINTS: u64 = 288;

/// One minute. Rates are averages, and `worst` is the highest latency.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Minute {
    /// Minutes since 1970.
    pub at: u32,
    pub download: f32,
    pub upload: f32,
    pub latency: f32,
    pub worst: f32,
    pub loss: f32,
    pub watts: f32,
}

impl Minute {
    fn bytes(&self) -> [u8; RECORD] {
        let mut out = [0; RECORD];
        out[..4].copy_from_slice(&self.at.to_le_bytes());
        let reals = [
            self.download,
            self.upload,
            self.latency,
            self.worst,
            self.loss,
            self.watts,
        ];
        for (place, real) in reals.iter().enumerate() {
            out[4 + place * 4..8 + place * 4].copy_from_slice(&real.to_le_bytes());
        }
        out
    }

    fn read(bytes: &[u8; RECORD]) -> Self {
        let word = |place: usize| -> [u8; 4] {
            bytes[place * 4..place * 4 + 4]
                .try_into()
                .expect("a whole record")
        };
        let real = |place| {
            let value = f32::from_le_bytes(word(place));
            if value.is_finite() { value } else { 0.0 }
        };
        Self {
            at: u32::from_le_bytes(word(0)),
            download: real(1),
            upload: real(2),
            latency: real(3),
            worst: real(4),
            loss: real(5),
            watts: real(6),
        }
    }
}

#[derive(Debug, Default)]
pub struct Store {
    path: PathBuf,
    minutes: Vec<Minute>,
}

impl Store {
    pub fn load(path: PathBuf) -> Self {
        let bytes = fs::read(&path).unwrap_or_default();
        // A crash can leave half a record at the end.
        let mut minutes = bytes
            .as_chunks::<RECORD>()
            .0
            .iter()
            .map(Minute::read)
            .collect::<Vec<_>>();
        minutes.sort_by_key(|minute| minute.at);
        minutes.dedup_by_key(|minute| minute.at);
        let mut store = Self { path, minutes };
        if store.minutes.len() * RECORD != bytes.len() || store.minutes.len() > KEPT {
            store.rewrite();
        }
        store
    }

    pub fn last(&self) -> u32 {
        self.minutes.last().map_or(0, |minute| minute.at)
    }

    /// Add minutes that are newer than any known one.
    pub fn add(&mut self, minutes: &[Minute]) {
        let last = self.last();
        let new = minutes
            .iter()
            .copied()
            .filter(|minute| minute.at > last)
            .collect::<Vec<_>>();
        if new.is_empty() {
            return;
        }
        self.minutes.extend(&new);
        if self.minutes.len() > KEPT + 24 * 60 {
            return self.rewrite();
        }
        let bytes = new.iter().flat_map(Minute::bytes).collect::<Vec<_>>();
        let result = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut file| file.write_all(&bytes));
        if let Err(error) = result {
            warn!("failed to save {}: {error}", self.path.display());
        }
    }

    fn rewrite(&mut self) {
        let extra = self.minutes.len().saturating_sub(KEPT);
        self.minutes.drain(..extra);
        let bytes = self.minutes.iter().flat_map(Minute::bytes);
        let bytes = bytes.collect::<Vec<_>>();
        if let Err(error) = crate::persist::write_atomic(&self.path, &bytes) {
            warn!("failed to save {}: {error:#}", self.path.display());
        }
    }

    /// A window ending at `now`, in seconds since 1970.
    pub fn history(&self, window: Window, now: i64) -> History {
        let step = (window.seconds() / POINTS / 60).max(1) * 60;
        let count = window.seconds() / step;
        // Whole steps, so points don't jump about from one look to the next.
        let end = now / step as i64 * step as i64 + step as i64;
        let start = end - (count * step) as i64;
        let from = self
            .minutes
            .partition_point(|minute| i64::from(minute.at) * 60 < start);
        let mut buckets = vec![Vec::new(); count as usize];
        for minute in &self.minutes[from..] {
            let place = (i64::from(minute.at) * 60 - start) / step as i64;
            if let Some(bucket) = buckets.get_mut(place as usize) {
                bucket.push(*minute);
            }
        }
        let mean = |bucket: &[Minute], of: fn(&Minute) -> f32| {
            (!bucket.is_empty()).then(|| {
                let sum = bucket.iter().map(|m| f64::from(of(m))).sum::<f64>();
                sum / bucket.len() as f64
            })
        };
        let round = |value: Option<f64>| value.map(|value| value.round() as u64);
        let short =
            |value: Option<f64>| value.map(|value| (value * 1000.0).round() as f32 / 1000.0);
        let each = |of: fn(&Minute) -> f32| {
            let values = buckets.iter().map(|bucket| mean(bucket, of));
            values.collect::<Vec<_>>()
        };
        let all = &self.minutes[from..];
        let answered = all.iter().filter(|m| m.latency > 0.0).copied();
        let answered = answered.collect::<Vec<_>>();
        let powered = all.iter().filter(|m| m.watts > 0.0);
        let energy = powered.map(|m| f64::from(m.watts) / 60.0).sum::<f64>();
        History {
            window,
            start,
            step,
            download_bps: each(|m| m.download).into_iter().map(round).collect(),
            upload_bps: each(|m| m.upload).into_iter().map(round).collect(),
            latency_ms: buckets
                .iter()
                .map(|bucket| bucket.iter().map(|m| m.worst).reduce(f32::max))
                .map(|worst| worst.filter(|worst| *worst > 0.0))
                .collect(),
            loss: each(|m| m.loss).into_iter().map(short).collect(),
            power_watts: each(|m| m.watts).into_iter().map(short).collect(),
            totals: Totals {
                downloaded: bytes_of(all, |m| m.download),
                uploaded: bytes_of(all, |m| m.upload),
                average_latency_ms: short(mean(&answered, |m| m.latency)),
                success: short(mean(all, |m| m.loss).map(|loss| 1.0 - loss)),
                energy_wh: (energy > 0.0).then_some(energy as f32),
            },
        }
    }
}

fn bytes_of(minutes: &[Minute], of: fn(&Minute) -> f32) -> u64 {
    let bits = minutes.iter().map(|m| f64::from(of(m)) * 60.0);
    (bits.sum::<f64>() / 8.0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minute(at: u32, download: f32) -> Minute {
        Minute {
            at,
            download,
            latency: 30.0,
            worst: 60.0,
            watts: 60.0,
            ..Default::default()
        }
    }

    #[test]
    fn minutes_survive_restarts_and_half_written_ends() {
        let dir = std::env::temp_dir().join(format!("ariatui-star-{}", std::process::id()));
        let path = dir.join("history.bin");
        fs::create_dir_all(&dir).unwrap();
        let mut store = Store::load(path.clone());
        store.add(&[minute(10, 8.0), minute(11, 16.0)]);
        store.add(&[minute(11, 99.0), minute(12, 24.0)]);
        fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&[1, 2, 3])
            .unwrap();
        let store = Store::load(path.clone());
        assert_eq!(store.minutes.len(), 3);
        assert_eq!(store.minutes[1].download, 16.0);
        assert_eq!(fs::read(&path).unwrap().len(), 3 * RECORD);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn windows_have_gaps_where_nothing_was_recorded() {
        let store = Store {
            minutes: vec![minute(1000, 8_000.0), minute(1002, 8_000.0)],
            ..Default::default()
        };
        let history = store.history(Window::ThreeHours, 1002 * 60 + 5);
        assert_eq!(history.step, 60);
        assert_eq!(history.download_bps.len(), 180);
        let tail = &history.download_bps[176..];
        assert_eq!(tail, [None, Some(8_000), None, Some(8_000)]);
        assert_eq!(history.totals.downloaded, 2 * 60 * 1000);
        assert_eq!(history.totals.energy_wh, Some(2.0));
        assert_eq!(history.latency_ms[179], Some(60.0));
        assert!(store.history(Window::Month, 1002 * 60).download_bps.len() <= 300);
    }
}
