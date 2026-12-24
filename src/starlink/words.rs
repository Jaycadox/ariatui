//! Starlink's numbers in words, for the TUI and CLI.

use super::model::{Alignment, Device, Event, LinkState, Window};
use crate::units::format_eta;

/// Bits per second, the way connections are sold.
pub fn format_bits(bps: u64) -> String {
    match bps {
        0..100_000 => format!("{} kbps", bps / 1000),
        100_000..100_000_000 => format!("{:.1} Mbps", bps as f64 / 1e6),
        100_000_000..1_000_000_000 => format!("{:.0} Mbps", bps as f64 / 1e6),
        _ => format!("{:.2} Gbps", bps as f64 / 1e9),
    }
}

pub fn format_ms(ms: Option<f64>) -> String {
    ms.map_or_else(|| "-".into(), |ms| format!("{ms:.0} ms"))
}

/// How long something short lasted: `0.7 s`, `42 s`, or `05:10`.
pub fn format_lasted(seconds: f64) -> String {
    match seconds {
        s if s < 10.0 => format!("{s:.1} s"),
        s if s < 60.0 => format!("{s:.0} s"),
        s => format_eta(Some(s as u64)),
    }
}

/// Which way to turn a dish that can't do it itself.
pub fn aim_advice(aim: &Alignment) -> String {
    if aim.off_by < 5.0 {
        return "It points where it should".into();
    }
    if aim.motorized {
        return format!("It is {:.0}° off and will turn itself", aim.off_by);
    }
    let turn = (aim.desired_azimuth - aim.azimuth + 540.0).rem_euclid(360.0) - 180.0;
    let tilt = aim.elevation - aim.desired_elevation;
    let mut steps = Vec::new();
    if turn.abs() >= 3.0 {
        let way = if turn > 0.0 {
            "clockwise"
        } else {
            "counterclockwise"
        };
        steps.push(format!("turn it {:.0}° {way}", turn.abs()));
    }
    if tilt.abs() >= 3.0 {
        let way = if tilt > 0.0 { "lower" } else { "higher" };
        steps.push(format!("tilt it {:.0}° {way}", tilt.abs()));
    }
    if steps.is_empty() {
        return format!("It is {:.0}° off", aim.off_by);
    }
    format!("For the best view, {}", steps.join(" and "))
}

pub fn verdict(obstructed: f64) -> &'static str {
    match obstructed {
        o if o < 0.001 => "clear view",
        o if o < 0.01 => "almost clear",
        o if o < 0.04 => "partly blocked",
        _ => "badly blocked",
    }
}

pub fn bars(level: Option<u8>) -> &'static str {
    match level {
        None => "    ",
        Some(0) => "▁   ",
        Some(1) => "▂   ",
        Some(2) => "▂▄  ",
        Some(3) => "▂▄▆ ",
        Some(_) => "▂▄▆█",
    }
}

pub fn speeds(device: &Device) -> (String, String) {
    let text = |bps: Option<u64>| bps.map_or_else(|| "-".into(), format_bits);
    (text(device.download_bps), text(device.upload_bps))
}

pub fn event_title(event: &Event) -> String {
    match event.count {
        0 | 1 => event.title.clone(),
        count => format!("{} ({count} times)", event.title),
    }
}

impl Window {
    pub fn cycle(self) -> Self {
        let at = Self::ALL.iter().position(|window| *window == self);
        Self::ALL[(at.unwrap_or(0) + 1) % Self::ALL.len()]
    }
}

impl LinkState {
    pub fn is_fine(self) -> bool {
        self == Self::Online
    }

    /// Not working, rather than on its way or struggling.
    pub fn is_down(self) -> bool {
        matches!(
            self,
            Self::Offline | Self::Disabled | Self::Obstructed | Self::Overheated | Self::Unknown
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn advice_takes_the_short_way_round() {
        let aim = |azimuth, desired_azimuth| Alignment {
            azimuth,
            desired_azimuth,
            elevation: 70.0,
            desired_elevation: 61.0,
            off_by: 12.0,
            ..Default::default()
        };
        let text = aim_advice(&aim(355.0, 5.0));
        assert_eq!(
            text,
            "For the best view, turn it 10° clockwise and tilt it 9° lower"
        );
        assert!(aim_advice(&aim(5.0, 355.0)).contains("10° counterclockwise"));
    }

    #[test]
    fn speeds_read_like_an_isp_writes_them() {
        assert_eq!(format_bits(59_000), "59 kbps");
        assert_eq!(format_bits(8_640_000), "8.6 Mbps");
        assert_eq!(format_bits(212_400_000), "212 Mbps");
    }
}
