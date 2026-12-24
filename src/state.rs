//! `state.toml`: the settings people change at runtime.
//!
//! The file format predates this module and must keep loading: limits are
//! stored as strings like `"256K"` or `"unlimited"`, and fields that no longer
//! exist (the old PIN-pairing web settings) are ignored.

use std::{fmt, path::Path};

use color_eyre::eyre::{Context, Result, bail};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    api::{ApiError, ScheduleSource, SettingsPatch, SharedSchedule},
    persist,
    qbt::model::TorrentsTo,
    routing::{self, RoutingRule},
    starlink, units, web,
    webhook::{self, PingMode},
};

pub const MIN_QUEUE_SLOTS: u8 = 1;
pub const MAX_QUEUE_SLOTS: u8 = 16;
pub const DEFAULT_QUEUE_SLOTS: u8 = 3;
pub const MAX_QUEUE_BATCH: u32 = 9_999;
pub const DEFAULT_WEB_PORT: u16 = 39123;

/* ------------------------------------------------------------------------ */
/* Speed limits                                                             */
/* ------------------------------------------------------------------------ */

/// A bandwidth cap in bytes per second; `None` is unlimited.
///
/// Serialized as the canonical text form (`"256K"`, `"unlimited"`), and
/// parsed from text, a plain byte count, or `null` (unlimited).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Limit(Option<u64>);

impl Limit {
    pub const UNLIMITED: Self = Self(None);

    #[cfg(test)]
    pub fn bytes(bps: u64) -> Self {
        Self(Some(bps))
    }

    pub fn from_bps(bps: Option<u64>) -> Self {
        Self(bps)
    }

    pub fn bps(self) -> Option<u64> {
        self.0
    }

    pub fn parse(input: &str) -> Result<Self> {
        units::parse_limit(input).map(Self)
    }
}

impl fmt::Display for Limit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&units::format_limit(self.0))
    }
}

impl Serialize for Limit {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Limit {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct LimitVisitor;

        impl<'de> de::Visitor<'de> for LimitVisitor {
            type Value = Limit;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a speed like \"256K\", a byte count, \"unlimited\", or null")
            }

            fn visit_str<E: de::Error>(self, value: &str) -> Result<Limit, E> {
                Limit::parse(value).map_err(|error| E::custom(format!("{error}")))
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Limit, E> {
                Ok(Limit(Some(value)))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Limit, E> {
                u64::try_from(value)
                    .map(|value| Limit(Some(value)))
                    .map_err(|_| E::custom("speed limit cannot be negative"))
            }

            fn visit_f64<E: de::Error>(self, value: f64) -> Result<Limit, E> {
                if value.is_finite() && value >= 0.0 {
                    Ok(Limit(Some(value.round() as u64)))
                } else {
                    Err(E::custom("speed limit must be a positive number"))
                }
            }

            fn visit_unit<E: de::Error>(self) -> Result<Limit, E> {
                Ok(Limit::UNLIMITED)
            }

            fn visit_none<E: de::Error>(self) -> Result<Limit, E> {
                Ok(Limit::UNLIMITED)
            }

            fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Limit, D::Error> {
                Limit::deserialize(d)
            }
        }

        deserializer.deserialize_any(LimitVisitor)
    }
}

/// Hourly limits for one day.
pub type DayPlan = [Limit; 24];

/// Hourly limits as bytes per second, the form the snapshot and ETA use.
pub fn day_bps(day: &DayPlan) -> Vec<Option<u64>> {
    day.iter().map(|limit| limit.bps()).collect()
}

fn day_from(limits: &[Limit]) -> Result<DayPlan> {
    limits
        .try_into()
        .map_err(|_| ApiError::invalid("a schedule day needs exactly 24 hourly limits").into())
}

/* ------------------------------------------------------------------------ */
/* Enums                                                                    */
/* ------------------------------------------------------------------------ */

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SpeedMode {
    #[default]
    Manual,
    Scheduled,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CancelBehavior {
    #[default]
    Ask,
    KeepPartials,
    DeletePartials,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum TorrentStreamingMode {
    #[default]
    Off,
    StartFirst,
    StartAndEndFirst,
}

/* ------------------------------------------------------------------------ */
/* Settings                                                                 */
/* ------------------------------------------------------------------------ */

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub mode: SpeedMode,
    pub manual_limit: Limit,
    pub usual_internet_speed: Limit,
    pub remembered_cancel_behavior: CancelBehavior,
    /// The every-day plan.
    pub schedule: DayPlan,
    /// When true, `weekly_schedule` (Monday first) replaces `schedule`.
    pub schedule_per_day: bool,
    /// Empty until first configured, then seven days.
    pub weekly_schedule: Vec<DayPlan>,
    pub queue_slots: u8,
    pub default_download_dir: String,
    /// Regex rules, first match wins; the default folder catches the rest.
    pub download_rules: Vec<RoutingRule>,
    pub discord_webhook_url: String,
    pub webhook_ping_mode: PingMode,
    pub webhook_ping_id: String,
    pub web_ui_enabled: bool,
    pub web_ui_bind_address: String,
    pub web_ui_port: u16,
    pub web_ui_allow_tailnet: bool,
    pub web_ui_trusted_networks: Vec<String>,
    pub web_ui_allowed_hosts: Vec<String>,
    pub torrent_streaming_mode: TorrentStreamingMode,
    pub torrent_head_size_mib: u32,
    pub torrent_tail_size_mib: u32,
    /// Look for qBittorrent and work with it.
    pub qbittorrent_enabled: bool,
    pub qbittorrent_torrents_to: TorrentsTo,
    /// Let the limit and schedule cover qBittorrent too.
    pub qbittorrent_sync_speed: bool,
    /// Look for a Starlink dish and follow it.
    pub starlink_enabled: bool,
    /// Where the dish and router are; empty for the usual addresses.
    pub starlink_dish: String,
    pub starlink_router: String,
    /// Send alerts about outages.
    pub starlink_alerts: bool,
    /// The machine whose schedule this one follows.
    pub schedule_source: Option<ScheduleSource>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mode: SpeedMode::Manual,
            manual_limit: Limit::UNLIMITED,
            usual_internet_speed: Limit::UNLIMITED,
            remembered_cancel_behavior: CancelBehavior::Ask,
            schedule: [Limit::UNLIMITED; 24],
            schedule_per_day: false,
            weekly_schedule: Vec::new(),
            queue_slots: DEFAULT_QUEUE_SLOTS,
            default_download_dir: "~/Downloads".into(),
            download_rules: Vec::new(),
            discord_webhook_url: String::new(),
            webhook_ping_mode: PingMode::None,
            webhook_ping_id: String::new(),
            web_ui_enabled: false,
            web_ui_bind_address: "0.0.0.0".into(),
            web_ui_port: DEFAULT_WEB_PORT,
            web_ui_allow_tailnet: true,
            web_ui_trusted_networks: Vec::new(),
            web_ui_allowed_hosts: Vec::new(),
            torrent_streaming_mode: TorrentStreamingMode::Off,
            torrent_head_size_mib: 32,
            torrent_tail_size_mib: 4,
            schedule_source: None,
            starlink_enabled: true,
            starlink_dish: String::new(),
            starlink_router: String::new(),
            starlink_alerts: false,
            qbittorrent_enabled: true,
            qbittorrent_torrents_to: TorrentsTo::Automatic,
            qbittorrent_sync_speed: true,
        }
    }
}

impl Settings {
    pub fn load_or_create(path: &Path) -> Result<Self> {
        if !path.exists() {
            let settings = Self::default();
            settings.save(path)?;
            return Ok(settings);
        }
        let contents = std::fs::read_to_string(path)
            .wrap_err_with(|| format!("failed to read {}", path.display()))?;
        let mut settings: Self = toml::from_str(&contents)
            .wrap_err_with(|| format!("failed to parse {}", path.display()))?;
        if settings.repair() {
            settings.save(path)?;
        }
        settings
            .validate()
            .wrap_err_with(|| format!("invalid settings in {}", path.display()))?;
        Ok(settings)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        persist::write_atomic(path, toml::to_string_pretty(self)?.as_bytes())
    }

    /// Fix up what older builds or hand edits could leave behind. Returns
    /// whether anything changed.
    fn repair(&mut self) -> bool {
        let before = self.clone();
        self.queue_slots = self.queue_slots.clamp(MIN_QUEUE_SLOTS, MAX_QUEUE_SLOTS);
        // Older builds stored the default folder a second time as a `*` rule.
        self.download_rules
            .retain(|rule| rule.pattern.trim() != routing::FALLBACK_PATTERN);
        *self != before
    }

    pub fn validate(&self) -> Result<()> {
        if !self.weekly_schedule.is_empty() && self.weekly_schedule.len() != 7 {
            bail!(ApiError::invalid(
                "the per-day schedule must contain exactly 7 days"
            ));
        }
        routing::validate_rules(&self.default_download_dir, &self.download_rules)?;
        webhook::validate_url(&self.discord_webhook_url)?;
        webhook::validate_ping_id(self.webhook_ping_mode, &self.webhook_ping_id)?;
        validate_queue_slots(self.queue_slots)?;
        web::validate_bind_address(&self.web_ui_bind_address)?;
        if self.web_ui_port == 0 {
            bail!(ApiError::invalid("web UI port must be between 1 and 65535"));
        }
        starlink::validate_address(&self.starlink_dish)?;
        starlink::validate_address(&self.starlink_router)?;
        web::access::parse_networks(&self.web_ui_trusted_networks)?;
        web::access::validate_hosts(&self.web_ui_allowed_hosts)?;
        validate_torrent_size_mib(self.torrent_head_size_mib, "torrent head size")?;
        validate_torrent_size_mib(self.torrent_tail_size_mib, "torrent tail size")?;
        Ok(())
    }

    /// Apply a patch, returning the validated result without touching `self`.
    pub fn patched(&self, patch: SettingsPatch) -> Result<Self> {
        let mut next = self.clone();
        if let Some(mode) = patch.mode {
            next.mode = mode;
        }
        if let Some(limit) = patch.manual_limit {
            next.manual_limit = limit;
        }
        if let Some(limit) = patch.usual_internet_speed {
            next.usual_internet_speed = limit;
        }
        if let Some(per_day) = patch.schedule_per_day {
            next.schedule_per_day = per_day;
        }
        if let Some(daily) = patch.daily_schedule {
            next.schedule = day_from(&daily)?;
        }
        if let Some(weekly) = patch.weekly_schedule {
            if weekly.len() != 7 {
                bail!(ApiError::invalid(
                    "the per-day schedule needs exactly 7 days"
                ));
            }
            next.weekly_schedule = weekly
                .iter()
                .map(|day| day_from(day))
                .collect::<Result<_>>()?;
        }
        if let Some(day) = patch.weekday_schedule {
            let index = usize::from(day.weekday);
            if index >= 7 {
                bail!(ApiError::invalid(
                    "weekday must be between 0 (Mon) and 6 (Sun)"
                ));
            }
            let mut week = next.weekly_plan();
            week[index] = day_from(&day.limits)?;
            next.weekly_schedule = week.to_vec();
        }
        if let Some(slots) = patch.queue_slots {
            next.queue_slots = slots;
        }
        if let Some(routing) = patch.routing {
            next.default_download_dir = routing.default_download_dir.trim().to_string();
            next.download_rules = routing
                .rules
                .into_iter()
                .map(|rule| RoutingRule {
                    pattern: rule.pattern.trim().to_string(),
                    directory: rule.directory.trim().to_string(),
                })
                .collect();
        }
        if let Some(torrent) = patch.torrent_streaming {
            next.torrent_streaming_mode = torrent.mode;
            next.torrent_head_size_mib = torrent.head_size_mib;
            next.torrent_tail_size_mib = torrent.tail_size_mib;
        }
        if let Some(hook) = patch.webhook {
            next.discord_webhook_url = hook.discord_webhook_url.trim().to_string();
            next.webhook_ping_mode = hook.ping_mode;
            next.webhook_ping_id = match hook.ping_mode {
                PingMode::SpecificId => hook.ping_id.unwrap_or_default().trim().to_string(),
                PingMode::None | PingMode::Everyone => String::new(),
            };
        }
        if let Some(web) = patch.web_ui {
            if let Some(enabled) = web.enabled {
                next.web_ui_enabled = enabled;
            }
            if let Some(bind) = web.bind_address {
                next.web_ui_bind_address = bind.trim().to_string();
            }
            if let Some(port) = web.port {
                next.web_ui_port = port;
            }
            if let Some(allow) = web.allow_tailnet {
                next.web_ui_allow_tailnet = allow;
            }
            if let Some(networks) = web.trusted_networks {
                next.web_ui_trusted_networks = clean_list(networks);
            }
            if let Some(hosts) = web.allowed_hosts {
                next.web_ui_allowed_hosts = clean_list(hosts);
            }
        }
        if let Some(qbt) = patch.qbittorrent {
            if let Some(enabled) = qbt.enabled {
                next.qbittorrent_enabled = enabled;
            }
            if let Some(to) = qbt.torrents_to {
                next.qbittorrent_torrents_to = to;
            }
            if let Some(sync) = qbt.sync_speed {
                next.qbittorrent_sync_speed = sync;
            }
        }
        if let Some(star) = patch.starlink {
            if let Some(enabled) = star.enabled {
                next.starlink_enabled = enabled;
            }
            if let Some(dish) = star.dish {
                next.starlink_dish = starlink::validate_address(&dish)?;
            }
            if let Some(router) = star.router {
                next.starlink_router = starlink::validate_address(&router)?;
            }
            if let Some(alerts) = star.alerts {
                next.starlink_alerts = alerts;
            }
        }
        if let Some(behavior) = patch.remembered_cancel_behavior {
            next.remembered_cancel_behavior = behavior;
        }
        if let Some(source) = &self.schedule_source
            && !next.same_schedule(self)
        {
            bail!(ApiError::invalid(format!(
                "the schedule follows {}; edit it there, or stop syncing first",
                source.name
            )));
        }
        next.validate()?;
        Ok(next)
    }

    fn same_schedule(&self, other: &Self) -> bool {
        self.schedule_per_day == other.schedule_per_day
            && self.schedule == other.schedule
            && self.weekly_plan() == other.weekly_plan()
    }

    /// Take over another machine's schedule, following it if `source` is set.
    /// The mode stays: whether to apply the schedule is up to this machine.
    pub fn with_schedule(
        &self,
        shared: SharedSchedule,
        source: Option<ScheduleSource>,
    ) -> Result<Self> {
        let own = Self {
            schedule_source: None,
            ..self.clone()
        };
        let next = own.patched(SettingsPatch {
            schedule_per_day: Some(shared.per_day),
            daily_schedule: Some(shared.daily),
            weekly_schedule: Some(shared.weekly),
            ..Default::default()
        })?;
        Ok(Self {
            schedule_source: source,
            ..next
        })
    }

    /// The stored per-day plan, Monday first. An unconfigured plan starts as
    /// a copy of the every-day plan.
    pub fn weekly_plan(&self) -> [DayPlan; 7] {
        self.weekly_schedule
            .as_slice()
            .try_into()
            .unwrap_or([self.schedule; 7])
    }

    /// The plan that actually applies to each weekday, Monday first.
    pub fn effective_week(&self) -> [DayPlan; 7] {
        if self.schedule_per_day {
            self.weekly_plan()
        } else {
            [self.schedule; 7]
        }
    }
}

fn clean_list(values: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for value in values {
        let value = value.trim().to_string();
        if !value.is_empty() && !out.contains(&value) {
            out.push(value);
        }
    }
    out
}

pub fn validate_queue_slots(value: u8) -> Result<u8> {
    if !(MIN_QUEUE_SLOTS..=MAX_QUEUE_SLOTS).contains(&value) {
        bail!(ApiError::invalid(format!(
            "download slots must be between {MIN_QUEUE_SLOTS} and {MAX_QUEUE_SLOTS}"
        )));
    }
    Ok(value)
}

pub fn validate_queue_batch(value: Option<u32>) -> Result<Option<u32>> {
    if value.is_some_and(|number| number > MAX_QUEUE_BATCH) {
        bail!(ApiError::invalid(format!(
            "batch number must be between 0 and {MAX_QUEUE_BATCH}"
        )));
    }
    Ok(value)
}

/// Parses a typed batch number. Blank or `unassigned` is no batch; `None`
/// means the input is not a valid batch number at all.
pub fn parse_batch_input(value: &str) -> Option<Option<u32>> {
    let value = value.trim();
    if value.is_empty() || value.eq_ignore_ascii_case("unassigned") {
        return Some(None);
    }
    let number = value.parse::<u32>().ok()?;
    validate_queue_batch(Some(number)).ok()
}

pub fn validate_torrent_size_mib(value: u32, label: &str) -> Result<()> {
    if !(1..=8192).contains(&value) {
        bail!(ApiError::invalid(format!(
            "{label} must be between 1 and 8192 MiB"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_are_valid() {
        Settings::default().validate().expect("valid");
    }

    #[test]
    fn legacy_state_file_still_loads() {
        let legacy = r#"
mode = "scheduled"
manual_limit = "256K"
usual_internet_speed = "1887437"
remembered_cancel_behavior = "ask"
schedule = ["unlimited", "unlimited", "unlimited", "unlimited", "800K", "800K", "1536K",
  "800K", "700K", "600K", "700K", "700K", "700K", "700K", "700K", "512K", "512K", "512K",
  "512K", "512K", "600K", "700K", "unlimited", "unlimited"]
schedule_per_day = false
weekly_schedule = []
queue_slots = 40
default_download_dir = "/tmp"
discord_webhook_url = ""
webhook_ping_mode = "none"
webhook_ping_id = ""
web_ui_enabled = true
web_ui_bind_address = "0.0.0.0"
web_ui_port = 39123
web_ui_cookie_days = 30
web_ui_session_secret = "secret"
torrent_streaming_mode = "off"
torrent_head_size_mib = 32
torrent_tail_size_mib = 4

[[download_rules]]
pattern = "\\.iso$"
directory = "/tmp"

[[download_rules]]
pattern = "*"
directory = "/tmp"
"#;
        let mut settings: Settings = toml::from_str(legacy).expect("parse");
        assert!(settings.repair());
        settings.validate().expect("valid");
        assert_eq!(settings.queue_slots, MAX_QUEUE_SLOTS);
        assert_eq!(settings.manual_limit, Limit::bytes(256 * 1024));
        assert_eq!(settings.usual_internet_speed, Limit::bytes(1_887_437));
        assert_eq!(settings.schedule[4], Limit::bytes(800 * 1024));
        assert_eq!(
            settings.download_rules.len(),
            1,
            "the `*` rule is folded away"
        );
        assert!(settings.web_ui_allow_tailnet, "tailnet access defaults on");

        let saved = toml::to_string_pretty(&settings).unwrap();
        assert!(saved.contains(r#"manual_limit = "256K""#));
        assert!(!saved.contains("session_secret"));
    }

    #[test]
    fn weekly_plan_defaults_to_the_every_day_plan() {
        let mut settings = Settings::default();
        settings.schedule[3] = Limit::bytes(4096);
        assert_eq!(settings.weekly_plan()[6][3], Limit::bytes(4096));
        settings.weekly_schedule = vec![settings.schedule; 6];
        assert!(settings.validate().is_err(), "six days is invalid");
    }

    #[test]
    fn patches_validate_before_applying() {
        let settings = Settings::default();
        let bad = SettingsPatch {
            queue_slots: Some(0),
            ..Default::default()
        };
        assert!(settings.patched(bad).is_err());

        let per_day = SettingsPatch {
            schedule_per_day: Some(true),
            weekday_schedule: Some(crate::api::WeekdaySchedule {
                weekday: 2,
                limits: vec![Limit::bytes(1024); 24],
            }),
            ..Default::default()
        };
        let next = settings.patched(per_day).unwrap();
        assert_eq!(next.effective_week()[2][0], Limit::bytes(1024));
        assert_eq!(next.effective_week()[1][0], Limit::UNLIMITED);
    }

    #[test]
    fn limits_accept_text_numbers_and_null() {
        let limits: Vec<Limit> =
            serde_json::from_str(r#"["1M", 2048, null, "unlimited"]"#).unwrap();
        assert_eq!(
            limits,
            vec![
                Limit::bytes(1024 * 1024),
                Limit::bytes(2048),
                Limit::UNLIMITED,
                Limit::UNLIMITED
            ]
        );
        assert!(serde_json::from_str::<Limit>(r#""fast""#).is_err());
    }

    #[test]
    fn a_followed_schedule_is_taken_whole_and_locked() {
        let day = vec![Limit::bytes(1024); 24];
        let shared = SharedSchedule {
            device_id: "b".into(),
            host_name: "laptop".into(),
            per_day: true,
            daily: day.clone(),
            weekly: vec![day.clone(); 7],
            follows: None,
        };
        let source = ScheduleSource {
            name: "laptop".into(),
            device_id: "b".into(),
            ..Default::default()
        };
        let settings = Settings::default()
            .with_schedule(shared.clone(), Some(source))
            .unwrap();
        assert!(settings.schedule_per_day);
        assert_eq!(settings.schedule[5], Limit::bytes(1024));
        assert_eq!(settings.mode, SpeedMode::Manual);
        let text = toml::to_string_pretty(&settings).unwrap();
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), settings);

        let edit = |limits| SettingsPatch {
            daily_schedule: Some(limits),
            queue_slots: Some(5),
            ..Default::default()
        };
        let refused = settings.patched(edit(vec![Limit::UNLIMITED; 24]));
        assert!(refused.unwrap_err().to_string().contains("follows laptop"));
        // Saving it unchanged, and changing other things, still works.
        assert_eq!(settings.patched(edit(day)).unwrap().queue_slots, 5);
        // Copying replaces it and stops following.
        let copied = settings.with_schedule(shared, None).unwrap();
        assert_eq!(copied.schedule_source, None);
    }
}
