//! The terminal UI: a thin async runtime around the pure `App` reducer.
//!
//! One `select!` loop multiplexes terminal input, the daemon's snapshot
//! subscription, finished requests, and a slow tick. Requests run as tasks
//! so the UI never waits on the daemon, and their failures come back as
//! messages to show, never as errors that end the program.

mod actions;
mod app;
mod connection;
mod forms;
mod input;
mod keys;
mod modal;
mod plan;
mod view;
mod widgets;

use std::{
    io::{self, Stdout},
    sync::Arc,
    time::{Duration, Instant},
};

use color_eyre::eyre::Result;
use crossterm::{
    event::{DisableBracketedPaste, EnableBracketedPaste, EventStream},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use futures::StreamExt;
use ratatui::{Terminal, backend::CrosstermBackend};
use tokio::{
    sync::mpsc,
    task::JoinHandle,
    time::{MissedTickBehavior, interval, timeout},
};

use self::app::{App, Outgoing, ReplyTo};
use crate::{
    api::{ApiError, Snapshot},
    client::{DaemonClient, Reply},
    daemon::AppContext,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_millis(250);

type Subscription = (Snapshot, mpsc::Receiver<Snapshot>);

pub async fn run(app: Arc<AppContext>) -> Result<()> {
    let mut terminal = TerminalGuard::enter()?;
    let client = DaemonClient::new(&app.paths.socket_path, REQUEST_TIMEOUT);
    let state = App::new(app.config.ui.show_details_by_default, Instant::now());
    event_loop(&mut terminal.terminal, client, state).await
}

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    client: DaemonClient,
    mut app: App,
) -> Result<()> {
    let (replies_tx, mut replies) = mpsc::unbounded_channel::<(ReplyTo, Result<Reply, ApiError>)>();
    let mut events = EventStream::new();
    let mut connecting: Option<JoinHandle<Result<Subscription, ApiError>>> = None;
    let mut snapshots: Option<mpsc::Receiver<Snapshot>> = None;
    let mut tick = interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

    while !app.quitting() {
        for Outgoing { request, reply } in app.take_outgoing() {
            let (client, replies_tx) = (client.clone(), replies_tx.clone());
            tokio::spawn(async move {
                let result = client.request(request).await;
                let _ = replies_tx.send((reply, result));
            });
        }
        terminal.draw(|frame| view::draw(frame, &app))?;

        tokio::select! {
            event = events.next() => match event {
                Some(Ok(event)) => app.on_event(event),
                Some(Err(error)) => return Err(error.into()),
                None => return Ok(()),
            },
            Some((to, result)) = replies.recv() => app.on_reply(to, result),
            attempt = finished(&mut connecting) => match attempt {
                Ok((snapshot, receiver)) => {
                    snapshots = Some(receiver);
                    app.on_snapshot(snapshot, Instant::now());
                }
                Err(error) => app.on_disconnect(error.message, Instant::now()),
            },
            snapshot = next_snapshot(&mut snapshots) => match snapshot {
                Some(snapshot) => app.on_snapshot(snapshot, Instant::now()),
                None => {
                    snapshots = None;
                    app.on_disconnect("lost the connection", Instant::now());
                }
            },
            _ = tick.tick() => {
                let now = Instant::now();
                app.on_tick(now);
                if app.conn.attempt_due(now) {
                    app.conn.attempt_started();
                    let client = client.clone();
                    connecting = Some(tokio::spawn(async move { connect(&client).await }));
                }
            }
        }
    }
    Ok(())
}

/// Subscribe and wait for the first snapshot, so a daemon that accepts the
/// connection but cannot talk to us (say, another version) reports why.
async fn connect(client: &DaemonClient) -> Result<Subscription, ApiError> {
    let mut receiver = client.subscribe().await?;
    match timeout(REQUEST_TIMEOUT, receiver.recv()).await {
        Ok(Some(snapshot)) => Ok((snapshot, receiver)),
        _ => Err(client
            .snapshot()
            .await
            .err()
            .unwrap_or_else(|| ApiError::unavailable("the daemon stopped sending updates"))),
    }
}

/// The connection attempt's result, once there is one.
async fn finished(
    attempt: &mut Option<JoinHandle<Result<Subscription, ApiError>>>,
) -> Result<Subscription, ApiError> {
    let Some(handle) = attempt.as_mut() else {
        return std::future::pending().await;
    };
    let result = handle.await;
    *attempt = None;
    result.unwrap_or_else(|error| Err(ApiError::unavailable(format!("connecting failed: {error}"))))
}

async fn next_snapshot(receiver: &mut Option<mpsc::Receiver<Snapshot>>) -> Option<Snapshot> {
    match receiver {
        Some(receiver) => receiver.recv().await,
        None => std::future::pending().await,
    }
}

/// Raw mode and the alternate screen, undone on drop and on panic.
struct TerminalGuard {
    terminal: Terminal<CrosstermBackend<Stdout>>,
}

impl TerminalGuard {
    fn enter() -> Result<Self> {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            restore();
            hook(info);
        }));
        enable_raw_mode()?;
        let guard = execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)
            .and_then(|()| Terminal::new(CrosstermBackend::new(io::stdout())))
            .map(|terminal| Self { terminal });
        if guard.is_err() {
            restore();
        }
        Ok(guard?)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore();
        let _ = self.terminal.show_cursor();
    }
}

fn restore() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen);
}
