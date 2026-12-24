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
mod servers;
mod starlink;
mod torrents;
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

pub use self::torrents::{parse_preference, preference_text};
use self::{
    app::{App, Outgoing, ReplyTo},
    servers::ServerJob,
};
use crate::{
    api::{ApiError, Machine, Payload, Request, Snapshot},
    client::{DaemonClient, Reply},
    daemon::AppContext,
    paths::AppPaths,
    servers::{Server, ServerBook, identify},
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const TICK: Duration = Duration::from_millis(250);

type Subscription = (Snapshot, mpsc::Receiver<Snapshot>);

/// Open the TUI on this machine's daemon, or on another server.
pub async fn run(app: Arc<AppContext>, server: Option<Server>) -> Result<()> {
    let mut terminal = TerminalGuard::enter()?;
    let now = Instant::now();
    let mut state = App::new(app.config.ui.show_details_by_default, now)
        .with_servers(ServerBook::load(&app.paths.servers_file));
    state.switched(server, now);
    event_loop(&mut terminal.terminal, &app.paths, state).await
}

/// What came of looking for servers.
enum ServerNews {
    Found(Vec<Machine>),
    Identified(Result<Server, ApiError>),
}

async fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<Stdout>>,
    paths: &AppPaths,
    mut app: App,
) -> Result<()> {
    let local = DaemonClient::new(&paths.socket_path, REQUEST_TIMEOUT);
    let client_for = |server: Option<Server>| match server {
        Some(server) => DaemonClient::remote(server, REQUEST_TIMEOUT),
        None => local.clone(),
    };
    let mut client = client_for(app.server().cloned());
    // Answers from a server that is no longer on screen are dropped.
    let mut generation = 0u64;
    let (replies_tx, mut replies) =
        mpsc::unbounded_channel::<(u64, ReplyTo, Result<Reply, ApiError>)>();
    let (news_tx, mut news) = mpsc::unbounded_channel::<ServerNews>();
    let mut events = EventStream::new();
    let mut connecting: Option<JoinHandle<Result<Subscription, ApiError>>> = None;
    let mut snapshots: Option<mpsc::Receiver<Snapshot>> = None;
    let mut tick = interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

    while !app.quitting() {
        for job in app.take_server_jobs() {
            let news_tx = news_tx.clone();
            match job {
                ServerJob::Find => {
                    let local = local.clone();
                    tokio::spawn(async move {
                        let found = match local.request(Request::FindMachines).await {
                            Ok(Reply {
                                payload: Some(Payload::Machines(machines)),
                                ..
                            }) => machines,
                            _ => Vec::new(),
                        };
                        let _ = news_tx.send(ServerNews::Found(found));
                    });
                }
                ServerJob::Add { address, name } => {
                    tokio::spawn(async move {
                        let result = identify(&address, &name).await;
                        let _ = news_tx.send(ServerNews::Identified(result));
                    });
                }
                ServerJob::Save(book) => {
                    if let Err(error) = book.save(&paths.servers_file) {
                        app.error(format!("could not save the servers: {error:#}"));
                    }
                }
                ServerJob::Open(server) => {
                    generation += 1;
                    client = client_for(server.clone());
                    snapshots = None;
                    if let Some(attempt) = connecting.take() {
                        attempt.abort();
                    }
                    app.switched(server, Instant::now());
                }
            }
        }
        for Outgoing { request, reply } in app.take_outgoing() {
            let (client, replies_tx) = (client.clone(), replies_tx.clone());
            tokio::spawn(async move {
                let result = client.request(request).await;
                let _ = replies_tx.send((generation, reply, result));
            });
        }
        terminal.draw(|frame| view::draw(frame, &app))?;

        tokio::select! {
            event = events.next() => match event {
                Some(Ok(event)) => app.on_event(event),
                Some(Err(error)) => return Err(error.into()),
                None => return Ok(()),
            },
            Some((sent, to, result)) = replies.recv() => if sent == generation {
                app.on_reply(to, result);
            },
            Some(news) = news.recv() => match news {
                ServerNews::Found(machines) => app.on_servers_found(machines),
                ServerNews::Identified(result) => app.on_server_identified(result),
            },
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
