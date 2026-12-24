//! What the Starlink tab knows, and how it finds out.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};

use super::{
    app::{App, Outgoing, ReplyTo},
    keys::Tab,
};
use crate::{
    api::{ApiError, Payload, Request, SettingsPatch, StarlinkPatch},
    starlink::model::{Event, History, Network, SkyMap, Window},
};

/// What the lower part of the tab shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StarPane {
    #[default]
    Devices,
    Events,
    Sky,
}

impl StarPane {
    pub const ALL: [Self; 3] = [Self::Devices, Self::Events, Self::Sky];

    pub fn title(self) -> &'static str {
        match self {
            Self::Devices => "Devices",
            Self::Events => "Events",
            Self::Sky => "Sky",
        }
    }

    fn cycle(self) -> Self {
        let at = Self::ALL.iter().position(|pane| *pane == self);
        Self::ALL[(at.unwrap_or(0) + 1) % Self::ALL.len()]
    }
}

#[derive(Debug, Default)]
pub struct StarView {
    pub window: Window,
    pub pane: StarPane,
    pub every_event: bool,
    pub history: Option<History>,
    pub events: Option<Vec<Event>>,
    pub network: Option<Network>,
    pub sky: Option<SkyMap>,
    /// Why the pane has nothing to show.
    pub error: Option<String>,
    history_asked: Option<Instant>,
    pane_asked: Option<Instant>,
}

impl StarView {
    /// Events worth a line: roaming phones fill the rest.
    pub fn shown_events(&self) -> impl Iterator<Item = &Event> {
        let every = self.every_event;
        let events = self.events.iter().flatten();
        events.filter(move |event| every || event.outage || event.severity != "info")
    }
}

impl App {
    pub(super) fn refresh_starlink(&mut self, now: Instant) {
        if self.tab != Tab::Starlink || !self.snapshot.starlink.present {
            return;
        }
        let star = &mut self.star;
        let due = |asked: Option<Instant>, every: u64| {
            asked.is_none_or(|at| now.duration_since(at) >= Duration::from_secs(every))
        };
        let mut requests = Vec::new();
        let every = if star.window == Window::Quarter {
            2
        } else {
            30
        };
        if due(star.history_asked, every) {
            star.history_asked = Some(now);
            requests.push(Request::StarlinkHistory {
                window: star.window,
            });
        }
        let (request, every) = match star.pane {
            StarPane::Devices => (Request::StarlinkNetwork, 3),
            StarPane::Events => (Request::StarlinkEvents, 30),
            StarPane::Sky => (Request::StarlinkSky, 60),
        };
        if due(star.pane_asked, every) {
            star.pane_asked = Some(now);
            requests.push(request);
        }
        for request in requests {
            self.push(Outgoing {
                request,
                reply: ReplyTo::Starlink,
            });
        }
    }

    pub(super) fn got_starlink(&mut self, result: Result<Option<Payload>, ApiError>) {
        let star = &mut self.star;
        match result {
            Ok(payload) => {
                star.error = None;
                match payload {
                    // An answer for a window that was left meanwhile.
                    Some(Payload::StarlinkHistory(history)) if history.window == star.window => {
                        star.history = Some(history);
                    }
                    Some(Payload::StarlinkEvents(events)) => star.events = Some(events),
                    Some(Payload::StarlinkNetwork(network)) => star.network = Some(network),
                    Some(Payload::StarlinkSky(sky)) => star.sky = Some(sky),
                    _ => {}
                }
                self.sync_selections();
            }
            Err(error) => star.error = Some(error.message),
        }
    }

    pub(super) fn starlink_key(&mut self, key: KeyEvent) {
        let settings = &self.snapshot.starlink.settings;
        let (enabled, alerts) = (settings.enabled, settings.alerts);
        match key.code {
            KeyCode::Char('w') => {
                self.star.window = self.star.window.cycle();
                self.star.history_asked = None;
            }
            KeyCode::Char('d') | KeyCode::Enter => {
                self.star.pane = self.star.pane.cycle();
                self.star.pane_asked = None;
                self.star.error = None;
            }
            KeyCode::Char('e') => self.star.every_event = !self.star.every_event,
            KeyCode::Char('A') => self.update_starlink(
                StarlinkPatch {
                    alerts: Some(!alerts),
                    ..Default::default()
                },
                format!("Outage alerts {}", if alerts { "off" } else { "on" }),
            ),
            KeyCode::Char('m') => self.update_starlink(
                StarlinkPatch {
                    enabled: Some(!enabled),
                    ..Default::default()
                },
                format!("Starlink {}", if enabled { "off" } else { "on" }),
            ),
            _ => return,
        }
        self.refresh_starlink(Instant::now());
        self.sync_selections();
    }

    fn update_starlink(&mut self, starlink: StarlinkPatch, done: String) {
        let patch = SettingsPatch {
            starlink: Some(starlink),
            ..Default::default()
        };
        self.send(Request::UpdateSettings(patch), Some(done));
    }
}
