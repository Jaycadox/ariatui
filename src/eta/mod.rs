//! When will it be done?
//!
//! The [`Forecaster`] watches every download, learns what the line does and what
//! each source is capable of, and plays the whole queue forward many times (see
//! [`sim`]) to say when each download will probably finish, and how sure that is.
//! It then compares its forecasts with what happened and corrects itself.

mod model;
mod sim;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use chrono::{DateTime, Datelike, Duration, Local, Timelike};
use serde::{Deserialize, Serialize};

pub use self::model::Learned;
use self::{
    model::quantile,
    sim::{Ending, HORIZON, Job, Line, Side, Stretch, World},
};
use crate::{
    api::{BatchTarget, DownloadItem, DownloadStatus, SchedulerSnapshot},
    qbt::model::{Torrent, TorrentState, gid},
    state::SpeedMode,
};

/// The key of the forecast for everything together.
pub const ALL: &str = "all";
const RUNS: usize = 96;
/// Queues longer than this are simulated with fewer runs.
const LONG_QUEUE: usize = 60;
const MINUTES_KEPT: usize = 45;
const MAX_PHASES: usize = 48;
/// Hours ahead for which limits and the line are laid out.
const HOURS_AHEAD: i64 = 24 * 15;

/// When a download will be done, in seconds from now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Forecast {
    pub likely: u64,
    /// Four times out of five it ends between these two.
    pub early: u64,
    pub late: u64,
    /// When it gets to start, if it hasn't.
    pub starts: Option<u64>,
    pub holds_back: HoldsBack,
}

/// What a download is waiting for, or what keeps it from being faster.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HoldsBack {
    /// The speed limit or schedule.
    Limit,
    /// The Internet connection.
    #[default]
    Line,
    /// The server or peers it comes from.
    Source,
    /// Other downloads it shares with.
    Others,
    /// An earlier batch.
    Batch,
    /// A free slot.
    Slot,
}

impl HoldsBack {
    pub fn reason(self) -> &'static str {
        match self {
            Self::Limit => "the speed limit",
            Self::Line => "nothing; it uses the whole line",
            Self::Source => "its server, which is no faster",
            Self::Others => "other downloads it shares with",
            Self::Batch => "an earlier batch",
            Self::Slot => "a free slot",
        }
    }
}

/// A stretch of a download's future.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Phase {
    pub start: u64,
    pub duration: u64,
    pub speed: u64,
    pub aggregate: u64,
    pub peer_count: usize,
    pub peer_names: Vec<String>,
    /// `schedule`, `line`, `peer`, or `done`.
    pub end: String,
    pub finished_peer: Option<String>,
}

/// A download's forecast with the reasoning behind it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub forecast: Forecast,
    pub speed_now: u64,
    pub phase_count: usize,
    pub phases: Vec<Phase>,
}

/// Everything the forecaster gets to see.
pub struct View<'a> {
    pub now: DateTime<Local>,
    pub scheduler: &'a SchedulerSnapshot,
    pub slots: u8,
    pub active_batch: Option<BatchTarget>,
    pub downloads: &'a [DownloadItem],
    pub history: &'a [DownloadItem],
    pub torrents: &'a [Torrent],
    pub qbt: QbtSide,
    /// Outages per second and their average length, where something knows.
    pub outages: Option<(f64, f64)>,
}

/// How qBittorrent takes part.
#[derive(Debug, Clone, Copy, Default)]
pub struct QbtSide {
    /// It runs here, on the same line.
    pub local: bool,
    /// It shares AriaTUI's limit.
    pub shares: bool,
    pub ceiling: Option<u64>,
    /// How many torrents download at once; `None` is any number.
    pub slots: Option<u32>,
}

/// What is known about one download's source.
#[derive(Debug, Clone, Default)]
struct Source {
    /// Smoothed speed.
    speed: f64,
    /// The best it has done lately.
    peak: f64,
    /// Evidence, in seconds, that its server is what keeps it slow.
    held: f64,
    /// It went faster when others finished, so its server isn't the limit.
    elastic: bool,
    /// Forecasts made for it, to judge later.
    notes: Vec<Note>,
    noted_at: f64,
    /// The range on display, as moments on the forecaster's clock.
    shown: Option<[f64; 3]>,
    completed: u64,
}

impl Source {
    /// Its server seems to be what keeps it slow.
    fn is_held(&self) -> bool {
        self.held > 40.0 && !self.elastic
    }
}

#[derive(Debug, Clone, Copy)]
struct Note {
    at: f64,
    range: [f64; 3],
    epoch: u64,
}

#[derive(Default)]
pub struct Forecaster {
    learned: Learned,
    dirty: bool,
    sources: HashMap<String, Source>,
    /// Bytes per second in each of the last minutes the line was busy.
    minutes: VecDeque<f64>,
    minute: Minute,
    /// The line's speed when it was last seen, and when that was.
    recent: Option<(f64, f64)>,
    /// Everything's speed, smoothed, to tell a steady line from a start.
    total: f64,
    /// The share of the limit that downloads reach right now, and for how many
    /// seconds that has been watched.
    reach: Option<(f64, f64)>,
    /// Seconds since the start.
    clock: f64,
    last: Option<DateTime<Local>>,
    /// Counts what makes earlier forecasts moot, like a changed limit.
    epoch: u64,
    settings: u64,
    forecasts: BTreeMap<String, Forecast>,
    expected: Option<(World, Vec<Stretch>)>,
}

#[derive(Debug, Default)]
struct Minute {
    seconds: f64,
    bytes: f64,
    /// Seconds in which the limit was what held things back.
    limited: f64,
    /// Seconds in which the line was.
    full: f64,
    limit: f64,
}

/// One download as both sides see it.
struct Seen<'a> {
    key: String,
    name: &'a str,
    side: Side,
    batch: BatchTarget,
    total: u64,
    completed: u64,
    speed: f64,
    running: bool,
    needs_slot: bool,
    ceiling: Option<u64>,
}

impl Forecaster {
    pub fn new(mut learned: Learned) -> Self {
        learned.repair();
        Self {
            learned,
            ..Default::default()
        }
    }

    pub fn forecasts(&self) -> &BTreeMap<String, Forecast> {
        &self.forecasts
    }

    /// What was learned, if that changed since it was last asked for.
    pub fn take_learned(&mut self) -> Option<Learned> {
        std::mem::take(&mut self.dirty).then(|| self.learned.clone())
    }

    /// Look at the queue: learn from what happened since the last look and
    /// forecast anew.
    pub fn update(&mut self, view: &View<'_>) {
        let elapsed = self.last.map_or(0.0, |last| {
            (view.now - last).num_milliseconds() as f64 / 1000.0
        });
        self.last = Some(view.now);
        // After a sleep or a clock change nothing about the gap is known.
        let elapsed = if (0.0..=30.0).contains(&elapsed) {
            elapsed
        } else {
            self.minute = Minute::default();
            0.0
        };
        self.clock += elapsed;
        let seen = look(view);
        self.notice_changes(view, &seen);
        self.learn(view, &seen, elapsed);
        self.forecast(view, &seen);
    }

    /// Anything a person changes makes earlier forecasts unfair to judge.
    fn notice_changes(&mut self, view: &View<'_>, seen: &[Seen<'_>]) {
        let scheduler = view.scheduler;
        let settings = format!(
            "{:?}{:?}{:?}{:?}{:?}{}{}",
            scheduler.mode,
            scheduler.manual_limit_bps,
            scheduler.per_day,
            scheduler.daily_limits_bps,
            scheduler.weekly_limits_bps,
            view.slots,
            view.qbt.shares
        );
        let settings = settings.bytes().fold(5381u64, |hash, byte| {
            hash.wrapping_mul(33) ^ u64::from(byte)
        });
        let keys = seen.iter().map(|s| s.key.as_str()).collect::<HashSet<_>>();
        let mut changed = settings != self.settings;
        self.settings = settings;
        changed |= seen.iter().any(|s| !self.sources.contains_key(&s.key));

        let gone = self
            .sources
            .keys()
            .filter(|key| *key != ALL && !keys.contains(key.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        for key in gone {
            let source = self.sources.remove(&key).expect("just listed");
            let finished = finished(view, &key);
            changed |= !finished;
            if finished {
                self.judge(&source);
            }
        }
        if changed {
            self.epoch += 1;
        }
    }

    /// Compare the forecasts for a finished download with how long it took.
    fn judge(&mut self, source: &Source) {
        for note in &source.notes {
            let actual = self.clock - note.at;
            if note.epoch == self.epoch && actual > 20.0 {
                let [early, likely, late] = note.range;
                self.learned.judge(actual, early, likely, late);
                self.dirty = true;
            }
        }
    }

    fn learn(&mut self, view: &View<'_>, seen: &[Seen<'_>], elapsed: f64) {
        let total = seen.iter().map(|s| s.speed).sum::<f64>();
        let limit = limit_now(view);
        let line = self.line_guess(view, total, elapsed);
        let room = limit.map_or(line, |limit| line.min(limit * self.learned.efficiency));
        let running = seen.iter().filter(|s| s.running).count();
        // How unlikely it is that the line is merely having a bad spell.
        let short = if limit.is_some_and(|limit| limit < line) {
            (room / total.max(1.0)).ln() / 0.12
        } else {
            (room / total.max(1.0)).ln() / self.learned.swing.max(0.12)
        };
        let fair = total / running.max(1) as f64;
        for item in seen {
            let source = self.sources.entry(item.key.clone()).or_default();
            if item.completed < source.completed {
                // It started over.
                *source = Source::default();
            }
            source.completed = item.completed;
            if !item.running || elapsed <= 0.0 {
                continue;
            }
            let quick = 1.0 - (-elapsed / 12.0).exp();
            source.speed +=
                (item.speed - source.speed) * if source.speed > 0.0 { quick } else { 1.0 };
            let before = source.peak;
            let fade = (-elapsed / 240.0).exp();
            source.peak = (source.peak * fade + source.speed * (1.0 - fade)).max(source.speed);
            if source.held > 40.0 && source.speed > before * 1.3 {
                source.elastic = true;
            }
            let steady = (item.speed.max(1.0) / source.speed.max(1.0)).ln().abs() < 0.12;
            // Either everything together leaves bandwidth unused, or this one
            // gets far less than the others it runs next to.
            let unused = short > 2.5 && total > 0.0;
            let behind = running > 1 && source.speed < fair * 0.5;
            if steady && item.speed > 0.0 && (unused || behind) {
                source.held = (source.held + elapsed).min(240.0);
            } else {
                source.held = (source.held - elapsed).max(0.0);
            }
        }
        if elapsed <= 0.0 || running == 0 || total <= 0.0 {
            self.reach = self.reach.filter(|_| running > 0);
            return;
        }

        let limited = limit.is_some_and(|limit| total > limit * 0.62 && limit < line * 1.05);
        // What goes to downloads that would take more if they could.
        let free = seen
            .iter()
            .filter(|item| self.sources.get(&item.key).is_some_and(|s| !s.is_held()))
            .map(|item| item.speed)
            .sum::<f64>();
        self.reach = limit
            .filter(|_| limited && free > total * 0.35)
            .map(|limit| {
                let now = (total / limit).clamp(0.4, 1.0);
                let (share, seconds) = self.reach.unwrap_or((now, 0.0));
                let pace = seconds.clamp(10.0, 120.0);
                let share = share + (now - share) * (1.0 - (-elapsed / pace).exp());
                (share, seconds + elapsed)
            });
        let minute = &mut self.minute;
        minute.seconds += elapsed;
        minute.bytes += total * elapsed;
        minute.limit = limit.unwrap_or(0.0);
        if limited {
            minute.limited += elapsed;
        } else if free > total * 0.35 && (running > 1 || total > line * 0.7) {
            // Slow servers on their own say nothing about the line.
            minute.full += elapsed;
        }
        if minute.seconds < 60.0 {
            return;
        }
        let minute = std::mem::take(&mut self.minute);
        let speed = minute.bytes / minute.seconds;
        if minute.limited > minute.seconds * 0.9 {
            self.learned.saw_efficiency(speed / minute.limit.max(1.0));
            self.dirty = true;
        } else if minute.full > minute.seconds * 0.8 {
            self.learned.saw_line(view.now.hour() as usize, speed);
            self.minutes.push_back(speed);
            while self.minutes.len() > MINUTES_KEPT {
                self.minutes.pop_front();
            }
            self.learned.saw_swings(&self.minutes);
            self.dirty = true;
        }
    }

    /// The line's speed as far as it is known right now.
    fn line_guess(&mut self, view: &View<'_>, total: f64, elapsed: f64) -> f64 {
        let limit = limit_now(view);
        let limited = limit.is_some_and(|limit| total > limit * 0.62);
        let usual = self.learned.usual(view.now.hour() as usize);
        let told = view
            .scheduler
            .usual_internet_speed_bps
            .map(|bps| bps as f64);
        let base = usual.or(told);
        let (_, _, memory) = self.learned.swings();
        let settled = (total.max(1.0) / self.total.max(1.0)).ln().abs() < 0.1;
        self.total += (total - self.total) * (1.0 - (-elapsed / 20.0).exp());
        let remembered = self
            .recent
            .filter(|(_, seen)| self.clock - seen < memory * 2.0)
            .map(|(speed, _)| speed);
        // While a limit hides the line, or things are only getting started,
        // what was known before is the best there is. The line can surely do
        // what the schedule allows, or nobody would have set it.
        if limited || !settled {
            return remembered
                .or(base)
                .or_else(|| highest_limit(view))
                .or(limit)
                .unwrap_or(total)
                .max(total);
        }
        if total > 0.0 {
            let (recent, seen) = self.recent.get_or_insert((total, self.clock));
            *seen = self.clock;
            // Speeding up proves the line can do it; slowing down may be the
            // sources' doing, so that is believed more slowly.
            let pace = if total > *recent { 45.0 } else { 120.0 };
            *recent += (total - *recent) * (1.0 - (-elapsed / pace).exp());
            return match usual {
                // Nothing running now can fill the line it is known to be.
                Some(usual) if self.sources.values().any(Source::is_held) => recent.max(usual),
                _ => *recent,
            };
        }
        remembered.or(base).unwrap_or(0.0)
    }

    fn world(&mut self, view: &View<'_>, seen: &[Seen<'_>]) -> World {
        let total = seen.iter().map(|s| s.speed).sum::<f64>();
        let recent = self.line_guess(view, total, 0.0);
        let told = view
            .scheduler
            .usual_internet_speed_bps
            .map(|bps| bps as f64);
        let known = self.learned.minutes();
        let start = view.now
            - Duration::minutes(i64::from(view.now.minute()))
            - Duration::seconds(i64::from(view.now.second()))
            - Duration::nanoseconds(i64::from(view.now.nanosecond()));
        let hours = (0..48)
            .map(|ahead| {
                let hour = (start + Duration::hours(ahead)).hour() as usize;
                let learned = self.learned.usual(hour);
                match (learned, told) {
                    // Little experience yields to what the person said.
                    (Some(learned), Some(told)) => {
                        let trust = known / (known + 45.0);
                        (learned.ln() * trust + told.ln() * (1.0 - trust)).exp()
                    }
                    (Some(speed), None) | (None, Some(speed)) => speed,
                    (None, None) => recent,
                }
            })
            .collect::<Vec<_>>();
        let (fast, slow, memory) = self.learned.swings();

        // Fresh downloads get the share a typical one has.
        let mut speeds = seen
            .iter()
            .filter(|s| s.running && s.speed > 0.0)
            .map(|s| {
                self.sources
                    .get(&s.key)
                    .map_or(s.speed, |source| source.speed)
            })
            .filter(|speed| *speed > 0.0)
            .collect::<Vec<_>>();
        speeds.sort_by(f64::total_cmp);
        let typical = if speeds.is_empty() {
            1.0
        } else {
            quantile(&speeds, 0.5)
        };
        let mut turns = seen.iter().map(|s| s.batch).collect::<Vec<_>>();
        turns.sort();
        turns.dedup();
        if let Some(active) = view.active_batch
            && let Some(place) = turns.iter().position(|batch| *batch == active)
        {
            let active = turns.remove(place);
            turns.insert(0, active);
        }
        let jobs = seen
            .iter()
            .map(|item| {
                let source = self.sources.get(&item.key).cloned().unwrap_or_default();
                let mut ceiling = item.ceiling.map_or(f64::INFINITY, |bps| bps as f64);
                let mut ceiling_trust = 1.0;
                if item.running && source.is_held() {
                    ceiling = ceiling.min(source.peak.max(1.0) * 1.03);
                    ceiling_trust = 0.6 + 0.4 * (source.held / 240.0);
                }
                Job {
                    key: item.key.clone(),
                    name: item.name.to_string(),
                    side: item.side,
                    turn: match item.side {
                        Side::AriaTui => turns.iter().position(|b| *b == item.batch).unwrap_or(0),
                        Side::QBittorrent => 0,
                    },
                    remaining: (item.total > 0)
                        .then(|| item.total.saturating_sub(item.completed) as f64),
                    running: item.running,
                    needs_slot: item.needs_slot,
                    weight: if item.running && source.speed > 0.0 {
                        source.speed.max(typical * 0.05)
                    } else {
                        typical
                    },
                    ceiling,
                    ceiling_trust,
                }
            })
            .collect();
        World {
            jobs,
            slots: usize::from(view.slots.max(1)),
            qbt_slots: view.qbt.slots.map_or(usize::MAX, |slots| slots as usize),
            limits: limits_ahead(view, start),
            efficiency: match self.reach {
                // What it is now says more than what it usually is.
                Some((now, seconds)) => {
                    let trust = seconds / (seconds + 25.0);
                    now * trust + self.learned.efficiency * (1.0 - trust)
                }
                None => self.learned.efficiency,
            },
            efficiency_doubt: if self.reach.is_some() { 0.02 } else { 0.04 },
            shared: view.qbt.shares,
            qbt_ceiling: view.qbt.ceiling.map_or(f64::INFINITY, |bps| bps as f64),
            line: Line {
                recent: if recent > 0.0 { recent } else { hours[0] },
                hours,
                memory,
                fast,
                slow,
                // A line that has been watched for hours holds few surprises.
                doubt: 0.05 + 0.25 * (-known / 90.0).exp(),
                outages: view.outages.unwrap_or((0.0, 0.0)),
            },
            to_next_hour: 3600.0 - (view.now - start).num_milliseconds() as f64 / 1000.0,
        }
    }

    fn forecast(&mut self, view: &View<'_>, seen: &[Seen<'_>]) {
        self.forecasts.clear();
        self.expected = None;
        if seen.is_empty() {
            return;
        }
        let world = self.world(view, seen);
        let runs = if seen.len() > LONG_QUEUE {
            RUNS / 3
        } else {
            RUNS
        };
        let mut ends = vec![Vec::with_capacity(runs); seen.len()];
        let mut starts = vec![Vec::with_capacity(runs); seen.len()];
        let mut last = Vec::with_capacity(runs);
        for run in 0..runs {
            let outcome = world.play(Some(run as u64), None);
            let mut latest: f64 = 0.0;
            for (index, (end, start)) in outcome.ends.iter().zip(&outcome.starts).enumerate() {
                ends[index].push(*end);
                starts[index].push(*start);
                if world.jobs[index].remaining.is_some() {
                    latest = latest.max(*end);
                }
            }
            last.push(latest);
        }
        let mut stretches = Vec::new();
        let expected = world.play(None, Some(&mut stretches));
        let limit = world.limits[0].1;

        for (index, job) in world.jobs.iter().enumerate() {
            let Some(range) = range(&mut ends[index]) else {
                if let Some(source) = self.sources.get_mut(&job.key) {
                    source.shown = None;
                }
                continue;
            };
            let raw = range;
            let range = self.correct(range);
            let shown = self.steady(&job.key, range);
            self.note(&job.key, raw, shown);
            let waits = !job.running;
            let starts = waits
                .then(|| range_middle(&mut starts[index]))
                .flatten()
                .or_else(|| waits.then_some(expected.starts[index]))
                .filter(|start| start.is_finite());
            let [early, likely, late] = shown.map(|seconds| seconds.max(0.0).round() as u64);
            self.forecasts.insert(
                job.key.clone(),
                Forecast {
                    likely,
                    early,
                    late,
                    starts: starts.map(|start| start.round() as u64),
                    holds_back: holds_back(&world, index, &stretches, limit),
                },
            );
        }
        if world.jobs.len() > 1
            && let Some(range) = range(&mut last)
        {
            let range = self.correct(range);
            let [early, likely, late] = self.steady(ALL, range).map(|s| s.max(0.0).round() as u64);
            self.forecasts.insert(
                ALL.into(),
                Forecast {
                    likely,
                    early,
                    late,
                    ..Default::default()
                },
            );
        }
        self.expected = Some((world, stretches));
    }

    /// Apply what past forecasts teach.
    fn correct(&self, [early, likely, late]: [f64; 3]) -> [f64; 3] {
        let (stretch, widen) = self.learned.correction(likely);
        let middle = likely * stretch;
        let reach = |edge: f64| middle * ((edge / likely).ln() * widen).exp();
        if likely <= 0.0 {
            return [early, likely, late];
        }
        // Beyond this, "nobody knows" says as much as a date months away.
        let worst = (middle * 6.0 + 600.0).min(HORIZON);
        [
            reach(early.max(likely * 0.05)),
            middle,
            reach(late).min(worst.max(middle)),
        ]
    }

    /// Small changes ease in; a real change shows at once.
    fn steady(&mut self, key: &str, range: [f64; 3]) -> [f64; 3] {
        let clock = self.clock;
        let source = self.sources.entry(key.to_string()).or_default();
        let target = range.map(|seconds| clock + seconds);
        let shown = match source.shown {
            Some(shown) => {
                let width = ((range[2] - range[0]) * 0.5).max(range[1] * 0.03).max(2.0);
                let off = (target[1] - shown[1]).abs() / width;
                let step = (0.06 + off * off * 0.6).min(1.0);
                std::array::from_fn(|i| {
                    // An end that is far off the mark needn't wait for the
                    // middle to move.
                    let left = (shown[i] - clock).max(1.0);
                    let apart = (range[i].max(1.0) / left).ln();
                    let step = step.max((apart * apart * 0.6).min(1.0));
                    shown[i] + (target[i] - shown[i]) * step
                })
            }
            None => target,
        };
        source.shown = Some(shown);
        shown.map(|moment| moment - clock)
    }

    /// Remember a forecast now and then, to judge it when the time comes.
    fn note(&mut self, key: &str, raw: [f64; 3], shown: [f64; 3]) {
        let (clock, epoch) = (self.clock, self.epoch);
        let Some(source) = self.sources.get_mut(key) else {
            return;
        };
        let due = source.noted_at + (shown[1] * 0.25).max(30.0);
        if (source.notes.is_empty() && clock > 30.0) || clock > due {
            source.noted_at = clock;
            if source.notes.len() >= 6 {
                source.notes.remove(0);
            }
            // The uncorrected forecast is what the correction must fix.
            source.notes.push(Note {
                at: clock,
                range: raw,
                epoch,
            });
        }
    }

    /// The expected future of one download, step by step.
    pub fn plan(&self, key: &str) -> Option<Plan> {
        let forecast = self.forecasts.get(key)?.clone();
        let (world, stretches) = self.expected.as_ref()?;
        let index = world.jobs.iter().position(|job| job.key == key)?;
        let mut phases: Vec<Phase> = Vec::new();
        let mut count = 0;
        for stretch in stretches {
            let speed = |at: usize| {
                let found = stretch.speeds.iter().find(|(job, _)| *job == at);
                found.map_or(0.0, |(_, speed)| *speed)
            };
            let own = speed(index);
            let peers = stretch
                .speeds
                .iter()
                .filter(|(job, _)| *job != index)
                .map(|(job, _)| world.jobs[*job].name.clone())
                .collect::<Vec<_>>();
            let (end, finished) = match stretch.ended_by {
                Ending::Finished(job) if job == index => ("done", None),
                Ending::Finished(job) => ("peer", Some(world.jobs[job].name.clone())),
                Ending::LimitChange => ("schedule", None),
                Ending::Started | Ending::LineChange => ("line", None),
            };
            let done = end == "done";
            let phase = Phase {
                start: stretch.start.round() as u64,
                duration: (stretch.end - stretch.start).round().max(1.0) as u64,
                speed: own.round() as u64,
                aggregate: stretch.speeds.iter().map(|(_, s)| s).sum::<f64>().round() as u64,
                peer_count: peers.len(),
                peer_names: peers.into_iter().take(3).collect(),
                end: end.into(),
                finished_peer: finished,
            };
            // Merge what looks the same, like the line easing back to normal.
            match phases.last_mut() {
                // Why others change speed doesn't matter while this one waits.
                Some(last) if last.speed == 0 && phase.speed == 0 => {
                    last.duration = phase.start + phase.duration - last.start;
                    last.end = phase.end;
                    last.finished_peer = phase.finished_peer;
                }
                // Nor does a minute of getting up to speed.
                Some(last)
                    if last.end == "line"
                        && last.duration < 90
                        && last.speed > 0
                        && phase.speed > 0 =>
                {
                    let start = last.start;
                    *last = Phase {
                        duration: phase.start + phase.duration - start,
                        start,
                        ..phase
                    };
                }
                Some(last)
                    if last.end == "line"
                        && last.peer_names == phase.peer_names
                        && last.peer_count == phase.peer_count
                        && close(last.speed, phase.speed) =>
                {
                    last.duration = phase.start + phase.duration - last.start;
                    last.end = phase.end;
                    last.finished_peer = phase.finished_peer;
                }
                _ => {
                    count += 1;
                    if phases.len() < MAX_PHASES {
                        phases.push(phase);
                    }
                }
            }
            if done {
                break;
            }
        }
        Some(Plan {
            speed_now: phases.first().map_or(0, |phase| phase.speed),
            forecast,
            phase_count: count,
            phases,
        })
    }
}

fn close(a: u64, b: u64) -> bool {
    a.abs_diff(b) * 7 <= a.max(b)
}

/// The middle 80% and the median, or `None` if it mostly never ends.
fn range(ends: &mut [f64]) -> Option<[f64; 3]> {
    ends.sort_by(f64::total_cmp);
    let likely = quantile(ends, 0.5);
    if !likely.is_finite() {
        return None;
    }
    let late = quantile(ends, 0.9);
    let late = if late.is_finite() { late } else { HORIZON };
    // Nothing is ever known to the second.
    Some([
        quantile(ends, 0.1).min(likely * 0.97),
        likely,
        late.max(likely * 1.03),
    ])
}

fn range_middle(values: &mut [f64]) -> Option<f64> {
    range(values).map(|range| range[1])
}

fn holds_back(world: &World, index: usize, stretches: &[Stretch], limit: Option<f64>) -> HoldsBack {
    let job = &world.jobs[index];
    let same_side = |other: &&Job| other.side == job.side && other.running;
    if !job.running {
        let batch = world
            .jobs
            .iter()
            .filter(same_side)
            .any(|other| other.turn < job.turn);
        return if batch {
            HoldsBack::Batch
        } else {
            HoldsBack::Slot
        };
    }
    let Some(first) = stretches.first() else {
        return HoldsBack::Line;
    };
    let speed = |at: usize| {
        let found = first.speeds.iter().find(|(job, _)| *job == at);
        found.map_or(0.0, |(_, speed)| *speed)
    };
    let total = first.speeds.iter().map(|(_, speed)| speed).sum::<f64>();
    if job.ceiling.is_finite() && speed(index) >= job.ceiling * 0.9 {
        HoldsBack::Source
    } else if speed(index) < total * 0.6 {
        HoldsBack::Others
    } else if limit.is_some_and(|limit| limit < world.line.recent) {
        HoldsBack::Limit
    } else {
        HoldsBack::Line
    }
}

/// Whether a download that left the queue did so by finishing.
fn finished(view: &View<'_>, key: &str) -> bool {
    if key == ALL {
        return false;
    }
    if view.downloads.iter().any(|item| item.gid == key) {
        return false;
    }
    if let Some(item) = view.history.iter().find(|item| item.gid == key) {
        return item.status == DownloadStatus::Complete;
    }
    let torrent = view.torrents.iter().find(|t| gid(&t.hash) == key);
    torrent.is_some_and(Torrent::is_complete)
}

fn look<'a>(view: &View<'a>) -> Vec<Seen<'a>> {
    let own = view.downloads.iter().filter_map(|item| {
        let held = item.status == DownloadStatus::Paused && item.queue_held;
        let running = item.status == DownloadStatus::Active;
        (running || held || item.status == DownloadStatus::Waiting).then(|| Seen {
            key: item.gid.clone(),
            name: &item.name,
            side: Side::AriaTui,
            batch: BatchTarget::of(item.batch),
            total: item.total_bytes,
            completed: item.completed_bytes,
            speed: if running {
                item.download_speed_bps as f64
            } else {
                0.0
            },
            running,
            needs_slot: !item.is_torrent(),
            ceiling: None,
        })
    });
    let torrents = view.torrents.iter().filter(|_| view.qbt.local);
    let torrents = torrents.filter_map(|torrent| {
        // A stalled torrent has nobody to download from, so there is nothing
        // to forecast.
        let running = matches!(
            torrent.state,
            TorrentState::Downloading | TorrentState::Metadata
        ) || (torrent.state == TorrentState::Stalled
            && torrent.download_speed_bps > 0);
        (running || torrent.state == TorrentState::Queued).then(|| Seen {
            key: gid(&torrent.hash),
            name: &torrent.name,
            side: Side::QBittorrent,
            batch: BatchTarget::Unassigned,
            total: torrent.total_bytes,
            completed: torrent.completed_bytes,
            speed: torrent.download_speed_bps as f64,
            running,
            needs_slot: !torrent.forced,
            ceiling: torrent.download_limit_bps,
        })
    });
    own.chain(torrents).collect()
}

fn limit_now(view: &View<'_>) -> Option<f64> {
    let limit = view.scheduler.effective_limit_bps;
    limit.filter(|bps| *bps > 0).map(|bps| bps as f64)
}

fn highest_limit(view: &View<'_>) -> Option<f64> {
    let limits = view.scheduler.all_effective_limits().flatten();
    limits.max().map(|bps| bps as f64)
}

/// The limits from now on. Hours are counted on the clock, so days with 23 or
/// 25 of them come out right.
fn limits_ahead(view: &View<'_>, start: DateTime<Local>) -> Vec<(f64, Option<f64>)> {
    if view.scheduler.mode == SpeedMode::Manual {
        return vec![(0.0, limit_now(view))];
    }
    let mut limits: Vec<(f64, Option<f64>)> = Vec::new();
    for ahead in 0..HOURS_AHEAD {
        let at = start + Duration::hours(ahead);
        let limit = view
            .scheduler
            .limit_at(
                at.weekday().num_days_from_monday() as usize,
                at.hour() as usize,
            )
            .filter(|bps| *bps > 0)
            .map(|bps| bps as f64);
        if limits.last().is_none_or(|(_, last)| *last != limit) {
            let offset = (at - view.now).num_milliseconds() as f64 / 1000.0;
            limits.push((offset.max(0.0), limit));
        }
    }
    limits
}

#[cfg(test)]
mod tests;
