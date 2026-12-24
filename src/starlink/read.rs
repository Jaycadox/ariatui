//! Making sense of what the dish and router send.

use std::{
    collections::{BTreeMap, HashMap},
    time::Instant,
};

use super::{model::*, part, store::Minute, wire::Message};

/// Replies, by their field number in `SpaceX.API.Device.Response`.
const DISH_STATUS: u32 = 2004;
const DISH_HISTORY: u32 = 2006;
const SKY_MAP: u32 = 2008;
const ROUTER_STATUS: u32 = 3004;
const ROUTER_HISTORY: u32 = 3006;
const RADIO_STATS: u32 = 1035;

/// Outages are dated in GPS time, which starts in 1980 and has no leap seconds.
const GPS_TO_UNIX: i64 = 315_964_800 - 18;

/* ------------------------------------------------------------------------ */
/* The dish                                                                 */
/* ------------------------------------------------------------------------ */

/// Alerts, as `(field, key, severity, text)`.
const DISH_ALERTS: &[(u32, &str, &str, &str)] = &[
    (
        1,
        "motors_stuck",
        "critical",
        "The motors are stuck, so the dish can't aim",
    ),
    (
        2,
        "thermal_shutdown",
        "critical",
        "The dish shut down to cool off",
    ),
    (
        3,
        "thermal_throttle",
        "warning",
        "The dish is hot and slows down to cool",
    ),
    (
        4,
        "unexpected_location",
        "warning",
        "The dish isn't where Starlink expects it",
    ),
    (
        5,
        "mast_not_near_vertical",
        "warning",
        "The mast isn't upright",
    ),
    (
        6,
        "slow_ethernet",
        "warning",
        "The cable to the router is slow",
    ),
    (
        7,
        "roaming",
        "info",
        "The dish is away from its registered address",
    ),
    (
        8,
        "install_pending",
        "info",
        "An update is ready and waits for a restart",
    ),
    (
        9,
        "heating",
        "info",
        "The dish is warming itself to melt snow",
    ),
    (
        10,
        "power_supply_hot",
        "warning",
        "The power supply is hot and limits power",
    ),
    (11, "power_save", "info", "The dish is asleep to save power"),
    (
        16,
        "low_motor_current",
        "warning",
        "The motors get too little current",
    ),
    (
        17,
        "low_signal",
        "warning",
        "The signal is weaker than it should be",
    ),
    (
        18,
        "ethernet_100",
        "warning",
        "The cable to the router only manages 100 Mbps",
    ),
    (19, "map_reset", "info", "The obstruction map starts over"),
    (20, "dish_water", "critical", "There is water in the dish"),
    (
        21,
        "router_water",
        "critical",
        "There is water in the router",
    ),
    (
        22,
        "power_supply_port",
        "warning",
        "The power supply's router port is slow",
    ),
    (
        23,
        "no_ethernet",
        "critical",
        "There is no cable connection to the router",
    ),
];

const ROUTER_ALERTS: &[(u32, &str, &str, &str)] = &[
    (
        1,
        "router_hot",
        "warning",
        "The router is hot and slows down to cool",
    ),
    (
        2,
        "router_update",
        "info",
        "A router update is ready and waits for a restart",
    ),
    (4, "lan_10", "warning", "A wired device only gets 10 Mbps"),
    (5, "lan_100", "info", "A wired device only gets 100 Mbps"),
    (
        10,
        "wan_poor",
        "warning",
        "The cable between router and dish has problems",
    ),
    (
        11,
        "mesh_changing",
        "warning",
        "Mesh nodes keep changing how they connect",
    ),
    (
        12,
        "mesh_unreliable",
        "warning",
        "A mesh node has an unreliable connection",
    ),
    (
        14,
        "switch_error",
        "warning",
        "The router's Ethernet switch reports an error",
    ),
    (
        15,
        "dish_unreachable",
        "critical",
        "The router powers the dish but can't reach it",
    ),
    (
        16,
        "fuse_blown",
        "critical",
        "A fuse in the router has blown",
    ),
    (
        17,
        "overcurrent",
        "critical",
        "The router's power output is overloaded",
    ),
    (
        19,
        "overvoltage",
        "critical",
        "The router gets too much voltage",
    ),
    (
        20,
        "undervoltage",
        "critical",
        "The router gets too little voltage",
    ),
    (
        21,
        "cable_loss",
        "warning",
        "The cable to the dish loses data",
    ),
];

fn alerts(message: &Message<'_>, known: &[(u32, &str, &str, &str)], source: &str) -> Vec<Alert> {
    let set = message.flags();
    known
        .iter()
        .filter(|(field, ..)| set.contains(field))
        .map(|(_, key, severity, text)| Alert {
            key: (*key).into(),
            severity: (*severity).into(),
            text: (*text).into(),
            source: source.into(),
        })
        .collect()
}

pub fn dish_status(reply: &[u8]) -> Option<Starlink> {
    let status = part(reply, DISH_STATUS)?;
    let info = status.message(1);
    let sky = status.message(1004);
    let gps = status.message(1015);
    let aim = status.message(1027);
    let motorized = status.number(1023) == 1;
    let hardware = info.text(2);
    let angle = |field| aim.real(field).unwrap_or(0.0);
    let bps = |field| status.real(field).unwrap_or(0.0).max(0.0) as u64;
    let (azimuth, elevation) = (angle(4), angle(5));
    let (desired_azimuth, desired_elevation) = (angle(8), angle(9));

    let outage = status.has(1014).then(|| status.message(1014).number(1));
    let ready = status.message(1019);
    let (state, summary) = match (outage, status.number(1024)) {
        // Nothing is left out: 0 is "unknown", which also means no answer.
        (_, code) if code > 1 => (LinkState::Disabled, disabled(code).to_string()),
        (Some(cause), _) => {
            let (state, text) = outage_cause(cause);
            (state, text.to_string())
        }
        (None, _) if status.has(1019) && !ready.flag(6) => {
            (LinkState::Booting, "Starting up".into())
        }
        _ => (LinkState::Online, "Online".into()),
    };
    let mut alerts = alerts(&status.message(1005), DISH_ALERTS, "dish");
    if status.flag(1022) {
        alerts.push(Alert {
            key: "snr_low".into(),
            severity: "warning".into(),
            text: "The signal has been weak for a while".into(),
            source: "dish".into(),
        });
    }
    let restricted = [1044, 1045].map(|field| status.number(field));
    let update = status.message(1026);
    Some(Starlink {
        present: true,
        reachable: true,
        state,
        summary,
        download_bps: bps(1007),
        upload_bps: bps(1008),
        latency_ms: status.real(1009).filter(|ms| *ms > 0.0).map(tenth),
        obstructed: sky.real(1).unwrap_or(0.0).clamp(0.0, 1.0),
        obstructed_now: sky.flag(5),
        obstruction_seconds: sky.real(4).unwrap_or(0.0).max(0.0) as u64,
        uptime_seconds: status.message(2).number(1),
        model: dish_model(&hardware, motorized).into(),
        hardware,
        software: info.text(3),
        update: update_text(update.number(1), update.real(2)),
        alignment: Alignment {
            azimuth: tenth(azimuth),
            elevation: tenth(elevation),
            desired_azimuth: tenth(desired_azimuth),
            desired_elevation: tenth(desired_elevation),
            tilt: tenth(angle(3)),
            uncertainty: tenth(angle(7)),
            off_by: if desired_elevation > 0.0 {
                tenth(between(
                    azimuth,
                    elevation,
                    desired_azimuth,
                    desired_elevation,
                ))
            } else {
                0.0
            },
            motorized,
        },
        gps_satellites: gps.number(2) as u32,
        gps_valid: gps.flag(1),
        ethernet_mbps: status.number(1016) as u32,
        alerts,
        restricted: restricted
            .into_iter()
            .find_map(restriction)
            .map(str::to_string),
        ..Default::default()
    })
}

impl Starlink {
    /// Take the lost pings into account, once they are known.
    pub fn settle(&mut self) {
        if self.state == LinkState::Online && self.loss > 0.15 {
            self.state = LinkState::Degraded;
            self.summary = "Losing data".into();
        }
        if self.state == LinkState::Online && self.obstructed_now {
            self.state = LinkState::Degraded;
            self.summary = "Something is in the way".into();
        }
        let rank = |alert: &Alert| match alert.severity.as_str() {
            "critical" => 0,
            "warning" => 1,
            _ => 2,
        };
        self.alerts.sort_by_key(rank);
        self.loss = (self.loss * 1000.0).round() / 1000.0;
    }
}

fn tenth(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// Degrees between two directions in the sky.
fn between(azimuth: f64, elevation: f64, other_azimuth: f64, other_elevation: f64) -> f64 {
    let (a, b) = (elevation.to_radians(), other_elevation.to_radians());
    let turn = (azimuth - other_azimuth).to_radians().cos();
    let cosine = a.sin() * b.sin() + a.cos() * b.cos() * turn;
    cosine.clamp(-1.0, 1.0).acos().to_degrees()
}

fn outage_cause(cause: u64) -> (LinkState, &'static str) {
    match cause {
        1 => (LinkState::Booting, "Starting up"),
        2 => (LinkState::Stowed, "Stowed"),
        3 => (LinkState::Overheated, "Too hot, cooling off"),
        4 => (LinkState::Searching, "Waiting for the network"),
        5 | 13 => (LinkState::Searching, "Searching for satellites"),
        6 => (LinkState::Obstructed, "Obstructed"),
        7 => (LinkState::Offline, "No signal from satellites"),
        8 => (LinkState::Offline, "No answer from Starlink"),
        9 => (LinkState::Searching, "Turning"),
        10 => (LinkState::Searching, "Testing the cable"),
        11 => (LinkState::Sleeping, "Asleep on schedule"),
        14 => (LinkState::Offline, "The transmitter is turned off"),
        _ => (LinkState::Offline, "Offline"),
    }
}

fn disabled(code: u64) -> &'static str {
    match code {
        2 => "No active service plan",
        3 => "Too far from its registered address",
        4 => "Not allowed at sea",
        6 | 16 => "Starlink isn't available here",
        7 => "The data allowance is used up",
        8 => "No service in this area",
        10 => "Roaming isn't included in the plan",
        11 => "Starlink doesn't know where the dish is",
        12 => "The account is disabled",
        13 => "The dish needs an update first",
        14 => "Moving too fast for the plan",
        15 => "Not allowed in flight",
        _ => "Turned off by Starlink",
    }
}

fn restriction(reason: u64) -> Option<&'static str> {
    match reason {
        2 => Some("Starlink limits the speed under its plan"),
        3 => Some("A limit set in the Starlink account"),
        5 => Some("Slowed down: the data allowance is used up"),
        6 => Some("Slowed down under the plan"),
        _ => None,
    }
}

fn update_text(state: u64, progress: Option<f64>) -> Option<String> {
    let percent = progress.map_or(0.0, |progress| (progress * 100.0).clamp(0.0, 100.0));
    match state {
        2 => Some(format!("Downloading an update, {percent:.0}%")),
        3 | 5 => Some("Checking an update".into()),
        4 => Some(format!("Installing an update, {percent:.0}%")),
        6 => Some("An update waits for a restart".into()),
        8 => Some("The last update failed".into()),
        _ => None,
    }
}

fn dish_model(hardware: &str, motorized: bool) -> &'static str {
    let name = hardware.to_ascii_lowercase();
    let name = name.trim_start_matches("rev_");
    let is = |prefix: &str| name.starts_with(prefix);
    if name.contains("aviation") {
        "Aviation"
    } else if is("rev4_hp") {
        "Performance (Gen 3)"
    } else if is("hp") && motorized {
        "Performance (Gen 1)"
    } else if is("hp") {
        "Performance (Gen 2)"
    } else if is("rev1") || is("rev2") {
        "Standard Circular"
    } else if is("rev3") || is("dishy") {
        "Standard Actuated"
    } else if is("rev4") {
        "Standard"
    } else if is("rev5") {
        "Standard (V5)"
    } else if is("mini2") {
        "Mini 2"
    } else if is("mini") {
        "Mini"
    } else {
        "Starlink"
    }
}

/* ------------------------------------------------------------------------ */
/* The last fifteen minutes                                                 */
/* ------------------------------------------------------------------------ */

/// The dish's own record, second by second, oldest first.
#[derive(Debug, Default)]
pub struct Ring {
    /// When the last second was.
    end: i64,
    loss: Vec<f32>,
    latency: Vec<f32>,
    download: Vec<f32>,
    upload: Vec<f32>,
    watts: Vec<f32>,
}

impl Ring {
    pub fn read(reply: &[u8], now: i64) -> Option<Self> {
        let history = part(reply, DISH_HISTORY)?;
        let count = history.number(1) as usize;
        let ordered = |field: u32| {
            let ring = history.reals(field);
            let mut out = Vec::with_capacity(ring.len());
            if !ring.is_empty() {
                // `count` seconds were written so far, wrapping around.
                let filled = count.min(ring.len());
                let start = if count > ring.len() {
                    count % ring.len()
                } else {
                    0
                };
                out.extend((0..filled).map(|at| ring[(start + at) % ring.len()]));
            }
            let clean = |value: f32| {
                if value.is_finite() {
                    value.max(0.0)
                } else {
                    0.0
                }
            };
            out.into_iter().map(clean).collect::<Vec<_>>()
        };
        Some(Self {
            end: now,
            loss: ordered(1001),
            latency: ordered(1002),
            download: ordered(1003),
            upload: ordered(1004),
            watts: ordered(1010),
        })
    }

    /// The share of pings lost over the last seconds.
    pub fn loss(&self, seconds: usize) -> f64 {
        let last = &self.loss[self.loss.len().saturating_sub(seconds)..];
        if last.is_empty() {
            return 0.0;
        }
        last.iter().map(|loss| f64::from(*loss)).sum::<f64>() / last.len() as f64
    }

    pub fn power(&self) -> Option<f64> {
        let last = &self.watts[self.watts.len().saturating_sub(10)..];
        let sum = last.iter().map(|watts| f64::from(*watts)).sum::<f64>();
        (sum > 0.0).then(|| tenth(sum / last.len() as f64))
    }

    /// Whole minutes, for keeping.
    pub fn minutes(&self) -> Vec<Minute> {
        let count = self.download.len();
        let first = self.end - count as i64 + 1;
        let mut minutes: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for place in 0..count {
            let minute = (first + place as i64) / 60;
            minutes.entry(minute as u32).or_default().push(place);
        }
        minutes
            .into_iter()
            // The first and last are cut off, unless they happen to fit.
            .filter(|(_, places)| places.len() == 60)
            .map(|(at, places)| {
                let mean = |values: &[f32]| {
                    let values = places.iter().filter_map(|place| values.get(*place));
                    let (sum, count) = values.fold((0.0, 0), |(s, c), v| (s + v, c + 1));
                    if count > 0 { sum / count as f32 } else { 0.0 }
                };
                let answered = places
                    .iter()
                    .filter_map(|place| self.latency.get(*place).copied())
                    .filter(|ms| *ms > 0.0)
                    .collect::<Vec<_>>();
                Minute {
                    at,
                    download: mean(&self.download),
                    upload: mean(&self.upload),
                    latency: answered.iter().sum::<f32>() / answered.len().max(1) as f32,
                    worst: answered.iter().copied().fold(0.0, f32::max),
                    loss: mean(&self.loss),
                    watts: mean(&self.watts),
                }
            })
            .collect()
    }

    /// The fifteen minutes in steps of three seconds.
    pub fn history(&self) -> History {
        const STEP: usize = 3;
        let count = self.download.len();
        let first = self.end - count as i64 + 1;
        let mean = |values: &[f32]| {
            let chunks = values.chunks(STEP);
            let means = chunks.map(|chunk| chunk.iter().sum::<f32>() / chunk.len() as f32);
            means.collect::<Vec<_>>()
        };
        let whole = |values: &[f32]| {
            let values = mean(values).into_iter();
            values.map(|value| Some(value.round() as u64)).collect()
        };
        let round = |value: f32| (value * 100.0).round() / 100.0;
        let short = |values: &[f32]| {
            let values = mean(values).into_iter();
            values.map(|value| Some(round(value))).collect()
        };
        let answered = self.latency.iter().filter(|ms| **ms > 0.0);
        let answers = answered.clone().count();
        let bytes = |values: &[f32]| {
            let bits = values.iter().map(|bps| f64::from(*bps)).sum::<f64>();
            (bits / 8.0) as u64
        };
        let energy = self.watts.iter().sum::<f32>() / 3600.0;
        History {
            window: Window::Quarter,
            start: first,
            step: STEP as u64,
            download_bps: whole(&self.download),
            upload_bps: whole(&self.upload),
            latency_ms: self
                .latency
                .chunks(STEP)
                .map(|chunk| chunk.iter().copied().fold(0.0, f32::max))
                .map(|worst| (worst > 0.0).then(|| round(worst)))
                .collect(),
            loss: short(&self.loss),
            power_watts: short(&self.watts),
            totals: Totals {
                downloaded: bytes(&self.download),
                uploaded: bytes(&self.upload),
                average_latency_ms: (answers > 0)
                    .then(|| round(answered.sum::<f32>() / answers as f32)),
                success: (count > 0).then(|| (1.0 - self.loss(count)) as f32),
                energy_wh: (energy > 0.0).then_some(energy),
            },
        }
    }
}

/* ------------------------------------------------------------------------ */
/* Events                                                                   */
/* ------------------------------------------------------------------------ */

/// `(title, is an outage)` of an event's reason.
fn reason(code: u64) -> Option<(&'static str, bool)> {
    Some(match code {
        1 => ("Offline", true),
        2 => ("The dish started up", true),
        3 => ("The dish was stowed", true),
        4 => ("The dish was too hot", true),
        5 => ("Waiting for the network", true),
        6 => ("No satellites in view", true),
        7 => ("Something was in the way", true),
        8 => ("No signal from satellites", true),
        9 => ("No answer from Starlink", true),
        10 => ("Asleep on schedule", true),
        11 => ("Moving where the plan doesn't allow it", true),
        19 => ("Searching for satellites", true),
        50 => ("The transmitter was turned off", true),
        12 => ("Lost a lot of data", false),
        13 => ("The router was reset to factory settings", false),
        14 => ("The router restarted", false),
        15 => ("The router lost power", false),
        16 => ("The router's settings changed", false),
        17 => ("The router was updated", false),
        18 => ("The router was hot and slowed down", false),
        20 => ("The router restarted for new settings", false),
        21 => ("Your public address changed", false),
        22 => ("Rain or snow weakened the signal", false),
        23 => ("No cable connection to the dish", false),
        24 => ("The cable to the dish was slow", false),
        25 => ("The cable to the dish only managed 100 Mbps", false),
        26 | 27 => ("The router lost touch with Starlink", false),
        28 => ("A wired device lost a lot of data", false),
        29 => ("The cable to the dish lost data", false),
        30 | 31 => ("The router ran out of addresses", false),
        32 | 33 => ("The router's name service didn't start", false),
        36 | 37 => ("Too many wireless devices", false),
        38 | 45 => ("Mesh nodes changed how they connect", false),
        39 => ("Too many connections at once", false),
        40 => ("The router lost touch with the dish", false),
        41 => ("The dish is plugged into a LAN port", false),
        42 => ("{} keeps reconnecting", false),
        43 => ("{} changed Wi-Fi band", false),
        44 => ("{} moved to another node", false),
        46 => ("A mesh node has a slow connection", false),
        47 => ("Many other Wi-Fi networks nearby", false),
        48 => ("{} opened very many connections", false),
        49 => ("A wired device is slow", false),
        51 => ("A mesh node keeps losing its connection", false),
        52 => ("You reported a problem", false),
        53 => ("The cable to the dish was unplugged", false),
        _ => return None,
    })
}

/// The event log and, from the dish, its list of outages.
pub fn events(reply: &[u8], source: &str, names: &HashMap<u64, String>) -> Option<Vec<Event>> {
    let dish = source == "dish";
    let history = part(reply, if dish { DISH_HISTORY } else { ROUTER_HISTORY })?;
    let log = history.message(if dish { 1011 } else { 1010 });
    let mut events = log
        .messages(1)
        .iter()
        .filter_map(|event| {
            let (title, outage) = reason(event.number(2))?;
            // Whom it is about, in one of the messages after the common part.
            let client = (5..=11)
                .find(|field| event.has(*field))
                .map(|field| event.message(field).number(1));
            let name = client.and_then(|id| names.get(&id)).map(String::as_str);
            let seconds = event.number(4) as f64 / 1e9;
            Some(Event {
                at: (event.number(3) / 1_000_000_000) as i64,
                seconds: (seconds > 0.0).then(|| tenth(seconds)),
                severity: match event.number(1) {
                    1 if outage && seconds >= 10.0 => "critical",
                    1 | 2 => "warning",
                    _ => "info",
                }
                .into(),
                title: title.replace("{}", name.unwrap_or("A device")),
                source: source.into(),
                outage,
                count: 1,
            })
        })
        .collect::<Vec<_>>();
    if dish {
        // Short outages don't make it into the log.
        for outage in history.messages(1009) {
            let at = outage.number(2) as i64 / 1_000_000_000 + GPS_TO_UNIX;
            let seconds = outage.number(3) as f64 / 1e9;
            let logged = |event: &Event| event.outage && (event.at - at).abs() <= 2;
            if at > 0 && !events.iter().any(logged) {
                events.push(Event {
                    at,
                    seconds: Some(tenth(seconds)),
                    severity: if seconds >= 10.0 {
                        "critical"
                    } else {
                        "warning"
                    }
                    .into(),
                    title: outage_cause(outage.number(1)).1.into(),
                    source: source.into(),
                    outage: true,
                    count: 1,
                });
            }
        }
    }
    events.sort_by_key(|event| std::cmp::Reverse(event.at));
    Some(events)
}

/// Join events that repeat within hours, such as a phone that walks about and
/// changes nodes all the time.
pub fn fold(events: Vec<Event>) -> Vec<Event> {
    let mut out: Vec<Event> = Vec::new();
    for event in events {
        let alike = out.iter_mut().rev().find(|known| {
            !event.outage && known.title == event.title && known.at - event.at < 6 * 3600
        });
        match alike {
            Some(known) => known.count += 1,
            None => out.push(event),
        }
    }
    out
}

pub fn outage_summary(events: &[Event], since: i64) -> OutageSummary {
    let recent = events
        .iter()
        .filter(|event| event.outage && event.at >= since);
    let lengths = recent
        .map(|event| event.seconds.unwrap_or(0.0))
        .collect::<Vec<_>>();
    OutageSummary {
        count: lengths.len(),
        seconds: lengths.iter().sum::<f64>().round() as u64,
        longest_seconds: lengths.iter().copied().fold(0.0, f64::max).round() as u64,
    }
}

/// Outages per second and their average length, over the days the log covers.
pub fn outage_rate(events: &[Event]) -> Option<(f64, f64)> {
    let outages = events.iter().filter(|event| event.outage);
    let lengths = outages
        .map(|event| event.seconds.unwrap_or(1.0))
        .collect::<Vec<_>>();
    let span = events.first()?.at - events.last()?.at;
    // A day's worth, or there is nothing to conclude.
    if span < 86_400 || lengths.is_empty() {
        return None;
    }
    // One long outage last week says nothing about tonight.
    let mean = lengths.iter().map(|s| s.min(300.0)).sum::<f64>() / lengths.len() as f64;
    Some((lengths.len() as f64 / span as f64, mean.max(0.5)))
}

/* ------------------------------------------------------------------------ */
/* The router                                                               */
/* ------------------------------------------------------------------------ */

fn router_model(info: &Message<'_>) -> &'static str {
    match info.number(16) {
        1010 => "Router (Gen 1)",
        1020..=1022 => "Router (Gen 2)",
        1030..=1032 => "Router (Gen 3)",
        1040 | 1041 => "Router Mini",
        1050 => "Router (Gen 4)",
        _ => "Starlink router",
    }
}

fn node_model(hardware: &str) -> &'static str {
    match hardware {
        "v1" => "Router (Gen 1)",
        "v2" => "Router (Gen 2)",
        "v3" | "v4" => "Router (Gen 3)",
        "v5" | "v6" => "Router Mini",
        "v7" => "Router (Gen 4)",
        _ => "Mesh node",
    }
}

fn is_device(client: &Message<'_>) -> bool {
    client.number(14) <= 1
}

pub fn router_status(reply: &[u8]) -> Option<(Router, Vec<Alert>)> {
    let status = part(reply, ROUTER_STATUS)?;
    let info = status.message(3);
    let clients = status.messages(3000);
    let router = Router {
        model: router_model(&info).into(),
        hardware: info.text(2),
        software: info.text(3),
        uptime_seconds: status.message(4).number(1),
        latency_ms: status.real(1015).filter(|ms| *ms > 0.0).map(tenth),
        devices: clients.iter().filter(|client| is_device(client)).count(),
        mesh_nodes: clients
            .iter()
            .filter(|client| client.number(14) == 2)
            .count(),
    };
    Some((
        router,
        alerts(&status.message(1010), ROUTER_ALERTS, "router"),
    ))
}

fn client_name(client: &Message<'_>) -> String {
    // Its given name, then what it calls itself.
    let names = [client.text(31), client.text(1)];
    let name = names.into_iter().find(|name| !name.trim().is_empty());
    name.unwrap_or_else(|| {
        let ip = client.text(3);
        match ip.rsplit('.').next() {
            Some(last) if !last.is_empty() => format!("Unnamed device .{last}"),
            _ => "Unnamed device".into(),
        }
    })
}

pub fn client_names(reply: &[u8]) -> HashMap<u64, String> {
    let status = part(reply, ROUTER_STATUS).unwrap_or_default();
    let clients = status.messages(3000);
    clients
        .iter()
        .map(|client| (client.number(43), client_name(client)))
        .collect()
}

fn link(client: &Message<'_>) -> &'static str {
    match client.number(9) {
        1 => "wired",
        2 => "2.4 GHz",
        3 | 4 => "5 GHz",
        _ => "",
    }
}

/// When, bytes down and up, and the speeds worked out then.
type Counted = (Instant, u64, u64, Option<(u64, u64)>);

/// Byte counters from the last look, to work out current speeds.
#[derive(Debug, Default)]
pub struct Rates {
    seen: HashMap<u64, Counted>,
}

impl Rates {
    /// Bits per second down and up since the last look.
    fn update(&mut self, id: u64, down: u64, up: u64) -> Option<(u64, u64)> {
        let now = Instant::now();
        let before = self.seen.get(&id).copied();
        let rate = before.and_then(|(at, old_down, old_up, rate)| {
            let seconds = now.duration_since(at).as_secs_f64();
            // Counters start over when a device joins again.
            if down < old_down || up < old_up || seconds > 60.0 {
                return None;
            }
            if seconds < 0.9 {
                return rate;
            }
            let bps = |bytes: u64| (bytes as f64 * 8.0 / seconds) as u64;
            Some((bps(down - old_down), bps(up - old_up)))
        });
        // Two pages looking at once mustn't shrink the interval to nothing.
        if before.is_none_or(|(at, ..)| now.duration_since(at).as_secs_f64() >= 0.9) {
            self.seen.insert(id, (now, down, up, rate));
        }
        rate
    }
}

pub fn network(reply: &[u8], rates: &mut Rates) -> Network {
    let Some(status) = part(reply, ROUTER_STATUS) else {
        return Network::default();
    };
    let info = status.message(3);
    let clients = status.messages(3000);
    let own = own_addresses();
    let config = status.message(2000);
    let mesh_names = config
        .messages(33)
        .iter()
        .map(|entry| (entry.text(1), entry.message(2).text(1)))
        .collect::<HashMap<_, _>>();

    let mut nodes = Vec::new();
    // Which node an address belongs to; addresses are masked, but per vendor
    // block, and nodes differ in those.
    let mut by_mac = HashMap::new();
    for client in clients.iter().filter(|client| !is_device(client)) {
        let main = client.number(14) == 3;
        let id = client.text(15);
        let given = mesh_names.get(&id).filter(|name| !name.is_empty());
        let hardware = if main { info.text(2) } else { client.text(37) };
        let model = if main {
            router_model(&info)
        } else {
            node_model(&hardware)
        };
        let name = given.cloned().unwrap_or_else(|| {
            if main {
                "Main router".into()
            } else {
                model.into()
            }
        });
        let twins = nodes
            .iter()
            .filter(|node: &&Node| node.name.starts_with(&name))
            .count();
        let name = if twins > 0 {
            format!("{name} {}", twins + 1)
        } else {
            name
        };
        by_mac.insert(client.text(2), name.clone());
        nodes.push(Node {
            id,
            name,
            software: if main { info.text(3) } else { client.text(38) },
            hardware: model.into(),
            main,
            hops: client.number(32) as u32,
            link: if main {
                String::new()
            } else {
                link(client).into()
            },
            signal_dbm: client.real(4).filter(|dbm| *dbm < 0.0),
            devices: 0,
            online: true,
        });
    }
    // Nodes that were set up but aren't here now.
    for (id, name) in &mesh_names {
        if !id.is_empty() && !nodes.iter().any(|node| node.id == *id) && *id != info.text(1) {
            nodes.push(Node {
                id: id.clone(),
                name: if name.is_empty() {
                    "Mesh node".into()
                } else {
                    name.clone()
                },
                online: false,
                ..Default::default()
            });
        }
    }
    let main = nodes
        .iter()
        .find(|node| node.main)
        .map(|node| node.name.clone());
    let main = main.unwrap_or_else(|| "Main router".into());
    let repeaters = nodes.iter().filter(|n| !n.main && n.online);
    let repeaters = repeaters.map(|n| n.name.clone()).collect::<Vec<_>>();

    let mut devices = clients
        .iter()
        .filter(|client| is_device(client))
        .map(|client| {
            let id = client.number(43);
            let wireless = client.number(9) >= 2;
            let (rx, tx) = (client.message(5), client.message(6));
            let signal = client.real(4).filter(|dbm| wireless && *dbm < 0.0);
            // The router's "received" is what the device downloads.
            let counted = client.flag(60) || client.flag(61);
            let bytes = counted.then(|| (rx.number(1), tx.number(1)));
            let measured = bytes.and_then(|(down, up)| rates.update(id, down, up));
            let averages = counted.then(|| {
                let bps = |mbps: Option<f64>| (mbps.unwrap_or(0.0).max(0.0) * 1e6) as u64;
                (bps(rx.real(18)), bps(tx.real(13)))
            });
            let speeds = measured.or(averages);
            let ip = client.text(3);
            let hops = client.number(32);
            let node = by_mac.get(&client.text(13)).cloned().unwrap_or_else(|| {
                // One hop is the main router; with a single repeater two hops
                // can only be that one.
                match (hops, repeaters.as_slice()) {
                    (0 | 1, _) | (_, []) => main.clone(),
                    (_, [only]) => only.clone(),
                    _ => "A mesh node".into(),
                }
            });
            Device {
                id: id.to_string(),
                name: client_name(client),
                this_machine: own.contains(&ip),
                ip,
                link: link(client).into(),
                bars: signal.map(bars),
                signal_dbm: signal,
                download_bps: speeds.map(|speeds| speeds.0),
                upload_bps: speeds.map(|speeds| speeds.1),
                downloaded: bytes.map(|bytes| bytes.0),
                uploaded: bytes.map(|bytes| bytes.1),
                rate_mbps: wireless
                    .then(|| rx.number(8) as u32)
                    .filter(|mbps| *mbps > 0),
                connected_seconds: client.number(7),
                node,
                idle: client.number(45) > 300,
            }
        })
        .collect::<Vec<_>>();
    let busy = |device: &Device| device.download_bps.unwrap_or(0) + device.upload_bps.unwrap_or(0);
    devices.sort_by(|a, b| {
        busy(b)
            .cmp(&busy(a))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    for node in &mut nodes {
        node.devices = devices
            .iter()
            .filter(|device| device.node == node.name)
            .count();
    }
    nodes.sort_by_key(|node| (!node.online, !node.main, node.hops));
    Network {
        nodes,
        devices,
        radios: Vec::new(),
    }
}

fn bars(dbm: f64) -> u8 {
    match dbm {
        d if d >= -55.0 => 4,
        d if d >= -65.0 => 3,
        d if d >= -75.0 => 2,
        d if d >= -85.0 => 1,
        _ => 0,
    }
}

fn own_addresses() -> Vec<String> {
    crate::web::pairing::lan_address()
        .map(|lan| lan.ip)
        .into_iter()
        .collect()
}

pub fn radios(reply: &[u8]) -> Vec<Radio> {
    let stats = part(reply, RADIO_STATS).unwrap_or_default();
    stats
        .messages(1)
        .iter()
        .map(|radio| Radio {
            band: match radio.number(1) {
                2 => "2.4 GHz",
                5 => "5 GHz",
                6 => "5 GHz, upper",
                _ => "Radio",
            }
            .into(),
            celsius: radio.message(4).real(3).filter(|celsius| *celsius > 0.0),
        })
        .collect()
}

/* ------------------------------------------------------------------------ */
/* The sky                                                                  */
/* ------------------------------------------------------------------------ */

/// `mini` settles which way is up on firmware that doesn't say.
pub fn sky(reply: &[u8], mini: bool) -> Option<SkyMap> {
    let map = part(reply, SKY_MAP)?;
    let size = map.number(1) as usize;
    let mut snr = map.reals(3);
    if size == 0 || size != map.number(2) as usize || snr.len() != size * size {
        return None;
    }
    let north_up = match map.number(6) {
        1 => true,
        2 => false,
        _ => !mini,
    };
    if !north_up {
        // These maps have the dish's own direction at the bottom.
        snr = snr.chunks(size).rev().flatten().copied().collect();
    }
    let mut inside = 0usize;
    let (mut seen, mut blocked) = (0usize, 0usize);
    let middle = (size as f64 - 1.0) / 2.0;
    let cells = snr
        .iter()
        .enumerate()
        .map(|(at, value)| {
            let (row, column) = ((at / size) as f64, (at % size) as f64);
            if (row - middle).hypot(column - middle) <= middle {
                inside += 1;
            }
            if !value.is_finite() || *value < 0.0 {
                return '.';
            }
            seen += 1;
            blocked += usize::from(*value < 0.5);
            let level = (value * 9.0).round().clamp(0.0, 9.0) as u32;
            char::from_digit(level, 10).unwrap_or('9')
        })
        .collect();
    let share = |count: usize, of: usize| count as f64 / of.max(1) as f64;
    Some(SkyMap {
        size: size as u32,
        reach: map.real(5).filter(|reach| *reach > 0.0).unwrap_or(80.0),
        north_up,
        cells,
        seen: share(seen, inside).min(1.0),
        blocked: share(blocked, seen),
    })
}

#[cfg(test)]
mod tests {
    use super::{super::wire::tests::Build, *};

    fn reply(field: u32, message: Build) -> Vec<u8> {
        Build::default().message(field, message).0
    }

    #[test]
    fn a_healthy_dish_is_online() {
        let status = Build::default()
            .message(1, Build::default().bytes(2, b"rev4_x"))
            .message(2, Build::default().number(1, 900))
            .real(1007, 5e7)
            .real(1009, 28.66)
            .message(1005, Build::default().number(18, 1).number(20, 1))
            .message(1019, Build::default().number(6, 1))
            .number(1024, 1)
            .number(1044, 6);
        let mut read = dish_status(&reply(DISH_STATUS, status)).unwrap();
        read.settle();
        assert_eq!(read.state, LinkState::Online);
        assert_eq!(
            (read.model.as_str(), read.download_bps),
            ("Standard", 50_000_000)
        );
        assert_eq!(read.latency_ms, Some(28.7));
        let keys = read.alerts.iter().map(|alert| alert.key.as_str());
        assert_eq!(keys.collect::<Vec<_>>(), ["dish_water", "ethernet_100"]);
        assert!(read.restricted.is_some());
        assert!(dish_status(b"nonsense").is_none());
    }

    #[test]
    fn outages_and_account_trouble_are_told_apart() {
        let state = |status: Build| dish_status(&reply(DISH_STATUS, status)).unwrap().state;
        let outage = |cause| Build::default().message(1014, Build::default().number(1, cause));
        assert_eq!(state(outage(6)), LinkState::Obstructed);
        assert_eq!(state(outage(5)), LinkState::Searching);
        assert_eq!(state(outage(8).number(1024, 2)), LinkState::Disabled);
        let booting = Build::default().message(1019, Build::default().number(2, 1));
        assert_eq!(state(booting), LinkState::Booting);
    }

    #[test]
    fn the_ring_is_put_in_order() {
        // Seven seconds were written into five places.
        let history = Build::default()
            .number(1, 7)
            .reals(1001, &[0.0, 1.0, 0.0, 0.0, 0.0])
            .reals(1002, &[30.0, f32::NAN, 10.0, 20.0, 25.0])
            .reals(1003, &[6.0, 7.0, 3.0, 4.0, 5.0]);
        let ring = Ring::read(&reply(DISH_HISTORY, history), 1000).unwrap();
        assert_eq!(ring.download, [3.0, 4.0, 5.0, 6.0, 7.0]);
        assert_eq!(ring.latency, [10.0, 20.0, 25.0, 30.0, 0.0]);
        assert_eq!(ring.loss(1), 1.0);
        let young = Build::default().number(1, 2).reals(1003, &[1.0, 2.0, 0.0]);
        let ring = Ring::read(&reply(DISH_HISTORY, young), 1000).unwrap();
        assert_eq!(ring.download, [1.0, 2.0]);
    }

    #[test]
    fn only_whole_minutes_are_kept() {
        let ring = Ring {
            end: 60 * 100 + 30,
            download: vec![1.0; 153],
            latency: vec![20.0; 153],
            ..Default::default()
        };
        let minutes = ring.minutes();
        assert_eq!(minutes.iter().map(|m| m.at).collect::<Vec<_>>(), [98, 99]);
        assert_eq!(ring.history().download_bps.len(), 51);
    }

    #[test]
    fn events_get_names_and_dates() {
        let event = |reason: u64, seconds: u64| {
            Build::default()
                .number(1, 1)
                .number(2, reason)
                .number(3, 1_798_000_000_000_000_000)
                .number(4, seconds * 1_000_000_000)
        };
        let gps = (1_798_000_100 - GPS_TO_UNIX) as u64 * 1_000_000_000;
        let outage = Build::default()
            .number(1, 8)
            .number(2, gps)
            .number(3, 700_000_000);
        let log = Build::default().message(1, event(7, 40));
        let history = Build::default().message(1009, outage).message(1011, log);
        let dish = events(&reply(DISH_HISTORY, history), "dish", &HashMap::new()).unwrap();
        assert_eq!(dish[0].at, 1_798_000_100);
        assert_eq!(dish[0].seconds, Some(0.7));
        assert_eq!(
            (dish[1].severity.as_str(), dish[1].outage),
            ("critical", true)
        );
        assert_eq!(outage_summary(&dish, 0).count, 2);

        let moved = event(44, 0).message(7, Build::default().number(1, 5));
        let log = Build::default().message(1, moved.clone()).message(1, moved);
        let history = Build::default().message(1010, log);
        let names = HashMap::from([(5, "Phone".to_string())]);
        let router = events(&reply(ROUTER_HISTORY, history), "router", &names).unwrap();
        let folded = fold(router);
        assert_eq!(folded.len(), 1);
        assert_eq!(
            (folded[0].title.as_str(), folded[0].count),
            ("Phone moved to another node", 2)
        );
    }

    #[test]
    fn devices_belong_to_nodes() {
        let client = |role: u64, name: &str, mac: &str| {
            Build::default()
                .number(14, role)
                .bytes(1, name.as_bytes())
                .bytes(2, mac.as_bytes())
        };
        let phone = client(1, "phone", "p")
            .number(9, 3)
            .number(32, 2)
            .number(43, 9)
            .bytes(13, b"node")
            .real(4, -60.0)
            .number(60, 1)
            .message(5, Build::default().number(1, 1000).real(18, 8.0));
        let status = Build::default()
            .message(3000, client(3, "", "main"))
            .message(
                3000,
                client(2, "", "node")
                    .bytes(15, b"R2")
                    .bytes(37, b"v5")
                    .number(9, 1),
            )
            .message(3000, phone)
            .message(3000, client(1, "", "x").number(9, 1).bytes(3, b"10.0.0.7"));
        let network = network(&reply(ROUTER_STATUS, status), &mut Rates::default());
        assert_eq!(network.nodes.len(), 2);
        assert_eq!(
            (network.nodes[1].name.as_str(), network.nodes[1].devices),
            ("Router Mini", 1)
        );
        let phone = &network.devices[0];
        assert_eq!((phone.node.as_str(), phone.bars), ("Router Mini", Some(3)));
        assert_eq!(phone.download_bps, Some(8_000_000));
        assert_eq!(network.devices[1].name, "Unnamed device .7");
        assert_eq!(network.devices[1].download_bps, None);
    }

    #[test]
    fn the_sky_is_coded_cell_by_cell() {
        let map = Build::default()
            .number(1, 2)
            .number(2, 2)
            .reals(3, &[-1.0, 1.0, 0.0, 0.5])
            .number(6, 1);
        let flipped = sky(&reply(SKY_MAP, map.clone().number(6, 2)), false).unwrap();
        assert_eq!((flipped.cells.as_str(), flipped.north_up), ("05.9", false));
        let sky = sky(&reply(SKY_MAP, map), false).unwrap();
        assert_eq!(sky.cells, ".905");
        assert!((sky.blocked - 1.0 / 3.0).abs() < 1e-9);
    }
}
