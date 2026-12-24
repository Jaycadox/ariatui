//! The forecaster against a world that doesn't share its assumptions: speeds
//! come from second-by-second play with regimes, jitter, evening slowdowns,
//! outages, and servers of their own mind.

use chrono::TimeZone;

use super::{sim::Luck, *};

const MIB: f64 = 1024.0 * 1024.0;

#[derive(Clone)]
struct Thing {
    item: DownloadItem,
    side: Side,
    left: f64,
    source: f64,
    weight: f64,
    speed: f64,
    shown: f64,
    done: Option<f64>,
}

fn thing(name: &str, mib: f64, batch: Option<u32>) -> Thing {
    Thing {
        item: DownloadItem {
            gid: name.into(),
            name: name.into(),
            status: DownloadStatus::Waiting,
            total_bytes: (mib * MIB) as u64,
            batch,
            ..Default::default()
        },
        side: Side::AriaTui,
        left: mib * MIB,
        source: f64::INFINITY,
        weight: 1.0,
        speed: 0.0,
        shown: 0.0,
        done: None,
    }
}

struct Truth {
    name: &'static str,
    start: DateTime<Local>,
    things: Vec<Thing>,
    slots: u8,
    line: f64,
    /// How violently the line moves.
    swing: f64,
    /// The line's share left at 19:00–23:00.
    evening: f64,
    /// Seconds between outages; 0 for none.
    outage_every: f64,
    schedule: Option<[Option<f64>; 24]>,
    manual: Option<f64>,
}

impl Truth {
    fn new(name: &'static str, things: Vec<Thing>) -> Self {
        Self {
            name,
            start: Local.with_ymd_and_hms(2026, 6, 10, 13, 20, 0).unwrap(),
            things,
            slots: 3,
            line: 20.0 * MIB,
            swing: 0.0,
            evening: 1.0,
            outage_every: 0.0,
            schedule: None,
            manual: None,
        }
    }
}

struct Score {
    errors: Vec<f64>,
    /// Only for downloads that were running, which is all size ÷ speed covers.
    running: Vec<f64>,
    naive: Vec<f64>,
    inside: usize,
}

impl Score {
    fn typical(errors: &[f64]) -> f64 {
        let mut sorted = errors.to_vec();
        sorted.sort_by(f64::total_cmp);
        if sorted.is_empty() {
            return f64::NAN;
        }
        (quantile(&sorted, 0.5).exp() - 1.0) * 100.0
    }

    fn bad(errors: &[f64]) -> f64 {
        let mut sorted = errors.to_vec();
        sorted.sort_by(f64::total_cmp);
        if sorted.is_empty() {
            return f64::NAN;
        }
        (quantile(&sorted, 0.9).exp() - 1.0) * 100.0
    }
}

/// One made-up day: play it, asking for forecasts on the way.
fn play(truth: &Truth, seed: u64, forecaster: &mut Forecaster) -> Score {
    const STEP: f64 = 2.0;
    let mut dice = Luck::new(seed);
    let mut things = truth.things.clone();
    let mut asked: Vec<(usize, f64, Option<Forecast>, Option<f64>)> = Vec::new();
    let mut time = 0.0;
    let (mut regime, mut drift) = (1.0f64, 0.0f64);
    let mut down_until = -1.0;
    while things.iter().any(|t| t.done.is_none()) && time < 3.0 * 86_400.0 {
        let now = truth.start + Duration::milliseconds((time * 1000.0) as i64);
        let hour = now.hour() as usize;
        let limit = match truth.schedule {
            Some(plan) => plan[hour],
            None => truth.manual,
        };
        // Congestion comes and goes in spells, with drift and jitter on top.
        if truth.swing > 0.0 && dice.uniform() < STEP / 700.0 {
            regime = (dice.normal() * truth.swing).exp().clamp(0.25, 2.0);
        }
        drift = drift * 0.98 + dice.normal() * truth.swing * 0.12;
        if truth.outage_every > 0.0
            && time > down_until
            && dice.uniform() < STEP / truth.outage_every
        {
            down_until = time + 5.0 - dice.uniform().ln() * 40.0;
        }
        let mut line = truth.line * regime * drift.exp();
        if (19..23).contains(&hour) {
            line *= truth.evening;
        }
        if time < down_until {
            line = 0.0;
        }

        // The queue: the lowest batch with work has its turn.
        let turn = things
            .iter()
            .filter(|t| t.done.is_none() && t.side == Side::AriaTui)
            .map(|t| BatchTarget::of(t.item.batch))
            .min();
        let mut used = 0;
        let mut running = Vec::new();
        for (index, thing) in things.iter_mut().enumerate() {
            if thing.done.is_some() {
                continue;
            }
            let own = thing.side == Side::AriaTui;
            let may = !own || Some(BatchTarget::of(thing.item.batch)) == turn;
            thing.item.queue_held = !may;
            thing.item.status = if !may {
                DownloadStatus::Paused
            } else if own && used >= truth.slots {
                DownloadStatus::Waiting
            } else {
                used += u8::from(own);
                running.push(index);
                DownloadStatus::Active
            };
        }
        let budget = limit.map_or(line, |limit| line.min(limit * 0.9));
        // AriaTUI and qBittorrent get half of a limit each, or what the other
        // leaves.
        let sides = [Side::AriaTui, Side::QBittorrent]
            .map(|side| running.iter().filter(|i| things[**i].side == side).count());
        let both = limit.is_some() && sides.iter().all(|count| *count > 0);
        let wants = running
            .iter()
            .map(|i| {
                let thing = &things[*i];
                let crowd = sides[usize::from(thing.side == Side::QBittorrent)] as f64;
                let weight = if both {
                    thing.weight / crowd
                } else {
                    thing.weight
                };
                (weight, thing.source)
            })
            .collect::<Vec<_>>();
        let given = divide(budget, &wants);
        for (place, index) in running.iter().enumerate() {
            let thing = &mut things[*index];
            let jitter = (dice.normal() * 0.12).exp();
            thing.speed = given[place] * jitter;
            thing.shown += (thing.speed - thing.shown) * 0.12;
        }

        if ((time / STEP) as u64).is_multiple_of(5) {
            let (own, torrents) = observe(&things);
            let history = history(&things);
            let scheduler = scheduler(truth, now, limit);
            forecaster.update(&View {
                now,
                scheduler: &scheduler,
                slots: truth.slots,
                active_batch: turn,
                downloads: &own,
                history: &history,
                torrents: &torrents,
                qbt: QbtSide {
                    local: !torrents.is_empty(),
                    shares: true,
                    ceiling: None,
                    slots: None,
                },
                outages: (truth.outage_every > 0.0).then_some((1.0 / truth.outage_every, 45.0)),
            });
            if time > 90.0 && ((time / STEP) as u64).is_multiple_of(60) {
                for (index, thing) in things.iter().enumerate() {
                    if thing.done.is_none() {
                        let key = match thing.side {
                            Side::AriaTui => thing.item.gid.clone(),
                            Side::QBittorrent => gid(&thing.item.gid),
                        };
                        let naive = (thing.shown > 0.0).then(|| thing.left / thing.shown);
                        let forecast = forecaster.forecasts().get(&key).cloned();
                        asked.push((index, time, forecast, naive));
                    }
                }
            }
        }

        for index in running {
            let thing = &mut things[index];
            thing.left -= thing.speed * STEP;
            if thing.left <= 0.0 {
                thing.left = 0.0;
                thing.done = Some(time + STEP);
                thing.speed = 0.0;
                thing.shown = 0.0;
            }
            thing.item.completed_bytes = thing.item.total_bytes - thing.left as u64;
        }
        time += STEP;
    }

    let mut score = Score {
        errors: Vec::new(),
        running: Vec::new(),
        naive: Vec::new(),
        inside: 0,
    };
    for (index, at, forecast, naive) in asked {
        let actual = things[index].done.unwrap() - at;
        if actual < 60.0 {
            continue;
        }
        let forecast = forecast.unwrap_or_else(|| {
            panic!(
                "{}: nothing for {} at {at}",
                truth.name, things[index].item.name
            )
        });
        let off = |guess: f64| (guess.max(1.0) / actual).ln().abs();
        score.errors.push(off(forecast.likely as f64));
        if let Some(naive) = naive {
            score.naive.push(off(naive));
            score.running.push(off(forecast.likely as f64));
        }
        let (early, late) = (forecast.early as f64, forecast.late as f64);
        score.inside += usize::from((early - 3.0..=late + 3.0).contains(&actual));
    }
    score
}

fn divide(mut rest: f64, wants: &[(f64, f64)]) -> Vec<f64> {
    let mut given = vec![0.0; wants.len()];
    for _ in 0..wants.len() {
        let open = (0..wants.len()).filter(|i| given[*i] < wants[*i].1 * 0.999);
        let open = open.collect::<Vec<_>>();
        let total = open.iter().map(|i| wants[*i].0).sum::<f64>();
        if total <= 0.0 || rest < 1.0 {
            break;
        }
        let part = rest / total;
        for i in open {
            let more = (part * wants[i].0).min(wants[i].1 - given[i]);
            given[i] += more;
            rest -= more;
        }
    }
    given
}

fn observe(things: &[Thing]) -> (Vec<DownloadItem>, Vec<Torrent>) {
    let open = things.iter().filter(|t| t.done.is_none());
    let (own, torrents): (Vec<&Thing>, Vec<&Thing>) = open.partition(|t| t.side == Side::AriaTui);
    let own = own.into_iter().map(|thing| DownloadItem {
        download_speed_bps: thing.shown as u64,
        ..thing.item.clone()
    });
    let torrents = torrents.into_iter().map(|thing| Torrent {
        hash: thing.item.gid.clone(),
        name: thing.item.name.clone(),
        state: TorrentState::Downloading,
        total_bytes: thing.item.total_bytes,
        completed_bytes: thing.item.completed_bytes,
        download_speed_bps: thing.shown as u64,
        ..Default::default()
    });
    (own.collect(), torrents.collect())
}

fn history(things: &[Thing]) -> Vec<DownloadItem> {
    let done = things.iter().filter(|t| t.done.is_some());
    done.map(|thing| DownloadItem {
        status: DownloadStatus::Complete,
        ..thing.item.clone()
    })
    .collect()
}

fn scheduler(truth: &Truth, now: DateTime<Local>, limit: Option<f64>) -> SchedulerSnapshot {
    let bps = |limit: Option<f64>| limit.map(|limit| limit as u64);
    SchedulerSnapshot {
        mode: match truth.schedule {
            Some(_) => SpeedMode::Scheduled,
            None => SpeedMode::Manual,
        },
        manual_limit_bps: bps(truth.manual),
        effective_limit_bps: bps(limit),
        current_hour: now.hour() as u8,
        daily_limits_bps: truth.schedule.unwrap_or([None; 24]).map(bps).to_vec(),
        ..Default::default()
    }
}

fn worlds() -> Vec<Truth> {
    let three = || {
        vec![
            thing("a", 9_000.0, None),
            thing("b", 24_000.0, None),
            thing("c", 15_000.0, None),
        ]
    };
    let mut plan = [Some(4.0 * MIB); 24];
    plan[15..19].fill(Some(12.0 * MIB));
    plan[19..].fill(None);
    let mut slow = three();
    slow[0].source = 1.5 * MIB;
    slow[2].source = 3.0 * MIB;
    let mut torrents = three();
    torrents[1].side = Side::QBittorrent;
    let small = (0..40).map(|i| {
        thing(
            &format!("s{i}"),
            60.0 + f64::from(i * 37 % 11) * 90.0,
            Some(i / 14),
        )
    });
    let batches = vec![
        thing("one", 6_000.0, Some(1)),
        thing("two", 9_000.0, Some(1)),
        thing("three", 14_000.0, Some(2)),
        thing("four", 3_000.0, Some(3)),
        thing("five", 20_000.0, Some(3)),
        thing("last", 8_000.0, None),
    ];
    let mut mixed = batches.clone();
    mixed[1].source = 2.0 * MIB;
    mixed[4].weight = 2.5;
    vec![
        Truth::new("steady", three()),
        Truth {
            swing: 0.35,
            ..Truth::new("fluctuating", three())
        },
        Truth {
            schedule: Some(plan),
            swing: 0.2,
            ..Truth::new("schedule", three())
        },
        Truth {
            swing: 0.25,
            slots: 2,
            ..Truth::new("batches", batches)
        },
        Truth {
            swing: 0.2,
            ..Truth::new("slow servers", slow)
        },
        Truth {
            swing: 0.25,
            evening: 0.35,
            start: Local.with_ymd_and_hms(2026, 6, 10, 17, 40, 0).unwrap(),
            line: 6.0 * MIB,
            ..Truth::new("evening slowdown", three())
        },
        Truth {
            swing: 0.3,
            outage_every: 420.0,
            ..Truth::new("outages", three())
        },
        Truth {
            manual: Some(8.0 * MIB),
            swing: 0.2,
            ..Truth::new("shared with torrents", torrents)
        },
        Truth {
            swing: 0.25,
            ..Truth::new("many small files", small.collect())
        },
        Truth {
            schedule: Some(plan),
            swing: 0.35,
            slots: 2,
            outage_every: 900.0,
            evening: 0.6,
            ..Truth::new("everything at once", mixed)
        },
    ]
}

/// Prints how good forecasts are in every kind of world. Slow without
/// optimizations: `cargo test --release forecasts_hold_up -- --nocapture`.
#[test]
fn a_wild_first_guess_is_dropped_quickly_and_never_absurd() {
    let mut forecaster = Forecaster::default();
    let wild = forecaster.correct([100.0, 5_000.0, HORIZON]);
    assert!(wild[2] <= 5_000.0 * 6.0 + 600.0, "{wild:?}");
    forecaster.steady("x", [4_000.0, 5_000.0, 30_000.0]);
    for _ in 0..3 {
        forecaster.steady("x", [4_600.0, 5_000.0, 5_600.0]);
    }
    let shown = forecaster.steady("x", [4_600.0, 5_000.0, 5_600.0]);
    assert!(shown[2] < 8_000.0, "{shown:?}");
}

#[test]
fn forecasts_hold_up_in_worlds_they_were_not_made_for() {
    let quick = cfg!(debug_assertions);
    let mut all = Score {
        errors: Vec::new(),
        running: Vec::new(),
        naive: Vec::new(),
        inside: 0,
    };
    println!(
        "{:<22}{:>9}{:>9}{:>9} |{:>9}{:>9} |{:>9}{:>9}",
        "", "typical", "worst10%", "in range", "running", "worst10%", "naive", "worst10%"
    );
    for truth in worlds() {
        if quick && !matches!(truth.name, "schedule" | "slow servers") {
            continue;
        }
        let mut forecaster = Forecaster::new(Learned::default());
        // The first days teach it the line; only later ones count.
        let (lessons, exams) = if quick { (1, 1) } else { (4, 6) };
        for day in 0..lessons {
            play(&truth, 1000 + day, &mut forecaster);
        }
        let mut score = Score {
            errors: Vec::new(),
            running: Vec::new(),
            naive: Vec::new(),
            inside: 0,
        };
        for day in 0..exams {
            let one = play(&truth, 77 + day, &mut forecaster);
            score.errors.extend(one.errors);
            score.naive.extend(one.naive);
            score.running.extend(one.running);
            score.inside += one.inside;
        }
        let count = score.errors.len();
        println!(
            "{:<22}{:>8.1}%{:>8.0}%{:>8.0}% |{:>8.1}%{:>8.0}% |{:>8.0}%{:>8.0}%",
            truth.name,
            Score::typical(&score.errors),
            Score::bad(&score.errors),
            100.0 * score.inside as f64 / count as f64,
            Score::typical(&score.running),
            Score::bad(&score.running),
            Score::typical(&score.naive),
            Score::bad(&score.naive),
        );
        all.errors.extend(score.errors);
        all.naive.extend(score.naive);
        all.running.extend(score.running);
        all.inside += score.inside;
    }
    let typical = Score::typical(&all.errors);
    let inside = all.inside as f64 / all.errors.len() as f64;
    println!(
        "all: {typical:.1}% typical, {:.0}% worst tenth, {:.0}% in range; naive {:.0}%",
        Score::bad(&all.errors),
        inside * 100.0,
        Score::typical(&all.naive)
    );
    assert!(typical < 12.0, "typically {typical:.1}% off");
    assert!(Score::typical(&all.running) * 1.5 < Score::typical(&all.naive));
    assert!(inside >= 0.6, "{inside:.2} in range");
    // Ranges that are always right are too wide to be useful. After the quick
    // run's single lesson they still have to be.
    assert!(quick || inside < 0.97, "{inside:.2} in range");
}
