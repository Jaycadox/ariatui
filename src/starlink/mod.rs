//! Starlink: what the dish and router say about the connection.
//!
//! A machine behind a Starlink dish can ask it over the local network, without
//! an account. One task finds the dish, follows it, and keeps a month of
//! history. Everything is read-only: current firmware refuses changes that
//! don't come through Starlink's own servers.

pub mod model;
mod read;
mod store;
pub mod wire;
pub mod words;

use std::{
    collections::HashMap,
    net::IpAddr,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use tokio::sync::{Mutex, Notify, watch};
use tracing::info;

use self::{
    model::*,
    read::Ring,
    store::Store,
    wire::{Ask, Message, ask},
};
use crate::api::ApiError;

pub const DISH: &str = "192.168.100.1:9201";
pub const ROUTER: &str = "192.168.1.1:9001";
const DISH_PORT: u16 = 9201;
const ROUTER_PORT: u16 = 9001;
/// While someone looks, and while nobody does.
const WATCHED: Duration = Duration::from_secs(2);
const UNWATCHED: Duration = Duration::from_secs(10);
const LOOK_AGAIN: Duration = Duration::from_secs(90);
/// An open page asks at least this often.
const ATTENTION: Duration = Duration::from_secs(20);
/// The dish keeps 15 minutes, so this misses nothing.
const HISTORY: Duration = Duration::from_secs(30);
const ROUTER_EVERY: Duration = Duration::from_secs(30);
const EVENTS: Duration = Duration::from_secs(60);
const MAX_EVENTS: usize = 300;

/// What this task tells everyone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct View {
    pub status: Starlink,
    /// Outages per second and their average length, for forecasts.
    pub outages: Option<(f64, f64)>,
    /// An outage that ended since the start, for alerts: how long and why.
    pub recovered: Vec<(f64, String)>,
}

#[derive(Default)]
struct State {
    config: StarlinkSettings,
    status: Starlink,
    found: bool,
    failures: u32,
    ring: Ring,
    store: Store,
    dish_events: Vec<Event>,
    router_events: Vec<Event>,
    names: HashMap<u64, String>,
    rates: read::Rates,
    router: Option<String>,
    due: HashMap<&'static str, Instant>,
    watched: Option<Instant>,
    down: Option<(Instant, String)>,
    recovered: Vec<(f64, String)>,
}

impl State {
    /// Whether it is time for something that happens every so often.
    fn due(&mut self, what: &'static str, every: Duration) -> bool {
        let now = Instant::now();
        let due = self.due.get(what).is_none_or(|at| now >= *at);
        if due {
            self.due.insert(what, now + every);
        }
        due
    }

    fn is_watched(&self) -> bool {
        self.watched.is_some_and(|at| at.elapsed() < ATTENTION)
    }
}

#[derive(Clone)]
pub struct Watcher {
    http: reqwest::Client,
    state: Arc<Mutex<State>>,
    view: Arc<watch::Sender<Arc<View>>>,
    config: Arc<watch::Sender<StarlinkSettings>>,
    wake: Arc<Notify>,
}

impl Watcher {
    pub fn new(history: PathBuf) -> Self {
        let state = State {
            store: Store::load(history),
            ..Default::default()
        };
        Self {
            http: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(2))
                // These are devices on the local network, whatever proxy the
                // rest goes through.
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("an HTTP client with default TLS settings always builds"),
            state: Arc::new(Mutex::new(state)),
            view: Arc::new(watch::channel(Arc::default()).0),
            config: Arc::new(watch::channel(StarlinkSettings::default()).0),
            wake: Arc::default(),
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<Arc<View>> {
        self.view.subscribe()
    }

    /// Called by the engine with the current settings.
    pub fn configure(&self, next: StarlinkSettings) {
        let changed = self.config.send_if_modified(|config| {
            let changed = *config != next;
            *config = next;
            changed
        });
        if changed {
            self.wake.notify_one();
        }
    }

    pub async fn run(self) {
        loop {
            let wait = self.look().await;
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = self.wake.notified() => {}
            }
        }
    }

    async fn look(&self) -> Duration {
        let mut state = self.state.lock().await;
        let config = self.config.borrow().clone();
        if config != state.config {
            state.found = false;
            state.failures = 0;
            state.router = None;
            state.due.clear();
            state.config = config.clone();
        }
        if !config.enabled {
            state.status = Starlink::default();
            self.publish(&state);
            return Duration::from_secs(3600);
        }
        let dish = with_port(&config.dish, DISH, DISH_PORT);
        let reply = ask(&self.http, &dish, Ask::Status).await;
        let status = reply.as_deref().and_then(read::dish_status);
        let wait = match status {
            Some(status) => {
                if !state.found {
                    info!("found a Starlink dish at {dish}");
                    state.found = true;
                }
                state.failures = 0;
                self.follow(&mut state, &dish, status).await;
                if state.is_watched() {
                    WATCHED
                } else {
                    UNWATCHED
                }
            }
            None if state.found => {
                // It restarts for updates, and Wi-Fi drops out. Keep showing
                // the last known state, marked as such.
                state.failures += 1;
                if state.failures >= 3 {
                    state.status.reachable = false;
                    state.status.state = LinkState::Offline;
                    state.status.summary = "The dish isn't answering".into();
                    state.status.download_bps = 0;
                    state.status.upload_bps = 0;
                }
                if state.failures > 60 {
                    // This machine is probably somewhere else now.
                    state.found = false;
                    state.status = Starlink::default();
                }
                Duration::from_secs(5)
            }
            None => LOOK_AGAIN,
        };
        self.publish(&state);
        wait
    }

    /// Bring everything up to date after the dish answered.
    async fn follow(&self, state: &mut State, dish: &str, mut status: Starlink) {
        let watched = state.is_watched();
        let every = if watched { WATCHED } else { HISTORY };
        if state.due("history", every)
            && let Some(reply) = ask(&self.http, dish, Ask::History).await
        {
            let now = chrono::Utc::now().timestamp();
            if let Some(ring) = Ring::read(&reply, now) {
                state.store.add(&ring.minutes());
                state.ring = ring;
            }
            if let Some(events) = read::events(&reply, "dish", &HashMap::new()) {
                state.dish_events = events;
            }
        }
        self.follow_router(state, watched).await;

        status.loss = state.ring.loss(60);
        status.power_watts = state.ring.power();
        status.router = state.status.router.take();
        let router_alerts = state
            .status
            .alerts
            .drain(..)
            .filter(|a| a.source == "router");
        status.alerts.extend(router_alerts);
        status.settle();
        let now = chrono::Utc::now().timestamp();
        status.outages = read::outage_summary(&state.dish_events, now - 86_400);
        let online = matches!(status.state, LinkState::Online | LinkState::Degraded);
        match (&state.down, online) {
            (None, false) => state.down = Some((Instant::now(), status.summary.clone())),
            (Some((since, why)), true) => {
                state
                    .recovered
                    .push((since.elapsed().as_secs_f64(), why.clone()));
                state.down = None;
            }
            _ => {}
        }
        state.status = status;
    }

    async fn follow_router(&self, state: &mut State, watched: bool) {
        let every = if watched {
            Duration::from_secs(10)
        } else {
            ROUTER_EVERY
        };
        if state.due("router", every) {
            let known = state.router.clone();
            let addresses = match known {
                Some(address) => vec![address],
                None => router_addresses(&state.config.router),
            };
            let mut found = None;
            for address in addresses {
                if let Some(reply) = ask(&self.http, &address, Ask::Status).await
                    && let Some((router, alerts)) = read::router_status(&reply)
                {
                    state.names = read::client_names(&reply);
                    found = Some((address, router, alerts));
                    break;
                }
            }
            match found {
                Some((address, router, alerts)) => {
                    state.router = Some(address);
                    state.status.router = Some(router);
                    state.status.alerts = alerts;
                }
                // It may have another address next time, or be bypassed.
                None => {
                    state.router = None;
                    state.status.router = None;
                    state.status.alerts.clear();
                }
            }
        }
        if let Some(address) = state.router.clone()
            && state.due("events", EVENTS)
            && let Some(reply) = ask(&self.http, &address, Ask::History).await
            && let Some(events) = read::events(&reply, "router", &state.names)
        {
            state.router_events = events;
        }
    }

    fn publish(&self, state: &State) {
        let view = View {
            status: state.status.clone(),
            outages: read::outage_rate(&state.dish_events),
            recovered: state.recovered.clone(),
        };
        self.view.send_if_modified(|current| {
            let changed = **current != view;
            if changed {
                *current = Arc::new(view);
            }
            changed
        });
    }

    /* -------------------------------------------------------------------- */
    /* Requests                                                             */
    /* -------------------------------------------------------------------- */

    /// Someone is looking, so look more often. Fails without a Starlink.
    async fn attend(&self) -> Result<tokio::sync::MutexGuard<'_, State>, ApiError> {
        let mut state = self.state.lock().await;
        if !state.found {
            return Err(ApiError::not_found("no Starlink dish answers here"));
        }
        if !state.is_watched() {
            // What there is may be half a minute old.
            state.due.clear();
            self.wake.notify_one();
        }
        state.watched = Some(Instant::now());
        Ok(state)
    }

    pub async fn history(&self, window: Window) -> Result<History, ApiError> {
        let state = self.attend().await?;
        let now = chrono::Utc::now().timestamp();
        Ok(match window {
            // The dish's own record, second by second.
            Window::Quarter => state.ring.history(),
            _ => state.store.history(window, now),
        })
    }

    pub async fn events(&self) -> Result<Vec<Event>, ApiError> {
        let state = self.attend().await?;
        let mut events = state.dish_events.clone();
        events.extend(state.router_events.iter().cloned());
        events.sort_by_key(|event| std::cmp::Reverse(event.at));
        let mut events = read::fold(events);
        events.truncate(MAX_EVENTS);
        Ok(events)
    }

    pub async fn network(&self) -> Result<Network, ApiError> {
        let (address, dish_known) = {
            let state = self.attend().await?;
            (state.router.clone(), state.found)
        };
        let address = address.filter(|_| dish_known).ok_or_else(|| {
            ApiError::unavailable("the Starlink router doesn't answer; it may be in bypass mode")
        })?;
        let (status, radios) = tokio::join!(
            ask(&self.http, &address, Ask::Status),
            ask(&self.http, &address, Ask::RadioStats),
        );
        let status =
            status.ok_or_else(|| ApiError::unavailable("the Starlink router isn't answering"))?;
        let mut state = self.state.lock().await;
        let mut network = read::network(&status, &mut state.rates);
        network.radios = radios.as_deref().map(read::radios).unwrap_or_default();
        Ok(network)
    }

    pub async fn sky(&self) -> Result<SkyMap, ApiError> {
        let (dish, mini) = {
            let state = self.attend().await?;
            let mini = state.status.model.starts_with("Mini");
            (with_port(&state.config.dish, DISH, DISH_PORT), mini)
        };
        let reply = ask(&self.http, &dish, Ask::ObstructionMap).await;
        reply
            .as_deref()
            .and_then(|reply| read::sky(reply, mini))
            .ok_or_else(|| ApiError::unavailable("the dish has no sky map yet"))
    }
}

/// Checks a typed address: a private one, with or without a port.
pub fn validate_address(input: &str) -> Result<String, ApiError> {
    let input = input.trim();
    if input.is_empty() {
        return Ok(String::new());
    }
    let host = input.rsplit_once(':').map_or(input, |(host, _)| host);
    let private = match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        _ => false,
    };
    let port = input.rsplit_once(':').map(|(_, port)| port.parse::<u16>());
    if !private || port.is_some_and(|port| port.is_err()) {
        return Err(ApiError::invalid(
            "type an address on your network, like 192.168.100.1",
        ));
    }
    Ok(input.to_string())
}

fn with_port(address: &str, usual: &str, port: u16) -> String {
    match address {
        "" => usual.to_string(),
        address if address.contains(':') => address.to_string(),
        address => format!("{address}:{port}"),
    }
}

/// Where the router may be: where it was told to be, this machine's gateway,
/// or the address it comes with.
fn router_addresses(configured: &str) -> Vec<String> {
    if !configured.is_empty() {
        return vec![with_port(configured, ROUTER, ROUTER_PORT)];
    }
    let mut addresses = Vec::new();
    if let Some(gateway) = gateway() {
        addresses.push(format!("{gateway}:{ROUTER_PORT}"));
    }
    if !addresses.iter().any(|address| address == ROUTER) {
        addresses.push(ROUTER.into());
    }
    addresses
}

fn gateway() -> Option<std::net::Ipv4Addr> {
    let routes = std::fs::read_to_string("/proc/net/route").ok()?;
    routes.lines().skip(1).find_map(|line| {
        let fields = line.split_whitespace().collect::<Vec<_>>();
        if *fields.get(1)? != "00000000" {
            return None;
        }
        let gateway = u32::from_str_radix(fields.get(2)?, 16).ok()?;
        let ip = std::net::Ipv4Addr::from(gateway.to_le_bytes());
        ip.is_private().then_some(ip)
    })
}

/// Reads one submessage of a reply.
fn part(reply: &[u8], field: u32) -> Option<Message<'_>> {
    let message = Message::parse(reply)?;
    message.has(field).then(|| message.message(field))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_local_addresses_are_asked() {
        assert_eq!(
            validate_address(" 192.168.100.1 ").unwrap(),
            "192.168.100.1"
        );
        assert_eq!(validate_address("10.0.0.1:9201").unwrap(), "10.0.0.1:9201");
        assert_eq!(validate_address("").unwrap(), "");
        for bad in [
            "8.8.8.8",
            "example.com",
            "192.168.1.1:x",
            "http://192.168.1.1",
        ] {
            assert!(validate_address(bad).is_err(), "{bad}");
        }
        assert_eq!(with_port("10.0.0.1", DISH, 9201), "10.0.0.1:9201");
        assert_eq!(with_port("", DISH, 9201), DISH);
    }
}
