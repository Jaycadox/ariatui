//! The queue, simulated.
//!
//! One run plays the whole queue forward in time: which downloads hold a slot,
//! whose batch has its turn, what the limit is in that hour, how the line's
//! speed wanders, and who gets how much of it. Every download that finishes
//! changes what the others get. Playing many runs with different luck gives a
//! range for every download at once.

/// Further ahead than this nobody can say anything useful.
pub const HORIZON: f64 = 45.0 * 86_400.0;
/// Connecting, following redirects, and ramping up.
const START_DELAY: f64 = 2.5;
const EPSILON: f64 = 1e-6;
/// How long short swings of the line last.
const FAST_TAU: f64 = 60.0;
const MAX_STEPS: usize = 6_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    AriaTui,
    QBittorrent,
}

#[derive(Debug, Clone)]
pub struct Job {
    pub key: String,
    pub name: String,
    pub side: Side,
    /// Batches run in this order, lowest first.
    pub turn: usize,
    /// `None` while its size isn't known: it takes bandwidth and never ends.
    pub remaining: Option<f64>,
    pub running: bool,
    /// Counts against the limit on how many run at once.
    pub needs_slot: bool,
    /// Its share when it competes with others.
    pub weight: f64,
    /// The fastest its source seems to go; infinite when nothing suggests one.
    pub ceiling: f64,
    /// How sure that is, from 0 to 1.
    pub ceiling_trust: f64,
}

/// What the line can do.
#[derive(Debug, Clone)]
pub struct Line {
    /// The speed of the last minutes, in bytes per second.
    pub recent: f64,
    /// The usual speed for each of the next hours, starting with this one.
    pub hours: Vec<f64>,
    /// How long a spell of good or bad speed lasts, in seconds. The recent
    /// speed says less and less about later than that.
    pub memory: f64,
    /// Short swings and long spells, as standard deviations of the logarithm.
    /// The usual speed is their middle, so the average lies above it.
    pub fast: f64,
    pub slow: f64,
    /// How unsure the level itself is.
    pub doubt: f64,
    /// Outages per second, and how long they last on average.
    pub outages: (f64, f64),
}

#[derive(Debug, Clone)]
pub struct World {
    pub jobs: Vec<Job>,
    pub slots: usize,
    pub qbt_slots: usize,
    /// Limits in force from each moment on, in seconds from now. The first
    /// starts at 0.
    pub limits: Vec<(f64, Option<f64>)>,
    /// How much of a limit downloads really reach.
    pub efficiency: f64,
    /// How far off that can be.
    pub efficiency_doubt: f64,
    /// The limit is shared with qBittorrent, half each when both want it.
    pub shared: bool,
    /// qBittorrent's own ceiling.
    pub qbt_ceiling: f64,
    pub line: Line,
    /// Seconds until the next full hour.
    pub to_next_hour: f64,
}

/// A small, fast, repeatable random source. The same run always has the same
/// luck, so estimates move because the queue did and not because of the dice.
#[derive(Clone)]
pub struct Luck(u64);

impl Luck {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn uniform(&mut self) -> f64 {
        ((self.next() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }

    pub fn normal(&mut self) -> f64 {
        let radius = (-2.0 * self.uniform().ln()).sqrt();
        radius * (std::f64::consts::TAU * self.uniform()).cos()
    }

    fn poisson(&mut self, mean: f64) -> u32 {
        let stop = (-mean.min(30.0)).exp();
        let mut product = self.uniform();
        let mut count = 0;
        while product > stop {
            product *= self.uniform();
            count += 1;
        }
        count
    }
}

fn hash(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)
    })
}

/// When each job started and finished in one run; infinite if it never did.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub starts: Vec<f64>,
    pub ends: Vec<f64>,
}

/// A stretch of the expected run in which nothing changes.
#[derive(Debug, Clone)]
pub struct Stretch {
    pub start: f64,
    pub end: f64,
    /// `(job, speed)` for everything that runs.
    pub speeds: Vec<(usize, f64)>,
    pub ended_by: Ending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    LimitChange,
    LineChange,
    Finished(usize),
    Started,
}

impl World {
    fn limit_at(&self, time: f64) -> Option<f64> {
        let index = self.limits.partition_point(|(start, _)| *start <= time);
        self.limits[index.max(1) - 1].1
    }

    fn next_limit_change(&self, time: f64) -> f64 {
        let index = self.limits.partition_point(|(start, _)| *start <= time);
        self.limits
            .get(index)
            .map_or(f64::INFINITY, |(start, _)| *start)
    }

    /// The line's expected speed at some moment.
    fn line_at(&self, time: f64) -> f64 {
        let hours = &self.line.hours;
        let hour = if time < self.to_next_hour {
            0
        } else {
            1 + ((time - self.to_next_hour) / 3600.0) as usize
        };
        let usual = hours[if hour < hours.len() {
            hour
        } else {
            // The same hour of the last day that is known.
            hours.len() - 24.min(hours.len()) + (hour - hours.len()) % 24.min(hours.len())
        }];
        let trust = (-time / self.line.memory.max(1.0)).exp();
        if self.line.recent <= 0.0 || usual <= 0.0 {
            return self.line.recent * trust + usual * (1.0 - trust);
        }
        (self.line.recent.ln() * trust + usual.ln() * (1.0 - trust)).exp()
    }

    fn next_hour(&self, time: f64) -> f64 {
        if time < self.to_next_hour {
            self.to_next_hour
        } else {
            self.to_next_hour + (((time - self.to_next_hour) / 3600.0).floor() + 1.0) * 3600.0
        }
    }

    /// Which jobs run at the moment: per side the lowest turn that has work,
    /// running ones first, then the queue in order.
    fn running(&self, left: &[f64], started: &[bool], out: &mut Vec<usize>) {
        out.clear();
        for (side, slots) in [
            (Side::AriaTui, self.slots),
            (Side::QBittorrent, self.qbt_slots),
        ] {
            let open = |index: &usize| self.jobs[*index].side == side && left[*index] > EPSILON;
            let Some(turn) = (0..self.jobs.len())
                .filter(open)
                .map(|index| self.jobs[index].turn)
                .min()
            else {
                continue;
            };
            let from = out.len();
            let mut used = 0;
            for wants_running in [true, false] {
                for index in (0..self.jobs.len()).filter(open) {
                    let job = &self.jobs[index];
                    if job.turn != turn || started[index] != wants_running {
                        continue;
                    }
                    // What already runs keeps running, even above the slots.
                    if job.needs_slot && used >= slots && !wants_running {
                        continue;
                    }
                    used += usize::from(job.needs_slot);
                    out.push(index);
                }
            }
            out[from..].sort_unstable();
        }
    }

    /// Hand out the bandwidth there is. `ceilings` belongs to `running`.
    fn share(
        &self,
        line: f64,
        limit: Option<f64>,
        running: &[usize],
        ceilings: &[f64],
    ) -> Vec<f64> {
        let budget = limit.map_or(line, |limit| line.min(limit));
        let mut speeds = vec![0.0; running.len()];
        let of = |side: Side| {
            (0..running.len())
                .filter(|place| self.jobs[running[*place]].side == side)
                .collect::<Vec<_>>()
        };
        let sides = [of(Side::AriaTui), of(Side::QBittorrent)];
        let weight = |places: &[usize]| {
            let weights = places.iter().map(|p| self.jobs[running[*p]].weight);
            weights.sum::<f64>()
        };
        let wants = |places: &[usize], most: f64| {
            let wants = places.iter().map(|p| ceilings[*p]).sum::<f64>();
            wants.min(most)
        };
        // Under a shared limit both sides are worth the same. Otherwise they
        // compete on the line like any other connections.
        let even = self.shared && limit.is_some();
        let groups = [
            (
                if even { 1.0 } else { weight(&sides[0]) },
                wants(&sides[0], f64::INFINITY),
            ),
            (
                if even { 1.0 } else { weight(&sides[1]) },
                wants(&sides[1], self.qbt_ceiling),
            ),
        ];
        let parts = fill(budget, &groups);
        for (places, part) in sides.iter().zip(parts) {
            let group = places
                .iter()
                .map(|p| (self.jobs[running[*p]].weight, ceilings[*p]))
                .collect::<Vec<_>>();
            for (place, speed) in places.iter().zip(fill(part, &group)) {
                speeds[*place] = speed;
            }
        }
        speeds
    }

    /// Play the queue once. Without luck this is the expected run, which also
    /// records what happened when.
    pub fn play(&self, luck: Option<u64>, mut record: Option<&mut Vec<Stretch>>) -> Outcome {
        let count = self.jobs.len();
        let mut left = self
            .jobs
            .iter()
            .map(|job| job.remaining.unwrap_or(f64::INFINITY))
            .collect::<Vec<_>>();
        let mut started = self.jobs.iter().map(|job| job.running).collect::<Vec<_>>();
        let mut starts = self
            .jobs
            .iter()
            .map(|job| if job.running { 0.0 } else { f64::INFINITY })
            .collect::<Vec<_>>();
        let mut ready = vec![0.0; count];
        let mut ends = left
            .iter()
            .map(|left| if *left <= EPSILON { 0.0 } else { f64::INFINITY })
            .collect::<Vec<_>>();

        let line = &self.line;
        let mut dice = Luck::new(luck.unwrap_or(0).wrapping_add(1));
        let lucky = luck.is_some();
        let level = if lucky {
            dice.normal() * line.doubt
        } else {
            0.0
        };
        // The spell the line is in is part of its recent speed.
        let mut slow = 0.0;
        let reach = if lucky {
            (self.efficiency * (1.0 + dice.normal() * self.efficiency_doubt)).min(1.0)
        } else {
            self.efficiency
        };
        // How far each source's speed is from what it seems.
        let sources = self
            .jobs
            .iter()
            .map(|job| match luck {
                Some(run) => {
                    let mut own = Luck::new(hash(&job.key) ^ (run + 1).wrapping_mul(0x5851));
                    let off = (own.normal() * 0.1).exp();
                    // In some runs there is no ceiling after all.
                    if own.uniform() < job.ceiling_trust {
                        off
                    } else {
                        f64::INFINITY
                    }
                }
                None => 1.0,
            })
            .collect::<Vec<_>>();

        let mut time = 0.0;
        let mut running = Vec::new();
        for _ in 0..MAX_STEPS {
            if time >= HORIZON {
                break;
            }
            self.running(&left, &started, &mut running);
            for index in &running {
                if !started[*index] {
                    started[*index] = true;
                    starts[*index] = time;
                    ready[*index] = time + START_DELAY;
                }
            }
            // Only what has an end matters; stop once all of it is done.
            if !(0..count).any(|index| left[index].is_finite() && left[index] > EPSILON) {
                break;
            }
            let live = running
                .iter()
                .copied()
                .filter(|index| ready[*index] <= time + EPSILON)
                .collect::<Vec<_>>();
            let connecting = running
                .iter()
                .map(|index| ready[*index])
                .filter(|at| *at > time + EPSILON)
                .fold(f64::INFINITY, f64::min);

            // Look closely at the near future and coarsely at the far one.
            let pace = if lucky {
                (time * 0.09).clamp(20.0, 5_400.0)
            } else {
                f64::INFINITY
            };
            let limit_change = self.next_limit_change(time);
            let mut until = limit_change
                .min(self.next_hour(time))
                .min(connecting)
                .min(time + pace);
            let limit = self.limit_at(time);
            let mut speed = self.line_at(time + (until - time).min(3600.0) * 0.5);
            let mut up = 1.0;
            if lucky {
                let span = until - time;
                let keep = (-span / line.memory.max(1.0)).exp();
                slow = slow * keep + dice.normal() * line.slow * (1.0 - keep * keep).sqrt();
                // Over a long step short swings mostly cancel out.
                let fast = line.fast * (2.0 * FAST_TAU / (span + 2.0 * FAST_TAU)).sqrt();
                speed *= (level + slow + dice.normal() * fast).exp();
                // What the averaging above took away from the mean.
                speed *= ((line.fast.powi(2) - fast * fast) / 2.0).exp();
                let (rate, length) = line.outages;
                if rate > 0.0 {
                    let mut lost = 0.0;
                    for _ in 0..dice.poisson(rate * span) {
                        lost += -dice.uniform().ln() * length;
                    }
                    up = (1.0 - lost / span.max(1.0)).max(0.02);
                }
            } else {
                let settled = 1.0 - (-2.0 * time / line.memory.max(1.0)).exp();
                speed *= ((line.fast.powi(2) + line.slow.powi(2) * settled) / 2.0).exp();
                up = 1.0 - (line.outages.0 * line.outages.1).min(0.9);
            }
            let ceilings = live
                .iter()
                .map(|index| self.jobs[*index].ceiling * sources[*index])
                .collect::<Vec<_>>();
            let speeds = self
                .share(speed, limit.map(|limit| limit * reach), &live, &ceilings)
                .into_iter()
                .map(|speed| speed * up)
                .collect::<Vec<_>>();

            let mut first = None;
            for (index, speed) in live.iter().zip(&speeds) {
                if *speed > EPSILON && left[*index].is_finite() {
                    let end = time + left[*index] / speed;
                    if end < until {
                        until = end;
                        first = Some(*index);
                    }
                }
            }
            if !until.is_finite() {
                break;
            }
            let span = (until - time).max(0.0);
            for (index, speed) in live.iter().zip(&speeds) {
                left[*index] -= speed * span;
                if Some(*index) == first || left[*index] <= 1.0 {
                    left[*index] = 0.0;
                    ends[*index] = until;
                }
            }
            if let Some(record) = record.as_deref_mut() {
                record.push(Stretch {
                    start: time,
                    end: until,
                    speeds: live.iter().copied().zip(speeds).collect(),
                    ended_by: match first {
                        Some(index) => Ending::Finished(index),
                        None if until >= limit_change - EPSILON => Ending::LimitChange,
                        None if until >= connecting - EPSILON => Ending::Started,
                        None => Ending::LineChange,
                    },
                });
            }
            time = until;
        }
        Outcome { starts, ends }
    }
}

/// Divide `budget` by weight, never giving anyone more than their ceiling and
/// passing on what they leave.
fn fill(mut budget: f64, wants: &[(f64, f64)]) -> Vec<f64> {
    let mut given = vec![0.0; wants.len()];
    let mut open = (0..wants.len())
        .filter(|index| wants[*index].0 > 0.0 && wants[*index].1 > 0.0)
        .collect::<Vec<_>>();
    while !open.is_empty() && budget > EPSILON {
        let total = open.iter().map(|index| wants[*index].0).sum::<f64>();
        let per = budget / total;
        let full = open
            .iter()
            .copied()
            .filter(|index| wants[*index].1 <= per * wants[*index].0)
            .collect::<Vec<_>>();
        if full.is_empty() {
            for index in &open {
                given[*index] = per * wants[*index].0;
            }
            break;
        }
        for index in &full {
            given[*index] = wants[*index].1;
            budget -= wants[*index].1;
        }
        open.retain(|index| !full.contains(index));
    }
    given
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn job(key: &str, bytes: f64, running: bool) -> Job {
        Job {
            key: key.into(),
            name: key.into(),
            side: Side::AriaTui,
            turn: 0,
            remaining: Some(bytes),
            running,
            needs_slot: true,
            weight: 1.0,
            ceiling: f64::INFINITY,
            ceiling_trust: 1.0,
        }
    }

    pub(crate) fn world(speed: f64, jobs: Vec<Job>) -> World {
        World {
            jobs,
            slots: 1,
            qbt_slots: 3,
            limits: vec![(0.0, None)],
            efficiency: 1.0,
            efficiency_doubt: 0.0,
            shared: false,
            qbt_ceiling: f64::INFINITY,
            line: Line {
                recent: speed,
                hours: vec![speed; 24],
                memory: 3600.0,
                fast: 0.0,
                slow: 0.0,
                doubt: 0.0,
                outages: (0.0, 0.0),
            },
            to_next_hour: 1800.0,
        }
    }

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 0.01, "{actual} != {expected}");
    }

    #[test]
    fn budgets_go_by_weight_and_leftovers_move_on() {
        assert_eq!(
            fill(100.0, &[(1.0, 10.0), (1.0, f64::INFINITY)]),
            [10.0, 90.0]
        );
        assert_eq!(fill(90.0, &[(1.0, 1e9), (2.0, 1e9)]), [30.0, 60.0]);
        assert_eq!(fill(100.0, &[(1.0, 10.0), (1.0, 20.0)]), [10.0, 20.0]);
        assert_eq!(fill(100.0, &[]), Vec::<f64>::new());
    }

    #[test]
    fn slots_and_turns_are_respected() {
        let mut later = job("later", 1000.0, false);
        later.turn = 1;
        let world = world(
            100.0,
            vec![job("a", 1000.0, true), job("b", 1000.0, false), later],
        );
        let run = world.play(None, None);
        near(run.ends[0], 10.0);
        near(run.starts[1], 10.0);
        near(run.ends[1], 20.0 + START_DELAY);
        near(run.ends[2], 30.0 + 2.0 * START_DELAY);
    }

    #[test]
    fn finished_downloads_leave_their_share() {
        let mut world = world(100.0, vec![job("a", 500.0, true), job("b", 1000.0, true)]);
        world.slots = 2;
        let run = world.play(None, None);
        near(run.ends[0], 10.0);
        near(run.ends[1], 15.0);
    }

    #[test]
    fn a_slow_source_does_not_speed_up() {
        let mut slow = job("slow", 1000.0, true);
        slow.ceiling = 10.0;
        let mut world = world(100.0, vec![slow, job("b", 900.0, true)]);
        world.slots = 2;
        let run = world.play(None, None);
        near(run.ends[0], 100.0);
        near(run.ends[1], 10.0);
    }

    #[test]
    fn limits_change_on_time_and_are_shared_evenly() {
        let mut torrent = job("t", 10_000.0, true);
        torrent.side = Side::QBittorrent;
        torrent.weight = 9.0;
        let mut world = world(1000.0, vec![job("a", 1500.0, true), torrent]);
        world.shared = true;
        world.limits = vec![(0.0, Some(100.0)), (10.0, Some(200.0))];
        let run = world.play(None, None);
        near(run.ends[0], 20.0);
        // Then it has all 200 to itself: 10,000 − 500 − 1,000 left.
        near(run.ends[1], 20.0 + 8500.0 / 200.0);
    }

    #[test]
    fn a_download_without_a_size_only_takes_bandwidth() {
        let mut stream = job("stream", 0.0, true);
        stream.remaining = None;
        let mut world = world(100.0, vec![stream, job("b", 500.0, true)]);
        world.slots = 2;
        let run = world.play(None, None);
        assert!(run.ends[0].is_infinite());
        near(run.ends[1], 10.0);
    }

    #[test]
    fn a_dead_line_ends_the_run() {
        let run = world(0.0, vec![job("a", 500.0, true)]).play(None, None);
        assert!(run.ends[0].is_infinite());
    }

    #[test]
    fn luck_is_repeatable_and_fair() {
        let mut world = world(1000.0, vec![job("a", 3_600_000.0, true)]);
        world.line.fast = 0.4;
        world.line.slow = 0.3;
        let once = world.play(Some(3), None).ends[0];
        assert_eq!(once, world.play(Some(3), None).ends[0]);
        let mean = (0..200)
            .map(|run| world.play(Some(run), None).ends[0])
            .sum::<f64>()
            / 200.0;
        // Swings around the middle add up to a little more than the middle.
        assert!((2900.0..3700.0).contains(&mean), "{mean}");
    }
}
