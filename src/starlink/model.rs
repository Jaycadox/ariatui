//! What clients see of a Starlink.

use serde::{Deserialize, Serialize};

/// How things are, small enough to send whenever it changes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Starlink {
    /// This machine is behind a Starlink dish.
    pub present: bool,
    pub settings: StarlinkSettings,
    /// The dish answers. When it doesn't, the rest is the last known state.
    pub reachable: bool,
    pub state: LinkState,
    /// A sentence for people, such as "Online" or "Obstructed".
    pub summary: String,
    pub download_bps: u64,
    pub upload_bps: u64,
    pub latency_ms: Option<f64>,
    /// Lost pings over the last minute, from 0 to 1.
    pub loss: f64,
    pub power_watts: Option<f64>,
    /// The share of the sky's time that is blocked, from 0 to 1.
    pub obstructed: f64,
    pub obstructed_now: bool,
    /// How long the sky has been watched, in seconds.
    pub obstruction_seconds: u64,
    pub uptime_seconds: u64,
    pub model: String,
    pub hardware: String,
    pub software: String,
    pub update: Option<String>,
    pub alignment: Alignment,
    pub gps_satellites: u32,
    pub gps_valid: bool,
    pub ethernet_mbps: u32,
    pub alerts: Vec<Alert>,
    /// Why Starlink limits the speed, if it does.
    pub restricted: Option<String>,
    pub router: Option<Router>,
    pub outages: OutageSummary,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StarlinkSettings {
    pub enabled: bool,
    /// Empty for the usual addresses.
    pub dish: String,
    pub router: String,
    pub alerts: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    Online,
    /// Connected, but losing a lot.
    Degraded,
    Obstructed,
    Searching,
    Booting,
    Sleeping,
    Stowed,
    Overheated,
    /// Starlink doesn't provide service to this dish.
    Disabled,
    Offline,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alignment {
    /// Where it points, and where it would like to.
    pub azimuth: f64,
    pub elevation: f64,
    pub desired_azimuth: f64,
    pub desired_elevation: f64,
    pub tilt: f64,
    pub uncertainty: f64,
    /// Degrees between the two directions.
    pub off_by: f64,
    pub motorized: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alert {
    pub key: String,
    /// `critical`, `warning`, or `info`.
    pub severity: String,
    pub text: String,
    /// `dish` or `router`.
    pub source: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Router {
    pub model: String,
    pub hardware: String,
    pub software: String,
    pub uptime_seconds: u64,
    pub latency_ms: Option<f64>,
    pub devices: usize,
    pub mesh_nodes: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutageSummary {
    /// In the last 24 hours.
    pub count: usize,
    pub seconds: u64,
    pub longest_seconds: u64,
}

/// Samples over time, oldest first. A gap in the recording is `null`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub window: Window,
    /// When the first sample was, and seconds between samples.
    pub start: i64,
    pub step: u64,
    pub download_bps: Vec<Option<u64>>,
    pub upload_bps: Vec<Option<u64>>,
    /// The worst within each step, so spikes stay visible.
    pub latency_ms: Vec<Option<f32>>,
    pub loss: Vec<Option<f32>>,
    pub power_watts: Vec<Option<f32>>,
    pub totals: Totals,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Totals {
    pub downloaded: u64,
    pub uploaded: u64,
    pub average_latency_ms: Option<f32>,
    /// The share of pings that got through.
    pub success: Option<f32>,
    pub energy_wh: Option<f32>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
pub enum Window {
    #[default]
    #[serde(rename = "15m")]
    #[value(name = "15m")]
    Quarter,
    #[serde(rename = "3h")]
    #[value(name = "3h")]
    ThreeHours,
    #[serde(rename = "24h")]
    #[value(name = "24h")]
    Day,
    #[serde(rename = "7d")]
    #[value(name = "7d")]
    Week,
    #[serde(rename = "30d")]
    #[value(name = "30d")]
    Month,
}

impl Window {
    pub const ALL: [Self; 5] = [
        Self::Quarter,
        Self::ThreeHours,
        Self::Day,
        Self::Week,
        Self::Month,
    ];

    pub fn seconds(self) -> u64 {
        match self {
            Self::Quarter => 900,
            Self::ThreeHours => 10_800,
            Self::Day => 86_400,
            Self::Week => 604_800,
            Self::Month => 2_592_000,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Quarter => "15m",
            Self::ThreeHours => "3h",
            Self::Day => "24h",
            Self::Week => "7d",
            Self::Month => "30d",
        }
    }
}

/// Something that happened, newest first in lists.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    pub at: i64,
    pub seconds: Option<f64>,
    /// `critical`, `warning`, or `info`.
    pub severity: String,
    pub title: String,
    pub source: String,
    /// The connection was down.
    pub outage: bool,
    /// How many like it came right after another.
    pub count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Network {
    pub nodes: Vec<Node>,
    pub devices: Vec<Device>,
    pub radios: Vec<Radio>,
}

/// The router or a mesh node.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Node {
    pub id: String,
    pub name: String,
    pub hardware: String,
    pub software: String,
    pub main: bool,
    pub hops: u32,
    /// How it reaches the main router: `wired`, `2.4 GHz`, or `5 GHz`.
    pub link: String,
    pub signal_dbm: Option<f64>,
    pub devices: usize,
    pub online: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub ip: String,
    /// `wired`, `2.4 GHz`, or `5 GHz`.
    pub link: String,
    pub signal_dbm: Option<f64>,
    /// 0 to 4 bars.
    pub bars: Option<u8>,
    /// What passes now. The router doesn't measure wired devices.
    pub download_bps: Option<u64>,
    pub upload_bps: Option<u64>,
    /// Since it joined.
    pub downloaded: Option<u64>,
    pub uploaded: Option<u64>,
    /// The Wi-Fi link's own speed.
    pub rate_mbps: Option<u32>,
    pub connected_seconds: u64,
    pub node: String,
    pub idle: bool,
    pub this_machine: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Radio {
    pub band: String,
    pub celsius: Option<f64>,
}

/// The sky as the dish has seen it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SkyMap {
    pub size: u32,
    /// How far from straight up the edge is, in degrees.
    pub reach: f64,
    /// North is up. Otherwise up is where the dish points.
    pub north_up: bool,
    /// Row by row: `.` for not seen yet, `0` for blocked to `9` for clear.
    pub cells: String,
    pub seen: f64,
    pub blocked: f64,
}
