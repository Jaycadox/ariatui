//! The qBittorrent settings AriaTUI offers.
//!
//! This is a list of what may be changed, not everything there is. Settings
//! that run programs or open up qBittorrent's own web UI are left out on
//! purpose: whoever may use AriaTUI shouldn't get those with it.

use serde_json::{Map, Value, json};

use super::model::{Preference, PreferenceGroup, PreferenceOption};
use crate::{api::ApiError, state::Limit};

#[derive(Clone, Copy)]
enum Kind {
    Switch,
    /// A whole number between two bounds, with a unit.
    Number(i64, i64, &'static str),
    /// Like a number, where the last value means "no limit".
    Limited(i64, i64, &'static str, i64),
    Decimal(&'static str),
    /// Bytes per second; 0 is unlimited.
    Speed,
    Text,
    Choice(&'static [(Pick, &'static str)]),
}

#[derive(Clone, Copy)]
enum Pick {
    N(i64),
    S(&'static str),
}

impl Pick {
    fn json(self) -> Value {
        match self {
            Self::N(number) => json!(number),
            Self::S(text) => json!(text),
        }
    }
}

struct Field(&'static str, &'static str, &'static str, Kind);

use Kind::*;
use Pick::{N, S};

const PORT_KEYS: [&str; 4] = [
    "listen_port",
    "random_port",
    "upnp",
    "current_network_interface",
];

const GROUPS: &[(&str, &[Field])] = &[
    (
        "Saving",
        &[
            Field(
                "save_path",
                "Default folder",
                "Must be writable by qBittorrent's own user.",
                Text,
            ),
            Field(
                "temp_path_enabled",
                "Keep unfinished torrents elsewhere",
                "",
                Switch,
            ),
            Field("temp_path", "Folder for unfinished torrents", "", Text),
            Field(
                "auto_tmm_enabled",
                "Let categories choose the folder",
                "Moves torrents along when their category changes.",
                Switch,
            ),
            Field(
                "torrent_content_layout",
                "Folder for multi-file torrents",
                "",
                Choice(&[
                    (S("Original"), "As the torrent has it"),
                    (S("Subfolder"), "Always make one"),
                    (S("NoSubfolder"), "Never make one"),
                ]),
            ),
            Field("preallocate_all", "Reserve disk space up front", "", Switch),
            Field(
                "incomplete_files_ext",
                "Add .!qB to unfinished files",
                "",
                Switch,
            ),
            Field(
                "excluded_file_names_enabled",
                "Skip unwanted files",
                "",
                Switch,
            ),
            Field(
                "excluded_file_names",
                "File names to skip",
                "One pattern per line, such as *.exe.",
                Text,
            ),
        ],
    ),
    (
        "Adding torrents",
        &[
            Field("add_stopped_enabled", "Add torrents stopped", "", Switch),
            Field(
                "add_to_top_of_queue",
                "Add to the top of the queue",
                "",
                Switch,
            ),
            Field(
                "torrent_stop_condition",
                "Stop after",
                "",
                Choice(&[
                    (S("None"), "Never"),
                    (S("MetadataReceived"), "The file list arrives"),
                    (S("FilesChecked"), "Files are checked"),
                ]),
            ),
            Field("merge_trackers", "Merge trackers of duplicates", "", Switch),
            Field(
                "add_trackers_enabled",
                "Add extra trackers to new torrents",
                "Private torrents are left alone.",
                Switch,
            ),
            Field(
                "add_trackers",
                "Extra trackers",
                "One address per line.",
                Text,
            ),
        ],
    ),
    (
        "Speed",
        &[
            Field(
                "dl_limit",
                "Download limit",
                "The most qBittorrent ever uses, even when AriaTUI's limit is higher.",
                Speed,
            ),
            Field("up_limit", "Upload limit", "", Speed),
            Field("alt_dl_limit", "Alternative download limit", "", Speed),
            Field("alt_up_limit", "Alternative upload limit", "", Speed),
            Field(
                "scheduler_enabled",
                "Alternative limits on a timer",
                "qBittorrent's own timer. It mostly helps with uploads; AriaTUI's schedule covers downloads.",
                Switch,
            ),
            Field(
                "schedule_from_hour",
                "Timer starts, hour",
                "",
                Number(0, 23, "h"),
            ),
            Field(
                "schedule_from_min",
                "Timer starts, minute",
                "",
                Number(0, 59, "min"),
            ),
            Field(
                "schedule_to_hour",
                "Timer ends, hour",
                "",
                Number(0, 23, "h"),
            ),
            Field(
                "schedule_to_min",
                "Timer ends, minute",
                "",
                Number(0, 59, "min"),
            ),
            Field(
                "scheduler_days",
                "Timer days",
                "",
                Choice(&[
                    (N(0), "Every day"),
                    (N(1), "Weekdays"),
                    (N(2), "Weekends"),
                    (N(3), "Mondays"),
                    (N(4), "Tuesdays"),
                    (N(5), "Wednesdays"),
                    (N(6), "Thursdays"),
                    (N(7), "Fridays"),
                    (N(8), "Saturdays"),
                    (N(9), "Sundays"),
                ]),
            ),
            Field("limit_utp_rate", "Limits include µTP", "", Switch),
            Field(
                "limit_tcp_overhead",
                "Limits include protocol overhead",
                "",
                Switch,
            ),
            Field("limit_lan_peers", "Limits include local peers", "", Switch),
        ],
    ),
    (
        "Queue",
        &[
            Field(
                "queueing_enabled",
                "Limit how many torrents run",
                "",
                Switch,
            ),
            Field(
                "max_active_downloads",
                "Downloads at once",
                "",
                Limited(-1, 100_000, "", -1),
            ),
            Field(
                "max_active_uploads",
                "Uploads at once",
                "",
                Limited(-1, 100_000, "", -1),
            ),
            Field(
                "max_active_torrents",
                "Torrents at once",
                "",
                Limited(-1, 100_000, "", -1),
            ),
            Field(
                "dont_count_slow_torrents",
                "Don't count slow torrents",
                "",
                Switch,
            ),
            Field(
                "slow_torrent_dl_rate_threshold",
                "Slow below, downloading",
                "",
                Number(1, 1_000_000, "KiB/s"),
            ),
            Field(
                "slow_torrent_ul_rate_threshold",
                "Slow below, uploading",
                "",
                Number(1, 1_000_000, "KiB/s"),
            ),
            Field(
                "slow_torrent_inactive_timer",
                "Slow for",
                "",
                Number(1, 1_000_000, "s"),
            ),
        ],
    ),
    (
        "Seeding",
        &[
            Field("max_ratio_enabled", "Stop at a ratio", "", Switch),
            Field("max_ratio", "Ratio", "", Decimal("")),
            Field(
                "max_seeding_time_enabled",
                "Stop after seeding for a while",
                "",
                Switch,
            ),
            Field(
                "max_seeding_time",
                "Seeding time",
                "",
                Limited(-1, 5_256_000, "min", -1),
            ),
            Field(
                "max_inactive_seeding_time_enabled",
                "Stop when nobody downloads",
                "",
                Switch,
            ),
            Field(
                "max_inactive_seeding_time",
                "Idle time",
                "",
                Limited(-1, 5_256_000, "min", -1),
            ),
            Field(
                "max_ratio_act",
                "Then",
                "",
                Choice(&[
                    (N(0), "Stop the torrent"),
                    (N(1), "Remove the torrent"),
                    (N(3), "Remove it and its files"),
                    (N(2), "Switch to super seeding"),
                ]),
            ),
        ],
    ),
    (
        "Connection",
        &[
            Field("listen_port", "Incoming port", "", Number(0, 65_535, "")),
            Field("random_port", "Pick a new port each start", "", Switch),
            Field(
                "upnp",
                "Ask the router to forward the port",
                "UPnP or NAT-PMP.",
                Switch,
            ),
            Field(
                "current_network_interface",
                "Network interface",
                "Binding to a VPN keeps torrents off your own connection.",
                Text,
            ),
            Field(
                "max_connec",
                "Connections",
                "",
                Limited(-1, 1_000_000, "", -1),
            ),
            Field(
                "max_connec_per_torrent",
                "Connections per torrent",
                "",
                Limited(-1, 1_000_000, "", -1),
            ),
            Field(
                "max_uploads",
                "Upload slots",
                "",
                Limited(-1, 1_000_000, "", -1),
            ),
            Field(
                "max_uploads_per_torrent",
                "Upload slots per torrent",
                "",
                Limited(-1, 1_000_000, "", -1),
            ),
            Field(
                "bittorrent_protocol",
                "Protocol",
                "",
                Choice(&[(N(0), "TCP and µTP"), (N(1), "TCP"), (N(2), "µTP")]),
            ),
            Field(
                "reannounce_when_address_changed",
                "Tell trackers when the address or port changes",
                "Helps when a VPN hands out new ports.",
                Switch,
            ),
        ],
    ),
    (
        "Privacy and peers",
        &[
            Field(
                "encryption",
                "Encryption",
                "",
                Choice(&[(N(0), "Prefer"), (N(1), "Require"), (N(2), "Off")]),
            ),
            Field(
                "anonymous_mode",
                "Anonymous mode",
                "Some private trackers don't allow it.",
                Switch,
            ),
            Field("dht", "Find peers through DHT", "", Switch),
            Field("pex", "Exchange peers", "", Switch),
            Field("lsd", "Find peers on the local network", "", Switch),
            Field("resolve_peer_countries", "Show peer countries", "", Switch),
        ],
    ),
    (
        "Advanced",
        &[
            Field(
                "disk_io_type",
                "Disk access",
                "Takes effect after a restart.",
                Choice(&[
                    (N(0), "Default"),
                    (N(1), "Memory-mapped files"),
                    (N(2), "POSIX"),
                    (N(3), "Simple read and write"),
                ]),
            ),
            Field(
                "disk_io_read_mode",
                "Reads use the system cache",
                "",
                Choice(&[(N(1), "Yes"), (N(0), "No")]),
            ),
            Field(
                "disk_io_write_mode",
                "Writes use the system cache",
                "",
                Choice(&[(N(1), "Yes"), (N(0), "No"), (N(2), "Write through")]),
            ),
            Field(
                "disk_queue_size",
                "Disk queue",
                "",
                Number(1024, 1 << 40, "bytes"),
            ),
            Field("async_io_threads", "Disk threads", "", Number(1, 1024, "")),
            Field(
                "hashing_threads",
                "Checking threads",
                "",
                Number(1, 1024, ""),
            ),
            Field("file_pool_size", "Open files", "", Number(1, 1_000_000, "")),
            Field(
                "checking_memory_use",
                "Memory for checking",
                "",
                Number(1, 1024, "MiB"),
            ),
            Field(
                "max_active_checking_torrents",
                "Torrents checked at once",
                "",
                Limited(-1, 1000, "", -1),
            ),
            Field(
                "recheck_completed_torrents",
                "Check again when finished",
                "",
                Switch,
            ),
            Field(
                "save_resume_data_interval",
                "Save progress every",
                "",
                Number(0, 100_000, "min"),
            ),
            Field(
                "connection_speed",
                "New connections",
                "",
                Number(0, 100_000, "/s"),
            ),
            Field(
                "send_buffer_watermark",
                "Send buffer",
                "",
                Number(1, 1_000_000, "KiB"),
            ),
            Field(
                "send_buffer_low_watermark",
                "Send buffer, low",
                "",
                Number(1, 1_000_000, "KiB"),
            ),
            Field(
                "send_buffer_watermark_factor",
                "Send buffer factor",
                "",
                Number(1, 1_000_000, "%"),
            ),
            Field(
                "utp_tcp_mixed_mode",
                "When TCP and µTP compete",
                "",
                Choice(&[(N(0), "Prefer TCP"), (N(1), "Share fairly")]),
            ),
            Field(
                "upload_slots_behavior",
                "Upload slots",
                "",
                Choice(&[(N(0), "Fixed"), (N(1), "Depend on speed")]),
            ),
            Field(
                "upload_choking_algorithm",
                "Upload to",
                "",
                Choice(&[
                    (N(0), "Everyone in turn"),
                    (N(1), "The fastest peers"),
                    (N(2), "Peers that just started or are nearly done"),
                ]),
            ),
            Field(
                "enable_multi_connections_from_same_ip",
                "Several connections from one address",
                "",
                Switch,
            ),
            Field(
                "announce_to_all_trackers",
                "Announce to every tracker in a tier",
                "",
                Switch,
            ),
            Field(
                "announce_to_all_tiers",
                "Announce to every tier",
                "",
                Switch,
            ),
        ],
    ),
];

/// The settings this version of qBittorrent has, with their values.
pub fn describe(values: &Map<String, Value>, vpn: Option<&str>) -> Vec<PreferenceGroup> {
    GROUPS
        .iter()
        .map(|(title, fields)| PreferenceGroup {
            title: (*title).into(),
            fields: fields
                .iter()
                .filter_map(|field| preference(field, values.get(field.0)?, vpn))
                .collect(),
        })
        .filter(|group| !group.fields.is_empty())
        .collect()
}

fn preference(field: &Field, value: &Value, vpn: Option<&str>) -> Option<Preference> {
    let Field(key, label, help, kind) = field;
    let (name, unit, unlimited) = match kind {
        Switch => ("switch", "", None),
        Number(_, _, unit) => ("number", *unit, None),
        Limited(_, _, unit, none) => ("number", *unit, Some(*none)),
        Decimal(unit) => ("decimal", *unit, None),
        Speed => ("speed", "", Some(0)),
        Text => ("text", "", None),
        Choice(_) => ("choice", "", None),
    };
    let options = match kind {
        Choice(options) => options
            .iter()
            .map(|(pick, label)| PreferenceOption {
                value: pick.json(),
                label: (*label).into(),
            })
            .collect(),
        _ => Vec::new(),
    };
    Some(Preference {
        key: (*key).into(),
        label: (*label).into(),
        help: (*help).into(),
        kind: name.into(),
        unit: unit.into(),
        unlimited,
        options,
        value: value.clone(),
        locked: lock(key, vpn),
    })
}

/// A VPN's port changes on its own and something outside keeps it matched.
/// Editing it here would only break incoming connections or, worse, take
/// torrents off the VPN.
fn lock(key: &str, vpn: Option<&str>) -> Option<String> {
    let interface = vpn.filter(|_| PORT_KEYS.contains(&key))?;
    Some(format!(
        "Kept as it is because qBittorrent runs through the VPN on {interface}."
    ))
}

/// Check changes before they are sent, turning them into what qBittorrent
/// expects.
pub fn validate(
    changes: &Map<String, Value>,
    vpn: Option<&str>,
) -> Result<Map<String, Value>, ApiError> {
    let mut out = Map::new();
    for (key, value) in changes {
        let field = GROUPS
            .iter()
            .flat_map(|(_, fields)| fields.iter())
            .find(|field| field.0 == key)
            .ok_or_else(|| ApiError::invalid(format!("'{key}' can't be changed from AriaTUI")))?;
        if let Some(reason) = lock(key, vpn) {
            return Err(ApiError::invalid(reason));
        }
        let wrong = || ApiError::invalid(format!("that value doesn't work for “{}”", field.1));
        let value = match field.3 {
            Switch => json!(value.as_bool().ok_or_else(wrong)?),
            Number(min, max, _) | Limited(min, max, _, _) => {
                let number = value
                    .as_i64()
                    .filter(|number| (min..=max).contains(number))
                    .ok_or_else(|| {
                        ApiError::invalid(format!("“{}” must be between {min} and {max}", field.1))
                    })?;
                json!(number)
            }
            Decimal(_) => json!(
                value
                    .as_f64()
                    .filter(|number| *number == -1.0 || (0.0..=1e6).contains(number))
                    .ok_or_else(wrong)?
            ),
            Speed => {
                let limit = serde_json::from_value::<Limit>(value.clone()).map_err(|_| wrong())?;
                json!(limit.bps().unwrap_or(0))
            }
            Text => json!(value.as_str().ok_or_else(wrong)?.trim()),
            Choice(options) => options
                .iter()
                .map(|(pick, _)| pick.json())
                .find(|option| option == value)
                .ok_or_else(wrong)?,
        };
        if key == "save_path" && value == json!("") {
            return Err(ApiError::invalid("the default folder can't be empty"));
        }
        out.insert(key.clone(), value);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn only_listed_settings_can_change() {
        for key in [
            "autorun_program",
            "web_ui_password",
            "python_executable_path",
            "bogus",
        ] {
            assert!(validate(&map(json!({ key: "x" })), None).is_err(), "{key}");
        }
        let changes = map(json!({ "dht": false, "dl_limit": "10M", "encryption": 1 }));
        let checked = validate(&changes, None).unwrap();
        assert_eq!(checked["dl_limit"], 10 * 1024 * 1024);
        assert!(validate(&map(json!({ "encryption": 9 })), None).is_err());
        assert!(validate(&map(json!({ "max_connec": -5 })), None).is_err());
    }

    #[test]
    fn a_vpn_locks_its_port_and_interface() {
        for key in PORT_KEYS {
            assert!(lock(key, Some("wg0")).is_some());
            assert!(lock(key, None).is_none());
        }
        assert!(validate(&map(json!({ "listen_port": 1234 })), Some("wg0")).is_err());
        assert!(validate(&map(json!({ "listen_port": 1234 })), None).is_ok());
    }

    #[test]
    fn unknown_settings_of_older_versions_are_left_out() {
        let groups = describe(&map(json!({ "dht": true })), None);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].fields.len(), 1);
    }
}
