//! The scriptable CLI: every subcommand except `ui`, `daemon`, and
//! `service` talks to the daemon over its socket.

use std::{
    collections::BTreeMap,
    io::{IsTerminal, Read},
    path::Path,
    time::{Duration, Instant},
};

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use chrono::{DateTime, Local};
use color_eyre::eyre::{Result, bail};
use serde_json::{Value, json};

use crate::{
    api::{
        AddDownload, ApiError, BatchTarget, DownloadItem, DownloadStatus, Machine, PairVia,
        Payload, QbtPatch, Request, RoutingPatch, ScheduleSync, SettingsPatch, Snapshot,
        StarlinkPatch, SyncDirection, TorrentDownloadSnapshot, TorrentStreamingPatch, WebUiPatch,
        WebUiSnapshot, WebhookPatch, WeekdaySchedule,
    },
    cli::*,
    client::DaemonClient,
    eta::{ALL, Forecast, Plan},
    paths::AppPaths,
    qbt::model::{
        LabelChange, PreferenceGroup, QbtLink, QbtLogin, Torrent, TorrentAction, TorrentOptions,
    },
    routing::{self, RoutingRule},
    servers::{self, Server, ServerBook},
    starlink::{model as star, words},
    state::{Limit, SpeedMode, TorrentStreamingMode},
    tui::{parse_preference, preference_text},
    units,
    web::pairing,
    webhook::PingMode,
};

const API_VERSION: &str = "2";

pub fn is_control_command(command: &Commands) -> bool {
    !matches!(
        command,
        Commands::Ui | Commands::Daemon | Commands::Service { .. }
    )
}

/// Print the failure in the requested format and return the exit code.
pub fn report_error(cli: &Cli, error: &color_eyre::Report) -> i32 {
    let error = ApiError::from_report(error);
    if output_format(cli) == OutputFormat::Human {
        eprintln!("ariatui: {}", error.message);
    } else {
        let body = json!({
            "api_version": API_VERSION,
            "ok": false,
            "error": {
                "code": error.code,
                "message": error.message,
                "retryable": error.code.retryable(),
            },
        });
        println!("{body}");
    }
    error.code.exit_code()
}

fn output_format(cli: &Cli) -> OutputFormat {
    if cli.json {
        return OutputFormat::Json;
    }
    cli.format.unwrap_or(if std::io::stdout().is_terminal() {
        OutputFormat::Human
    } else {
        OutputFormat::Json
    })
}

struct Ctl {
    client: DaemonClient,
    format: OutputFormat,
}

impl Ctl {
    fn emit(&self, command: &str, data: Value, human: impl FnOnce() -> String) -> Result<()> {
        let envelope =
            || json!({ "api_version": API_VERSION, "ok": true, "command": command, "data": data });
        match self.format {
            OutputFormat::Human => println!("{}", human()),
            OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&envelope())?),
            OutputFormat::Jsonl => println!("{}", envelope()),
            OutputFormat::Tsv => print_tsv(&data),
        }
        Ok(())
    }

    /// A typed folder as the daemon should see it. On another server only
    /// that server knows what `~` is.
    fn folder(&self, input: &str) -> Result<String> {
        match self.client.socket() {
            Some(_) => absolute_path(input),
            None => Ok(input.trim().to_string()),
        }
    }

    async fn snapshot(&self) -> Result<Snapshot> {
        Ok(self.client.snapshot().await?)
    }

    async fn send(&self, request: Request) -> Result<crate::client::Reply> {
        Ok(self.client.request(request).await?)
    }

    /// Apply a change and print a confirmation.
    async fn apply(&self, request: Request, message: &str) -> Result<()> {
        self.send(request).await?;
        self.emit("mutation", json!({ "applied": true }), || message.into())
    }

    async fn settings(&self, patch: SettingsPatch, message: &str) -> Result<()> {
        self.apply(Request::UpdateSettings(patch), message).await
    }

    /// Run a request against one selected download.
    async fn on_download(
        &self,
        selector: &Selector,
        make: impl FnOnce(String) -> Request,
        verb: &str,
    ) -> Result<()> {
        let snapshot = self.snapshot().await?;
        let item = select(&snapshot, selector)?;
        let (gid, name) = (item.gid.clone(), item.name.clone());
        let reply = self.send(make(gid.clone())).await?;
        let download = reply.snapshot.as_ref().and_then(|s| s.find(&gid)).cloned();
        self.emit(
            "download.update",
            json!({ "gid": gid, "name": name, "action": verb, "download": download }),
            || format!("{name} ({gid}) {verb}."),
        )
    }
}

pub async fn run(cli: &Cli, paths: &AppPaths, command: Commands) -> Result<()> {
    let wait = parse_duration(&cli.timeout)?;
    let socket = cli.socket.as_ref().unwrap_or(&paths.socket_path);
    let ctl = Ctl {
        client: match &cli.server {
            Some(input) => DaemonClient::remote(find_server(paths, input).await?, wait),
            None => DaemonClient::new(socket, wait),
        },
        format: output_format(cli),
    };
    match command {
        Commands::Status { watch, interval } => {
            let interval = parse_duration(&interval)?;
            loop {
                let snapshot = ctl.snapshot().await?;
                ctl.emit("status", status_json(&snapshot), || human_status(&snapshot))?;
                if !watch {
                    return Ok(());
                }
                tokio::time::sleep(interval).await;
            }
        }
        Commands::Doctor => doctor(&ctl, paths).await,
        Commands::Capabilities => ctl.emit("capabilities", capabilities(), || {
            "Run with --json for the machine-readable description.".into()
        }),
        Commands::Events { count } => events(&ctl, count).await,
        Commands::Batch {
            file,
            stop_on_error,
        } => batch(&ctl, &file, stop_on_error).await,
        Commands::Api { request } => {
            let request: Request = serde_json::from_str(&request)
                .map_err(|error| ApiError::invalid(format!("not an API request: {error}")))?;
            let reply = ctl.send(request).await?;
            ctl.emit(
                "api",
                json!({ "payload": reply.payload, "snapshot": reply.snapshot }),
                || "Request completed.".into(),
            )
        }
        Commands::Download { command } => download(&ctl, command).await,
        Commands::Queue { command } => queue(&ctl, command).await,
        Commands::History { command } => history(&ctl, command).await,
        Commands::Speed { command } => speed(&ctl, command).await,
        Commands::Schedule { command } => schedule(&ctl, command).await,
        Commands::Route { command } => route(&ctl, command).await,
        Commands::Torrent { command } => torrent(&ctl, command).await,
        Commands::Qbittorrent { command } => qbittorrent(&ctl, command).await,
        Commands::Starlink { command } => starlink(&ctl, command).await,
        Commands::Web { command } => web(&ctl, command).await,
        Commands::Webhook { command } => webhook(&ctl, command).await,
        Commands::Server { command } => server(&ctl, paths, command).await,
        Commands::Ui | Commands::Daemon | Commands::Service { .. } => {
            unreachable!("not a control command")
        }
    }
}

/// The server a name or address stands for.
pub async fn find_server(paths: &AppPaths, input: &str) -> Result<Server> {
    let book = ServerBook::load(&paths.servers_file);
    match book.find(input) {
        Some(server) => Ok(server.clone()),
        None => Ok(servers::identify(input, "").await?),
    }
}

async fn server(ctl: &Ctl, paths: &AppPaths, command: ServerCommands) -> Result<()> {
    let mut book = ServerBook::load(&paths.servers_file);
    match command {
        ServerCommands::List => {
            // Without a daemon here there are still the saved ones.
            let found = match ctl.client.request(Request::FindMachines).await {
                Ok(reply) => match reply.payload {
                    Some(Payload::Machines(machines)) => machines,
                    _ => Vec::new(),
                },
                Err(_) => Vec::new(),
            };
            let new = found
                .iter()
                .filter(|machine| {
                    !book
                        .servers
                        .iter()
                        .any(|server| server.device_id == machine.device_id)
                })
                .collect::<Vec<_>>();
            let data = json!({ "servers": book.servers, "found": new });
            ctl.emit("server.list", data, || {
                let mut lines = Vec::new();
                for server in &book.servers {
                    lines.push(format!("{:<24} {}", server.name, server.url));
                }
                for machine in &new {
                    lines.push(format!(
                        "{:<24} {}  (found; not saved)",
                        machine.name, machine.url
                    ));
                }
                if lines.is_empty() {
                    lines.push("No other servers. Add one with `ariatui server add`.".into());
                }
                lines.join("\n")
            })
        }
        ServerCommands::Add { address, name } => {
            let server = servers::identify(&address, &name).await?;
            book.add(server.clone());
            book.save(&paths.servers_file)?;
            ctl.emit("server.add", serde_json::to_value(&server)?, || {
                format!(
                    "Saved {name}. Manage it with `ariatui --server {name}`, or press M in the TUI.",
                    name = server.name
                )
            })
        }
        ServerCommands::Remove { name } => {
            if !book.remove(&name) {
                bail!(ApiError::not_found(format!("no server is called '{name}'")));
            }
            book.save(&paths.servers_file)?;
            ctl.emit("server.remove", json!({ "name": name }), || {
                format!("Removed {name}.")
            })
        }
    }
}

async fn doctor(ctl: &Ctl, paths: &AppPaths) -> Result<()> {
    let place = ctl.client.place();
    let probe = ctl.client.snapshot().await;
    let data = json!({
        "socket": place,
        "socket_exists": ctl.client.socket().is_none_or(Path::exists),
        "config_path": paths.config_file,
        "state_path": paths.state_file,
        "daemon_reachable": probe.is_ok(),
        "error": probe.as_ref().err().map(|error| &error.message),
        "aria2": probe.as_ref().ok().map(|s| &s.aria2),
        "warnings": probe.as_ref().ok().map(|s| &s.warnings),
    });
    ctl.emit("doctor", data, || match &probe {
        Ok(snapshot) => format!(
            "OK    daemon reachable at {}\n{}    aria2 is {:?}{}\nWarnings: {}",
            place,
            if snapshot.aria2.last_error.is_some() {
                "WARN"
            } else {
                "OK  "
            },
            snapshot.aria2.lifecycle,
            snapshot
                .aria2
                .last_error
                .as_ref()
                .map(|error| format!(" ({error})"))
                .unwrap_or_default(),
            join_or_none(&snapshot.warnings),
        ),
        Err(error) => format!("FAIL  {}\nChecked: {}", error.message, place),
    })
}

/// Emit one event per download change, following the daemon's live stream.
async fn events(ctl: &Ctl, count: Option<usize>) -> Result<()> {
    let format = match ctl.format {
        OutputFormat::Json => OutputFormat::Jsonl,
        other => other,
    };
    let ctl = Ctl {
        client: ctl.client.clone(),
        format,
    };
    let mut stream = ctl.client.subscribe().await?;
    let mut previous: Option<Snapshot> = None;
    let mut emitted = 0;
    while let Some(next) = stream.recv().await {
        if let Some(previous) = &previous {
            for item in next.current_downloads.iter().chain(&next.history_downloads) {
                let old = previous.find(&item.gid);
                if old == Some(item) {
                    continue;
                }
                let kind = match (old, item.status) {
                    (None, _) => "download.added",
                    (Some(old), status) if old.status == status => continue,
                    (_, DownloadStatus::Complete) => "download.completed",
                    (_, DownloadStatus::Error) => "download.failed",
                    _ => "download.status",
                };
                ctl.emit(
                    "events",
                    json!({ "type": kind, "at": chrono::Utc::now().to_rfc3339(), "download": item }),
                    || format!("{kind}: {} ({}) {}", item.name, item.gid, item.status),
                )?;
                emitted += 1;
                if count.is_some_and(|limit| emitted >= limit) {
                    return Ok(());
                }
            }
        }
        previous = Some(next);
    }
    bail!(ApiError::unavailable("the daemon closed the event stream"))
}

async fn batch(ctl: &Ctl, file: &Path, stop_on_error: bool) -> Result<()> {
    let contents = if file == Path::new("-") {
        let mut input = String::new();
        std::io::stdin().read_to_string(&mut input)?;
        input
    } else {
        std::fs::read_to_string(file)?
    };
    let requests: Vec<Request> = serde_json::from_str(&contents).map_err(|error| {
        ApiError::invalid(format!(
            "batch input must be a JSON array of API requests: {error}"
        ))
    })?;
    let mut results = Vec::with_capacity(requests.len());
    let mut failures = 0;
    for (index, request) in requests.into_iter().enumerate() {
        match ctl.client.request(request).await {
            Ok(reply) => {
                results.push(json!({ "index": index, "ok": true, "payload": reply.payload }))
            }
            Err(error) => {
                failures += 1;
                results.push(json!({ "index": index, "ok": false, "error": error }));
                if stop_on_error {
                    break;
                }
            }
        }
    }
    ctl.emit(
        "batch",
        json!({ "results": results, "failures": failures }),
        || format!("Batch finished with {failures} failure(s)."),
    )?;
    if failures > 0 {
        bail!(ApiError::invalid(format!(
            "{failures} batch request(s) failed"
        )));
    }
    Ok(())
}

/* ------------------------------------------------------------------------ */
/* Downloads                                                                */
/* ------------------------------------------------------------------------ */

/// A priority per file of a torrent that isn't added yet, keeping only some.
async fn only_files(ctl: &Ctl, source: &str, wanted: &[usize]) -> Result<Vec<u8>> {
    let request = Request::InspectTorrent {
        url: source.to_string(),
        file: None,
    };
    let Some(Payload::TorrentMeta(meta)) = ctl.send(request).await?.payload else {
        bail!("the daemon did not read the torrent");
    };
    if let Some(index) = wanted.iter().find(|index| **index >= meta.files.len()) {
        bail!(ApiError::invalid(format!(
            "the torrent has no file {index}"
        )));
    }
    let keep = |index| u8::from(wanted.contains(&index));
    Ok((0..meta.files.len()).map(keep).collect())
}

async fn download(ctl: &Ctl, command: DownloadCommands) -> Result<()> {
    match command {
        DownloadCommands::Add(args) => {
            let mut torrent = TorrentOptions {
                to: args.to,
                category: args.category.clone(),
                tags: args.tags.clone(),
                sequential: args.sequential,
                ..Default::default()
            };
            if !args.files.is_empty() {
                torrent.file_priorities = Some(only_files(ctl, &args.url, &args.files).await?);
            }
            let add = AddDownload {
                options: aria2_options(&args)?,
                url: args.url,
                filename: args.output_name,
                directory: args.dir.as_deref().map(|dir| ctl.folder(dir)).transpose()?,
                batch: args.batch,
                paused: args.paused,
                idempotency_key: args.idempotency_key,
                torrent_file: None,
                torrent,
            };
            if args.dry_run {
                return ctl.emit(
                    "download.add",
                    json!({ "dry_run": true, "request": add }),
                    || "The request is valid (dry run; nothing added).".into(),
                );
            }
            let reply = ctl.send(Request::AddDownload(add)).await?;
            let Some(Payload::Added(added)) = reply.payload else {
                bail!("the daemon did not confirm the download");
            };
            ctl.emit("download.add", serde_json::to_value(&added)?, || {
                let verb = if added.created {
                    "Added"
                } else {
                    "Already added:"
                };
                format!(
                    "{verb} {} ({}) → {}",
                    added.name, added.gid, added.directory
                )
            })
        }
        DownloadCommands::Forecast { gid } => forecast(ctl, gid).await,
        DownloadCommands::Resolve { url } => {
            let reply = ctl.send(Request::ResolveUrl { url }).await?;
            let Some(Payload::Resolved(resolved)) = reply.payload else {
                bail!("the daemon did not resolve the link");
            };
            ctl.emit("download.resolve", serde_json::to_value(&resolved)?, || {
                let mut lines = vec![format!("{:?} link", resolved.kind)];
                if let Some(bytes) = resolved.total_bytes {
                    lines.push(format!("Size: {}", units::format_bytes(bytes)));
                }
                for candidate in &resolved.candidates {
                    lines.push(format!("Name ({:?}): {}", candidate.source, candidate.name));
                }
                lines.extend(resolved.warning.clone());
                lines.join("\n")
            })
        }
        DownloadCommands::List(args) => {
            let snapshot = ctl.snapshot().await?;
            emit_items(ctl, "download.list", filter(&unfinished(&snapshot), &args))
        }
        DownloadCommands::Show(selector) => {
            let snapshot = ctl.snapshot().await?;
            let item = select(&snapshot, &selector)?;
            ctl.emit("download.show", serde_json::to_value(&item)?, || {
                human_item(&item)
            })
        }
        DownloadCommands::Files(selector) => files(ctl, &selector).await,
        DownloadCommands::Pause { selector, force } => {
            ctl.on_download(&selector, |gid| Request::Pause { gid, force }, "paused")
                .await
        }
        DownloadCommands::Resume(selector) => {
            ctl.on_download(&selector, |gid| Request::Resume { gid }, "resumed")
                .await
        }
        DownloadCommands::Cancel {
            selector,
            delete_files,
            yes,
        } => {
            if delete_files && !yes {
                bail!(ApiError::invalid("--delete-files needs --yes"));
            }
            let verb = if delete_files {
                "cancelled and its files deleted"
            } else {
                "cancelled; partial files kept"
            };
            ctl.on_download(&selector, |gid| Request::Cancel { gid, delete_files }, verb)
                .await
        }
        DownloadCommands::Wait {
            selector,
            until,
            wait_timeout,
        } => wait(ctl, &selector, &until, parse_duration(&wait_timeout)?).await,
        DownloadCommands::Move { selector, offset } => {
            ctl.on_download(
                &selector,
                |gid| Request::MoveDownload { gid, offset },
                "moved",
            )
            .await
        }
        DownloadCommands::Batch { selector, batch } => {
            let verb = match batch {
                Some(batch) => format!("moved to batch {batch}"),
                None => "unassigned from its batch".into(),
            };
            ctl.on_download(&selector, |gid| Request::SetBatch { gid, batch }, &verb)
                .await
        }
    }
}

fn aria2_options(args: &AddArgs) -> Result<BTreeMap<String, String>> {
    let mut options = BTreeMap::new();
    if let Some(header) = args.headers.iter().find(|header| !header.contains(':')) {
        bail!(ApiError::invalid(format!(
            "header '{header}' must look like 'Name: value'"
        )));
    }
    if !args.headers.is_empty() {
        options.insert("header".into(), args.headers.join("\n"));
    }
    let mut set = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            options.insert(key.into(), value);
        }
    };
    set("referer", args.referer.clone());
    set("user-agent", args.user_agent.clone());
    set("checksum", args.checksum.clone());
    set(
        "max-connection-per-server",
        args.connections.map(|v| v.to_string()),
    );
    set("split", args.split.map(|v| v.to_string()));
    if let Some(limit) = &args.max_download_limit {
        set(
            "max-download-limit",
            Some(Limit::parse(limit)?.bps().unwrap_or(0).to_string()),
        );
    }
    for option in &args.aria2_options {
        let (key, value) = option
            .split_once('=')
            .ok_or_else(|| ApiError::invalid(format!("'{option}' must look like KEY=VALUE")))?;
        if options.insert(key.into(), value.into()).is_some() {
            bail!(ApiError::invalid(format!(
                "aria2 option '{key}' is given twice"
            )));
        }
    }
    Ok(options)
}

async fn files(ctl: &Ctl, selector: &Selector) -> Result<()> {
    let snapshot = ctl.snapshot().await?;
    let item = select(&snapshot, selector)?;
    match snapshot
        .torrents
        .downloads
        .iter()
        .find(|t| t.gid == item.gid)
    {
        Some(torrent) => ctl.emit(
            "download.files",
            serde_json::to_value(&torrent.files)?,
            || {
                torrent
                    .files
                    .iter()
                    .map(|file| {
                        let state = if file.included {
                            "included"
                        } else {
                            "skipped "
                        };
                        format!(
                            "{state}  {:>10}  {}",
                            units::format_bytes(file.length),
                            file.name
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            },
        ),
        None => ctl.emit(
            "download.files",
            json!([{ "path": item.primary_path, "total_bytes": item.total_bytes }]),
            || {
                item.primary_path
                    .clone()
                    .unwrap_or_else(|| "No file path yet.".into())
            },
        ),
    }
}

async fn wait(ctl: &Ctl, selector: &Selector, until: &str, max: Duration) -> Result<()> {
    let wanted = until
        .split(',')
        .map(|status| status.trim().to_ascii_lowercase())
        .collect::<Vec<_>>();
    let started = Instant::now();
    let mut stream = ctl.client.subscribe().await?;
    loop {
        let next = tokio::time::timeout(max.saturating_sub(started.elapsed()), stream.recv()).await;
        let snapshot = match next {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => bail!(ApiError::unavailable("the daemon went away while waiting")),
            Err(_) => bail!(ApiError::unavailable(format!(
                "timed out after {max:?} waiting for the download"
            ))),
        };
        let item = select(&snapshot, selector)?;
        if wanted.iter().any(|status| status == item.status.as_str()) {
            return ctl.emit("download.wait", serde_json::to_value(&item)?, || {
                human_item(&item)
            });
        }
    }
}

async fn queue(ctl: &Ctl, command: QueueCommands) -> Result<()> {
    match command {
        QueueCommands::List => {
            let snapshot = ctl.snapshot().await?;
            ctl.emit("queue.list", serde_json::to_value(&snapshot.queue)?, || {
                let mut lines = vec![format!(
                    "{} slot(s); batch in play: {}",
                    snapshot.queue.slots,
                    snapshot
                        .queue
                        .active_batch
                        .map_or_else(|| "none".into(), |batch| batch.to_string())
                )];
                for batch in &snapshot.queue.batches {
                    lines.push(format!(
                        "batch {:>10}: {} running, {} waiting, {} paused, {} held",
                        batch.target.to_string(),
                        batch.running,
                        batch.waiting,
                        batch.paused,
                        batch.held
                    ));
                }
                lines.join("\n")
            })
        }
        QueueCommands::Pause => ctl.apply(Request::PauseAll, "Everything paused.").await,
        QueueCommands::Resume => ctl.apply(Request::ResumeAll, "Everything resumed.").await,
        QueueCommands::Slots { slots } => {
            let patch = SettingsPatch {
                queue_slots: Some(slots),
                ..Default::default()
            };
            ctl.settings(patch, &format!("{slots} download(s) now run at once."))
                .await
        }
        QueueCommands::Hold { batch } => {
            let target = BatchTarget::of(batch);
            ctl.apply(
                Request::HoldBatch { target },
                &format!("Batch {target} held."),
            )
            .await
        }
        QueueCommands::Start { batch } => {
            let target = BatchTarget::of(batch);
            ctl.apply(
                Request::StartBatch { target },
                &format!("Batch {target} started."),
            )
            .await
        }
    }
}

async fn history(ctl: &Ctl, command: HistoryCommands) -> Result<()> {
    match command {
        HistoryCommands::List(args) => {
            let snapshot = ctl.snapshot().await?;
            emit_items(
                ctl,
                "history.list",
                filter(&snapshot.history_downloads, &args),
            )
        }
        HistoryCommands::Show(selector) => {
            let snapshot = ctl.snapshot().await?;
            let history = Snapshot {
                history_downloads: snapshot.history_downloads.clone(),
                ..Default::default()
            };
            let item = select(&history, &selector)?;
            ctl.emit("history.show", serde_json::to_value(&item)?, || {
                human_item(&item)
            })
        }
        HistoryCommands::Remove(selector) => {
            ctl.on_download(
                &selector,
                |gid| Request::RemoveHistory { gid },
                "removed from history",
            )
            .await
        }
        HistoryCommands::Purge { yes } => {
            if !yes {
                bail!(ApiError::invalid("purging history needs --yes"));
            }
            ctl.apply(Request::PurgeHistory, "History purged.").await
        }
    }
}

/* ------------------------------------------------------------------------ */
/* Speed and schedule                                                       */
/* ------------------------------------------------------------------------ */

async fn speed(ctl: &Ctl, command: SpeedCommands) -> Result<()> {
    match command {
        SpeedCommands::Show => {
            let scheduler = ctl.snapshot().await?.scheduler;
            ctl.emit("speed.show", serde_json::to_value(&scheduler)?, || {
                format!(
                    "Mode: {:?}\nLimit now: {}\nManual limit: {}\nNext change: {}",
                    scheduler.mode,
                    limit_text(scheduler.effective_limit_bps),
                    limit_text(scheduler.manual_limit_bps),
                    scheduler.next_change_at_local
                )
            })
        }
        SpeedCommands::Set { limit } => {
            let limit = Limit::parse(&limit)?;
            let patch = SettingsPatch {
                manual_limit: Some(limit),
                mode: Some(SpeedMode::Manual),
                ..Default::default()
            };
            ctl.settings(
                patch,
                &format!("Manual limit set to {}.", limit_text(limit.bps())),
            )
            .await
        }
        SpeedCommands::Mode { mode } => {
            let mode = match mode {
                ModeArg::Manual => SpeedMode::Manual,
                ModeArg::Scheduled => SpeedMode::Scheduled,
            };
            let patch = SettingsPatch {
                mode: Some(mode),
                ..Default::default()
            };
            ctl.settings(patch, &format!("Speed mode is now {mode:?}."))
                .await
        }
        SpeedCommands::Usual { limit } => {
            let patch = SettingsPatch {
                usual_internet_speed: Some(Limit::parse(&limit)?),
                ..Default::default()
            };
            ctl.settings(patch, "Usual Internet speed updated.").await
        }
    }
}

async fn schedule(ctl: &Ctl, command: ScheduleCommands) -> Result<()> {
    let scheduler = ctl.snapshot().await?.scheduler;
    let day_plan = |day: Option<WeekdayArg>| -> Vec<Option<u64>> {
        match day {
            Some(day) => scheduler.weekly_limits_bps.get(day.index()).cloned(),
            None => Some(scheduler.daily_limits_bps.clone()),
        }
        .filter(|plan| plan.len() == 24)
        .unwrap_or_else(|| vec![None; 24])
    };
    let save_day = |day: Option<WeekdayArg>, limits: Vec<Option<u64>>| {
        let limits = limits.into_iter().map(Limit::from_bps).collect();
        match day {
            Some(day) => SettingsPatch {
                weekday_schedule: Some(WeekdaySchedule {
                    weekday: day.index() as u8,
                    limits,
                }),
                ..Default::default()
            },
            None => SettingsPatch {
                daily_schedule: Some(limits),
                ..Default::default()
            },
        }
    };
    match command {
        ScheduleCommands::Show { day } => {
            let limits = day_plan(day);
            ctl.emit(
                "schedule.show",
                json!({
                    "limits_bps": limits,
                    "per_day": scheduler.per_day,
                    "weekly_limits_bps": scheduler.weekly_limits_bps,
                    "source": scheduler.source,
                }),
                || {
                    let plan = if scheduler.per_day {
                        "per day"
                    } else {
                        "every day"
                    };
                    let source = scheduler.source.as_ref().map_or_else(String::new, |s| {
                        let problem = s.error.as_ref().map(|e| format!(" ({e})"));
                        format!(" · in sync with {}{}", s.name, problem.unwrap_or_default())
                    });
                    let hours = limits
                        .iter()
                        .enumerate()
                        .map(|(hour, limit)| format!("{hour:02}:00  {}", limit_text(*limit)))
                        .collect::<Vec<_>>();
                    format!("Plan: {plan}{source}\n{}", hours.join("\n"))
                },
            )
        }
        ScheduleCommands::Set { limits, day } => {
            let limits = limits
                .iter()
                .map(|value| Limit::parse(value).map(Limit::bps))
                .collect::<Result<Vec<_>>>()?;
            ctl.settings(save_day(day, limits), "Schedule replaced.")
                .await
        }
        ScheduleCommands::SetRange {
            from,
            to,
            limit,
            day,
        } => {
            if from > 23 || to > 23 {
                bail!(ApiError::invalid("hours must be between 0 and 23"));
            }
            let mut limits = day_plan(day);
            let value = Limit::parse(&limit)?.bps();
            let mut hour = from;
            loop {
                limits[usize::from(hour)] = value;
                hour = (hour + 1) % 24;
                if hour == to {
                    break;
                }
            }
            ctl.settings(save_day(day, limits), "Schedule range updated.")
                .await
        }
        ScheduleCommands::Clear { day } => {
            ctl.settings(
                save_day(day, vec![None; 24]),
                "Schedule cleared to unlimited.",
            )
            .await
        }
        ScheduleCommands::PerDay { state } => {
            let patch = SettingsPatch {
                schedule_per_day: Some(state.on()),
                ..Default::default()
            };
            let message = if state.on() {
                "Each weekday now follows its own plan."
            } else {
                "Every day now follows the same plan."
            };
            ctl.settings(patch, message).await
        }
        ScheduleCommands::Machines => {
            let reply = ctl.send(Request::FindMachines).await?;
            let Some(Payload::Machines(machines)) = reply.payload else {
                bail!(ApiError::unavailable("the daemon sent no list of machines"));
            };
            ctl.emit("schedule.machines", json!(machines), || {
                if machines.is_empty() {
                    return "No other AriaTUI machines found on your tailnet.".into();
                }
                let source = scheduler.source.as_ref().map(|s| s.device_id.as_str());
                let line = |machine: &Machine| {
                    let note = if source == Some(&machine.device_id) {
                        "  (this machine follows it)"
                    } else if machine.follows_this {
                        "  (follows this machine)"
                    } else {
                        ""
                    };
                    format!("{}{note}", machine.name)
                };
                machines.iter().map(line).collect::<Vec<_>>().join("\n")
            })
        }
        ScheduleCommands::Pull { machine, keep } => {
            let message = match keep {
                true => format!("This machine now follows {machine}'s schedule."),
                false => format!("Copied the schedule from {machine}."),
            };
            let sync = ScheduleSync {
                machine,
                direction: SyncDirection::Pull,
                keep,
            };
            ctl.apply(Request::SyncSchedule(sync), &message).await
        }
        ScheduleCommands::Push { machine, keep } => {
            let message = match keep {
                true => format!("{machine} now follows this machine's schedule."),
                false => format!("Copied the schedule to {machine}."),
            };
            let sync = ScheduleSync {
                machine,
                direction: SyncDirection::Push,
                keep,
            };
            ctl.apply(Request::SyncSchedule(sync), &message).await
        }
        ScheduleCommands::Unsync => {
            ctl.apply(
                Request::StopScheduleSync,
                "The schedule is this machine's own again.",
            )
            .await
        }
        ScheduleCommands::Copy { from, to } => {
            let mut week = (0..7)
                .map(|day| {
                    scheduler
                        .weekly_limits_bps
                        .get(day)
                        .cloned()
                        .unwrap_or_else(|| scheduler.daily_limits_bps.clone())
                })
                .collect::<Vec<_>>();
            for day in to {
                week[day.index()] = week[from.index()].clone();
            }
            let patch = SettingsPatch {
                weekly_schedule: Some(
                    week.into_iter()
                        .map(|day| day.into_iter().map(Limit::from_bps).collect())
                        .collect(),
                ),
                ..Default::default()
            };
            ctl.settings(patch, "Schedule copied.").await
        }
    }
}

/* ------------------------------------------------------------------------ */
/* Settings                                                                 */
/* ------------------------------------------------------------------------ */

async fn route(ctl: &Ctl, command: RouteCommands) -> Result<()> {
    let routing = ctl.snapshot().await?.routing;
    let mut default = routing.default_download_dir.clone();
    let mut rules = routing.rules.clone();
    let check = |index: usize, rules: &[RoutingRule]| -> Result<()> {
        if index >= rules.len() {
            bail!(ApiError::not_found(format!("there is no rule {index}")));
        }
        Ok(())
    };
    let message = match command {
        RouteCommands::List => {
            return ctl.emit("route.list", serde_json::to_value(&routing)?, || {
                let mut lines = routing
                    .rules
                    .iter()
                    .enumerate()
                    .map(|(index, rule)| format!("{index}: {} → {}", rule.pattern, rule.directory))
                    .collect::<Vec<_>>();
                lines.push(format!("otherwise → {}", routing.default_download_dir));
                lines.join("\n")
            });
        }
        RouteCommands::Test { filename } => {
            let matched = routing::route(&default, &rules, &filename);
            return ctl.emit(
                "route.test",
                json!({ "filename": filename, "rule": matched.rule, "directory": matched.directory }),
                || match matched.rule {
                    Some(index) => format!("Rule {index} → {}", matched.directory.display()),
                    None => format!("Default folder → {}", matched.directory.display()),
                },
            );
        }
        RouteCommands::SetDefault { directory } => {
            default = absolute_path(&directory)?;
            "Default folder updated."
        }
        RouteCommands::Add {
            pattern,
            directory,
            before,
        } => {
            let at = before.unwrap_or(rules.len()).min(rules.len());
            rules.insert(
                at,
                RoutingRule {
                    pattern,
                    directory: absolute_path(&directory)?,
                },
            );
            "Rule added."
        }
        RouteCommands::Update {
            index,
            pattern,
            directory,
        } => {
            check(index, &rules)?;
            if let Some(pattern) = pattern {
                rules[index].pattern = pattern;
            }
            if let Some(directory) = directory {
                rules[index].directory = absolute_path(&directory)?;
            }
            "Rule updated."
        }
        RouteCommands::Remove { index } => {
            check(index, &rules)?;
            rules.remove(index);
            "Rule removed."
        }
        RouteCommands::Move { index, offset } => {
            check(index, &rules)?;
            let target = (index as i64 + i64::from(offset)).clamp(0, rules.len() as i64 - 1);
            let rule = rules.remove(index);
            rules.insert(target as usize, rule);
            "Rule moved."
        }
    };
    let patch = SettingsPatch {
        routing: Some(RoutingPatch {
            default_download_dir: default,
            rules,
        }),
        ..Default::default()
    };
    ctl.settings(patch, message).await
}

/// The hashes of torrents given by name, by the start of a hash, or as `all`.
fn hashes(snapshot: &Snapshot, wanted: &[String]) -> Result<Vec<String>> {
    if wanted == ["all"] {
        return Ok(vec!["all".into()]);
    }
    let mut found = Vec::new();
    for text in wanted {
        let text = crate::qbt::model::hash_of(text).unwrap_or(text);
        let exact = |torrent: &&Torrent| torrent.name == *text || torrent.hash == *text;
        let start = |torrent: &&Torrent| {
            text.len() >= 4 && torrent.hash.starts_with(&text.to_ascii_lowercase())
        };
        let torrents = || snapshot.qbt_torrents.iter();
        let mut matches = torrents().filter(exact).collect::<Vec<_>>();
        if matches.is_empty() {
            matches = torrents().filter(start).collect();
        }
        match matches.as_slice() {
            [torrent] => found.push(torrent.hash.clone()),
            [] => bail!(ApiError::not_found(format!("no torrent matches '{text}'"))),
            _ => bail!(ApiError::invalid(format!(
                "several torrents match '{text}'; use the hash"
            ))),
        }
    }
    Ok(found)
}

fn human_torrent(torrent: &Torrent) -> String {
    let speed = match (torrent.download_speed_bps, torrent.upload_speed_bps) {
        (0, 0) => String::new(),
        (0, up) => format!("  ↑ {}", units::format_bytes_per_sec(up)),
        (down, _) => format!(
            "  ↓ {}  {}",
            units::format_bytes_per_sec(down),
            units::format_eta(torrent.eta_seconds)
        ),
    };
    format!(
        "{}  {:<13} {:>4} {:>10}  {}{speed}",
        &torrent.hash[..8.min(torrent.hash.len())],
        torrent.state.label(),
        units::format_percent(torrent.progress()),
        units::format_bytes(torrent.total_bytes),
        torrent.name,
    )
}

/// `global`, `none`, or a number, the way qBittorrent wants it.
fn seed_limit(text: &str) -> Result<f64> {
    match text {
        "global" => Ok(-2.0),
        "none" | "unlimited" => Ok(-1.0),
        text => match text.parse::<f64>() {
            Ok(number) if number >= 0.0 => Ok(number),
            _ => bail!(ApiError::invalid("use a number, none, or global")),
        },
    }
}

async fn on_torrents(
    ctl: &Ctl,
    snapshot: &Snapshot,
    wanted: &[String],
    action: TorrentAction,
    verb: &str,
) -> Result<()> {
    let hashes = hashes(snapshot, wanted)?;
    ctl.send(Request::Torrents {
        hashes: hashes.clone(),
        action,
    })
    .await?;
    ctl.emit(
        "torrent.update",
        json!({ "hashes": hashes }),
        || match hashes.as_slice() {
            [one] if one != "all" => format!("Torrent {verb}."),
            [_] => format!("All torrents {verb}."),
            many => format!("{} torrents {verb}.", many.len()),
        },
    )
}

async fn torrent(ctl: &Ctl, command: TorrentCommands) -> Result<()> {
    let snapshot = ctl.snapshot().await?;
    let s = &snapshot;
    let flag = |off: bool, yes: &'static str, no: &'static str| if off { no } else { yes };
    match command {
        TorrentCommands::List {
            state,
            category,
            tag,
            name,
        } => {
            let name = name.map(|name| name.to_lowercase());
            let torrents = s
                .qbt_torrents
                .iter()
                .filter(|t| state.is_empty() || state.iter().any(|each| each == t.state.label()))
                .filter(|t| category.as_ref().is_none_or(|each| *each == t.category))
                .filter(|t| tag.as_ref().is_none_or(|each| t.tags.contains(each)))
                .filter(|t| {
                    let matches = |name: &String| t.name.to_lowercase().contains(name);
                    name.as_ref().is_none_or(matches)
                })
                .collect::<Vec<_>>();
            ctl.emit("torrent.list", serde_json::to_value(&torrents)?, || {
                if torrents.is_empty() {
                    return "No torrents.".into();
                }
                let lines = torrents.iter().map(|torrent| human_torrent(torrent));
                lines.collect::<Vec<_>>().join("\n")
            })
        }
        TorrentCommands::Show { torrent, gid } => {
            let torrent = torrent.or(gid).unwrap_or_default();
            // AriaTUI's own torrents are few, and known by GID or name.
            let own = |t: &&TorrentDownloadSnapshot| t.gid == torrent || t.name == torrent;
            if let Some(torrent) = s.torrents.downloads.iter().find(own) {
                return ctl.emit("torrent.show", serde_json::to_value(torrent)?, || {
                    format!(
                        "{} ({})\nFiles: {}\nPeers: {} connected, {} seen\nSequential: {}",
                        torrent.name,
                        torrent.info_hash,
                        torrent.files.len(),
                        torrent.live_peers,
                        torrent.seen_peers,
                        torrent.sequential_download
                    )
                });
            }
            let hash = hashes(s, &[torrent])?.remove(0);
            let torrent = s.qbt_torrents.iter().find(|t| t.hash == hash);
            let request = Request::TorrentDetails { hash };
            let Some(Payload::TorrentDetails(details)) = ctl.send(request).await?.payload else {
                bail!("the daemon did not describe the torrent");
            };
            let data = json!({ "torrent": torrent, "details": details });
            ctl.emit("torrent.show", data, || {
                let mut lines = torrent.map(human_torrent).into_iter().collect::<Vec<_>>();
                lines.extend(details.files.iter().map(|file| {
                    let priority = match file.priority {
                        0 => "skip",
                        6 => "high",
                        7 => "first",
                        _ => "normal",
                    };
                    format!(
                        "{:>5}  {:<6} {:>4} {:>10}  {}",
                        file.index,
                        priority,
                        units::format_percent(file.progress),
                        units::format_bytes(file.bytes),
                        file.path
                    )
                }));
                for tracker in details.trackers.iter().filter(|t| !t.builtin) {
                    lines.push(format!("tracker {} is {}", tracker.host, tracker.status));
                }
                lines.push(format!("{} peers connected", details.peers.len()));
                lines.join("\n")
            })
        }
        TorrentCommands::Inspect { source } => {
            let request = Request::InspectTorrent {
                url: source,
                file: None,
            };
            let Some(Payload::TorrentMeta(meta)) = ctl.send(request).await?.payload else {
                bail!("the daemon did not read the torrent");
            };
            ctl.emit("torrent.inspect", serde_json::to_value(&meta)?, || {
                let mut lines = vec![format!(
                    "{}\n{} in {} files{}",
                    meta.name,
                    units::format_bytes(meta.total_bytes),
                    meta.files.len(),
                    if meta.already_added {
                        ", already added"
                    } else {
                        ""
                    }
                )];
                lines.extend(meta.files.iter().enumerate().map(|(index, file)| {
                    let bytes = units::format_bytes(file.bytes);
                    format!("{index:>5}  {bytes:>10}  {}", file.path)
                }));
                lines.join("\n")
            })
        }
        TorrentCommands::Start(on) => {
            on_torrents(ctl, s, &on.torrents, TorrentAction::Start, "started").await
        }
        TorrentCommands::Stop(on) => {
            on_torrents(ctl, s, &on.torrents, TorrentAction::Stop, "stopped").await
        }
        TorrentCommands::Remove {
            torrents,
            delete_files,
            yes,
        } => {
            let everything = torrents.torrents == ["all"];
            if (delete_files || everything) && !yes {
                bail!(ApiError::invalid(
                    "removing all torrents or deleting files needs --yes"
                ));
            }
            let action = TorrentAction::Delete { delete_files };
            on_torrents(ctl, s, &torrents.torrents, action, "removed").await
        }
        TorrentCommands::Files {
            torrent,
            skip,
            normal,
            high,
            first,
        } => {
            let hashes = hashes(s, &[torrent])?;
            let groups = [(0, skip), (1, normal), (6, high), (7, first)];
            if groups.iter().all(|(_, files)| files.is_empty()) {
                bail!(ApiError::invalid(
                    "name some files, e.g. --skip 2,3 --first 0"
                ));
            }
            for (priority, files) in groups {
                if !files.is_empty() {
                    let action = TorrentAction::FilePriority { files, priority };
                    let hashes = hashes.clone();
                    ctl.send(Request::Torrents { hashes, action }).await?;
                }
            }
            ctl.emit("torrent.files", json!({ "applied": true }), || {
                "Files updated.".into()
            })
        }
        TorrentCommands::Limit { torrents, down, up } => {
            let parse = |text: Option<String>| text.map(|text| Limit::parse(&text)).transpose();
            let action = TorrentAction::Limits {
                download: parse(down)?,
                upload: parse(up)?,
            };
            on_torrents(ctl, s, &torrents.torrents, action, "limited").await
        }
        TorrentCommands::SeedLimit {
            torrents,
            ratio,
            minutes,
            idle_minutes,
        } => {
            let action = TorrentAction::ShareLimits {
                ratio: seed_limit(&ratio)?,
                seeding_minutes: seed_limit(&minutes)? as i64,
                inactive_minutes: seed_limit(&idle_minutes)? as i64,
            };
            on_torrents(ctl, s, &torrents.torrents, action, "updated").await
        }
        TorrentCommands::Category { torrents, name } => {
            let category = name.unwrap_or_default();
            let known = s.qbittorrent.categories.iter().any(|c| c.name == category);
            if !category.is_empty() && !known {
                ctl.send(Request::TorrentLabels(LabelChange::SaveCategory {
                    name: category.clone(),
                    save_path: String::new(),
                }))
                .await?;
            }
            let action = TorrentAction::SetCategory { category };
            on_torrents(ctl, s, &torrents.torrents, action, "updated").await
        }
        TorrentCommands::Tag {
            torrents,
            add,
            remove,
        } => {
            if add.is_empty() == remove.is_empty() {
                bail!(ApiError::invalid("use either --add or --remove"));
            }
            let action = if add.is_empty() {
                TorrentAction::RemoveTags { tags: remove }
            } else {
                TorrentAction::AddTags { tags: add }
            };
            on_torrents(ctl, s, &torrents.torrents, action, "tagged").await
        }
        TorrentCommands::Move { torrents, to } => {
            let action = TorrentAction::MoveTo { path: to };
            on_torrents(ctl, s, &torrents.torrents, action, "moving").await
        }
        TorrentCommands::Rename { torrent, name } => {
            let action = TorrentAction::Rename { name };
            on_torrents(ctl, s, &[torrent], action, "renamed").await
        }
        TorrentCommands::Queue { torrents, to } => {
            let action = TorrentAction::Queue { to };
            on_torrents(ctl, s, &torrents.torrents, action, "moved in the queue").await
        }
        TorrentCommands::Sequential { torrents, off } => {
            let action = TorrentAction::Sequential { enabled: !off };
            let verb = flag(off, "set to download in order", "back to any order");
            on_torrents(ctl, s, &torrents.torrents, action, verb).await
        }
        TorrentCommands::Force { torrents, off } => {
            let action = TorrentAction::ForceStart { enabled: !off };
            let verb = flag(off, "ignoring the queue", "following the queue");
            on_torrents(ctl, s, &torrents.torrents, action, verb).await
        }
        TorrentCommands::Recheck(on) => {
            let action = TorrentAction::Recheck;
            on_torrents(ctl, s, &on.torrents, action, "being checked").await
        }
        TorrentCommands::Reannounce(on) => {
            let action = TorrentAction::Reannounce;
            on_torrents(ctl, s, &on.torrents, action, "announced again").await
        }
        TorrentCommands::Export { torrent, output } => {
            let hash = hashes(s, &[torrent])?.remove(0);
            let reply = ctl.send(Request::ExportTorrent { hash }).await?;
            let Some(Payload::TorrentFile(exported)) = reply.payload else {
                bail!("the daemon did not return the torrent");
            };
            let path = output.unwrap_or_else(|| exported.name.replace('/', "-").into());
            std::fs::write(&path, BASE64.decode(exported.file)?)?;
            ctl.emit("torrent.export", json!({ "path": path }), || {
                format!("Saved {}", path.display())
            })
        }
        TorrentCommands::Streaming {
            command: StreamingCommands::Show,
        } => ctl.emit(
            "torrent.streaming",
            json!({
                "mode": snapshot.torrents.mode,
                "head_size_mib": snapshot.torrents.head_size_mib,
                "tail_size_mib": snapshot.torrents.tail_size_mib,
            }),
            || format!("Streaming mode: {:?}", snapshot.torrents.mode),
        ),
        TorrentCommands::Streaming {
            command:
                StreamingCommands::Set {
                    mode,
                    head_mib,
                    tail_mib,
                },
        } => {
            let mode = match mode {
                StreamingModeArg::Off => TorrentStreamingMode::Off,
                StreamingModeArg::StartFirst => TorrentStreamingMode::StartFirst,
                StreamingModeArg::StartAndEndFirst => TorrentStreamingMode::StartAndEndFirst,
            };
            let patch = SettingsPatch {
                torrent_streaming: Some(TorrentStreamingPatch {
                    mode,
                    head_size_mib: head_mib,
                    tail_size_mib: tail_mib,
                }),
                ..Default::default()
            };
            ctl.settings(patch, "Torrent streaming updated.").await
        }
    }
}

async fn qbittorrent(ctl: &Ctl, command: QbtCommands) -> Result<()> {
    let settings = |patch: QbtPatch| SettingsPatch {
        qbittorrent: Some(patch),
        ..Default::default()
    };
    match command {
        QbtCommands::Status => {
            let snapshot = ctl.snapshot().await?;
            let qbt = &snapshot.qbittorrent;
            ctl.emit("qbittorrent.status", serde_json::to_value(qbt)?, || {
                human_qbt(&snapshot)
            })
        }
        QbtCommands::Connect {
            url,
            username,
            password_stdin,
            api_key_stdin,
        } => {
            let mut secret = String::new();
            if password_stdin || api_key_stdin {
                std::io::stdin().read_line(&mut secret)?;
                secret.truncate(secret.trim_end_matches(['\r', '\n']).len());
            }
            let mut login = QbtLogin {
                url,
                ..Default::default()
            };
            if api_key_stdin {
                login.api_key = secret;
            } else if password_stdin {
                login.username = username;
                login.password = secret;
            }
            ctl.apply(
                Request::ConnectQbittorrent(login),
                "Connected to qBittorrent.",
            )
            .await
        }
        QbtCommands::Forget => {
            ctl.apply(Request::ForgetQbittorrent, "Address and login forgotten.")
                .await
        }
        QbtCommands::Use { state } => {
            let patch = settings(QbtPatch {
                enabled: Some(state.on()),
                ..Default::default()
            });
            ctl.settings(patch, "Updated.").await
        }
        QbtCommands::NewTorrents { to } => {
            let patch = settings(QbtPatch {
                torrents_to: Some(to),
                ..Default::default()
            });
            ctl.settings(patch, "Updated.").await
        }
        QbtCommands::ShareSpeed { state } => {
            let patch = settings(QbtPatch {
                sync_speed: Some(state.on()),
                ..Default::default()
            });
            ctl.settings(patch, "Updated.").await
        }
        QbtCommands::AlternativeLimits { state } => {
            let enabled = state.on();
            ctl.apply(Request::AlternativeLimits { enabled }, "Updated.")
                .await
        }
        QbtCommands::Settings { search } => {
            let mut groups = preferences(ctl).await?;
            if let Some(search) = search.map(|search| search.to_lowercase()) {
                for group in &mut groups {
                    group.fields.retain(|field| {
                        field.key.contains(&search) || field.label.to_lowercase().contains(&search)
                    });
                }
                groups.retain(|group| !group.fields.is_empty());
            }
            ctl.emit(
                "qbittorrent.settings",
                serde_json::to_value(&groups)?,
                || {
                    let mut lines = Vec::new();
                    for group in &groups {
                        lines.push(group.title.clone());
                        lines.extend(group.fields.iter().map(|field| {
                            let value = preference_text(field);
                            format!("  {:<34} {:<22} {}", field.key, value, field.label)
                        }));
                    }
                    lines.join("\n")
                },
            )
        }
        QbtCommands::Set { key, value } => {
            let groups = preferences(ctl).await?;
            let field = groups
                .iter()
                .flat_map(|group| &group.fields)
                .find(|field| field.key == key)
                .ok_or_else(|| {
                    ApiError::invalid(format!(
                        "no setting is called '{key}'; see `ariatui qbittorrent settings`"
                    ))
                })?;
            let value = parse_preference(field, value.trim()).map_err(ApiError::invalid)?;
            let values = serde_json::Map::from_iter([(key, value)]);
            ctl.apply(Request::SetTorrentPreferences { values }, "Updated.")
                .await
        }
    }
}

async fn preferences(ctl: &Ctl) -> Result<Vec<PreferenceGroup>> {
    match ctl.send(Request::TorrentPreferences).await?.payload {
        Some(Payload::TorrentPreferences(groups)) => Ok(groups),
        _ => bail!("the daemon did not return qBittorrent's settings"),
    }
}

fn human_qbt(snapshot: &Snapshot) -> String {
    let qbt = &snapshot.qbittorrent;
    let mut lines = vec![match qbt.link {
        QbtLink::Off => "qBittorrent is turned off".to_string(),
        QbtLink::Searching => "No qBittorrent found on this machine".into(),
        QbtLink::NeedsLogin => format!("qBittorrent at {} needs a login", qbt.url),
        QbtLink::Offline => "qBittorrent isn't answering".into(),
        QbtLink::Connected => format!("qBittorrent {} at {}", qbt.version, qbt.url),
    }];
    lines.extend(qbt.error.clone());
    if qbt.link != QbtLink::Connected {
        return lines.join("\n");
    }
    let network = &qbt.network;
    let mut via = format!(
        "Network:   {}, port {}",
        network.status, network.listen_port
    );
    if !network.interface.is_empty() {
        let kind = if network.vpn { "VPN " } else { "" };
        via.push_str(&format!(", through {kind}{}", network.interface));
    }
    if !network.external_ip.is_empty() {
        via.push_str(&format!(" ({})", network.external_ip));
    }
    lines.push(via);
    lines.push(format!(
        "Speed:     ↓ {}, ↑ {}",
        units::format_bytes_per_sec(qbt.stats.download_speed_bps),
        units::format_bytes_per_sec(qbt.stats.upload_speed_bps)
    ));
    lines.push(format!(
        "Limit:     {} down ({}), {} up",
        limit_text(qbt.speed.limit_bps),
        if qbt.local && qbt.speed.sync {
            "shared with AriaTUI"
        } else {
            "its own"
        },
        limit_text(qbt.stats.upload_limit_bps)
    ));
    let to = if qbt.takes_torrents {
        "qBittorrent"
    } else {
        "the built-in engine"
    };
    lines.push(format!("New ones:  go to {to}"));
    lines.push(format!("Torrents:  {}", snapshot.qbt_torrents.len()));
    if let Some(free) = qbt.stats.free_space {
        lines.push(format!("Free:      {}", units::format_bytes(free)));
    }
    lines.join("\n")
}

/// Print a pairing QR code, first making the changes it needs if asked to.
async fn pair(ctl: &Ctl, via: Option<PairVia>, fix: bool) -> Result<()> {
    let pick = |web: &WebUiSnapshot| match via {
        Some(via) => pairing::route(web, via),
        None => {
            let mut routes = pairing::routes(web);
            let ready = routes.iter().position(|route| route.link.is_some());
            routes.swap_remove(ready.unwrap_or(0))
        }
    };
    let mut route = pick(&ctl.snapshot().await?.web_ui);
    let mut changes = Vec::new();
    while let Some(needed) = route.fix.clone().filter(|_| fix) {
        // Each fix clears its own problem, so meeting one again means the
        // daemon hasn't caught up with the change yet.
        if !changes.contains(&needed.label) {
            ctl.send(needed.request).await?;
            changes.push(needed.label.clone());
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            route = pick(&ctl.snapshot().await?.web_ui);
            if route.fix.as_ref().map(|fix| &fix.label) != Some(&needed.label) {
                break;
            }
            if Instant::now() >= deadline {
                bail!(ApiError::unavailable(format!(
                    "'{}' did not take effect",
                    needed.label
                )));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    let Some(link) = route.link.clone() else {
        let problem = route.problem.unwrap_or_default();
        let hint = route
            .fix
            .map(|fix| format!(" Run again with --fix to: {}.", fix.label.to_lowercase()))
            .unwrap_or_default();
        bail!(ApiError::unavailable(format!("{problem}{hint}")));
    };
    let modules = pairing::qr(&link)?;
    let data = json!({ "via": route.via, "url": route.url, "link": link, "changes": changes });
    ctl.emit("web.pair", data, || {
        let rows = pairing::qr_text(&modules)
            .into_iter()
            .map(|row| format!("\x1b[30;107m{row}\x1b[0m"))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "{rows}\n\nScan this with your phone's camera or the AriaTUI app.\n{}: {}",
            route.via.label(),
            route.url.as_deref().unwrap_or_default()
        )
    })
}

async fn web(ctl: &Ctl, command: WebCommands) -> Result<()> {
    if let WebCommands::Pair { via, fix } = command {
        return pair(ctl, via, fix).await;
    }
    let web = ctl.snapshot().await?.web_ui;
    let edit_list = |list: &[String], value: String, add: bool| {
        let mut list = list.to_vec();
        list.retain(|item| item != value.trim());
        if add {
            list.push(value.trim().to_string());
        }
        list
    };
    let (patch, message) = match command {
        WebCommands::Status => {
            return ctl.emit("web.status", serde_json::to_value(&web)?, || {
                let mut lines = vec![
                    format!("Web UI: {:?} {}", web.status, web.url),
                    format!(
                        "Tailscale: {}{}",
                        web.tailscale.state,
                        web.tailscale
                            .url
                            .as_ref()
                            .map(|url| format!(" — {url}"))
                            .unwrap_or_default()
                    ),
                    format!(
                        "Allowed: this machine{}{}",
                        if web.allow_tailnet {
                            ", your tailnet"
                        } else {
                            ""
                        },
                        if web.trusted_networks.is_empty() {
                            String::new()
                        } else {
                            format!(", {}", web.trusted_networks.join(", "))
                        }
                    ),
                ];
                lines.extend(web.last_error.clone());
                for client in &web.recent_clients {
                    lines.push(format!(
                        "  {} {:?} {} {}",
                        client.ip,
                        client.kind,
                        client.device.as_deref().unwrap_or("-"),
                        client.user.as_deref().unwrap_or("")
                    ));
                }
                lines.join("\n")
            });
        }
        WebCommands::Pair { .. } => unreachable!("handled above"),
        WebCommands::Enable => (
            WebUiPatch {
                enabled: Some(true),
                ..Default::default()
            },
            "Web UI enabled.",
        ),
        WebCommands::Disable => (
            WebUiPatch {
                enabled: Some(false),
                ..Default::default()
            },
            "Web UI disabled.",
        ),
        WebCommands::Configure { bind, port } => (
            WebUiPatch {
                bind_address: bind,
                port,
                ..Default::default()
            },
            "Web UI listener updated.",
        ),
        WebCommands::Tailnet { state } => (
            WebUiPatch {
                allow_tailnet: Some(state.on()),
                ..Default::default()
            },
            if state.on() {
                "Devices on your tailnet can use the web UI."
            } else {
                "Tailnet devices are no longer let in automatically."
            },
        ),
        WebCommands::Trust { network } => (
            WebUiPatch {
                trusted_networks: Some(edit_list(&web.trusted_networks, network, true)),
                ..Default::default()
            },
            "Network trusted.",
        ),
        WebCommands::Untrust { network } => (
            WebUiPatch {
                trusted_networks: Some(edit_list(&web.trusted_networks, network, false)),
                ..Default::default()
            },
            "Network no longer trusted.",
        ),
        WebCommands::AllowHost { host } => (
            WebUiPatch {
                allowed_hosts: Some(edit_list(&web.allowed_hosts, host, true)),
                ..Default::default()
            },
            "Host name allowed.",
        ),
        WebCommands::DisallowHost { host } => (
            WebUiPatch {
                allowed_hosts: Some(edit_list(&web.allowed_hosts, host, false)),
                ..Default::default()
            },
            "Host name removed.",
        ),
    };
    let patch = SettingsPatch {
        web_ui: Some(patch),
        ..Default::default()
    };
    ctl.settings(patch, message).await
}

async fn webhook(ctl: &Ctl, command: WebhookCommands) -> Result<()> {
    let set = |url: String, ping_mode, ping_id| SettingsPatch {
        webhook: Some(WebhookPatch {
            discord_webhook_url: url,
            ping_mode,
            ping_id,
        }),
        ..Default::default()
    };
    match command {
        WebhookCommands::Show => {
            let hooks = ctl.snapshot().await?.webhooks;
            ctl.emit(
                "webhook.show",
                json!({ "enabled": hooks.enabled, "ping_mode": hooks.ping_mode, "ping_id": hooks.ping_id }),
                || format!(
                    "Webhook: {}\nMention: {:?}",
                    if hooks.enabled { "on" } else { "off" },
                    hooks.ping_mode
                ),
            )
        }
        WebhookCommands::Configure {
            url,
            ping_mode,
            ping_id,
        } => {
            let ping_mode = match ping_mode {
                PingModeArg::None => PingMode::None,
                PingModeArg::Everyone => PingMode::Everyone,
                PingModeArg::SpecificId => PingMode::SpecificId,
            };
            ctl.settings(set(url, ping_mode, ping_id), "Webhook configured.")
                .await
        }
        WebhookCommands::Disable => {
            ctl.settings(
                set(String::new(), PingMode::None, None),
                "Webhook disabled.",
            )
            .await
        }
        WebhookCommands::Test => {
            ctl.apply(Request::TestWebhook, "Test notification sent.")
                .await
        }
    }
}

/* ------------------------------------------------------------------------ */
/* Helpers                                                                  */
/* ------------------------------------------------------------------------ */

/* ------------------------------------------------------------------------ */
/* Forecasts and Starlink                                                   */
/* ------------------------------------------------------------------------ */

fn human_forecast(name: &str, forecast: &Forecast) -> String {
    let clock = |seconds| units::clock(Local::now(), seconds);
    format!(
        "{:>9}  around {}, between {} and {}  {name}",
        units::format_eta(Some(forecast.likely)),
        clock(forecast.likely),
        clock(forecast.early),
        clock(forecast.late),
    )
}

async fn forecast(ctl: &Ctl, gid: Option<String>) -> Result<()> {
    let snapshot = ctl.snapshot().await?;
    let name_of = |gid: &str| {
        let torrents = snapshot.qbt_torrents.iter();
        let mut torrents = torrents.filter(|t| crate::qbt::model::gid(&t.hash) == gid);
        match (snapshot.find(gid), torrents.next()) {
            (Some(item), _) => item.name.clone(),
            (_, Some(torrent)) => torrent.name.clone(),
            _ => gid.to_string(),
        }
    };
    if let Some(gid) = gid {
        let reply = ctl.send(Request::Forecast { gid: gid.clone() }).await?;
        let Some(Payload::Forecast(plan)) = reply.payload else {
            bail!("the daemon did not answer with a forecast");
        };
        let data = serde_json::to_value(&plan)?;
        return ctl.emit("download.forecast", data, || {
            human_plan(&name_of(&gid), &plan)
        });
    }
    let mut forecasts = snapshot.forecasts.iter().collect::<Vec<_>>();
    forecasts.sort_by_key(|(key, forecast)| (*key == ALL, forecast.likely));
    let items = forecasts
        .iter()
        .filter(|(key, _)| *key != ALL)
        .map(|(key, forecast)| {
            let mut value = json!(forecast);
            value["gid"] = json!(key);
            value["name"] = json!(name_of(key));
            value
        })
        .collect::<Vec<_>>();
    let data = json!({ "items": items, "all": snapshot.forecasts.get(ALL) });
    ctl.emit("download.forecast", data, || {
        let lines = forecasts.iter().map(|(key, forecast)| match key.as_str() {
            ALL => human_forecast("everything", forecast),
            key => human_forecast(&name_of(key), forecast),
        });
        let lines = lines.collect::<Vec<_>>();
        if lines.is_empty() {
            "Nothing is downloading.".into()
        } else {
            lines.join("\n")
        }
    })
}

fn human_plan(name: &str, plan: &Plan) -> String {
    let mut lines = vec![
        human_forecast(name, &plan.forecast),
        format!("Waits for {}", plan.forecast.holds_back.reason()),
    ];
    for phase in &plan.phases {
        let why = match (phase.end.as_str(), &phase.finished_peer) {
            ("done", _) => "until it's done".into(),
            ("peer", Some(name)) => format!("until {name} is done"),
            ("schedule", _) => "until the limit changes".into(),
            _ => "as the line usually goes".to_string(),
        };
        lines.push(format!(
            "  {:<10} {:>12}  {why}",
            units::clock(Local::now(), phase.start),
            units::format_bytes_per_sec(phase.speed)
        ));
    }
    lines.join("\n")
}

fn human_starlink(star: &star::Starlink) -> String {
    if !star.present {
        return if star.settings.enabled {
            "No Starlink dish answers here.".into()
        } else {
            "Starlink is turned off (`ariatui starlink set --enabled on`).".into()
        };
    }
    let mut lines = vec![
        format!(
            "Starlink:   {}, up {}",
            star.summary,
            units::format_eta(Some(star.uptime_seconds))
        ),
        format!(
            "Speed:      ↓ {}  ↑ {}",
            words::format_bits(star.download_bps),
            words::format_bits(star.upload_bps)
        ),
        format!(
            "Ping:       {} ({:.1}% lost in the last minute)",
            words::format_ms(star.latency_ms),
            star.loss * 100.0
        ),
        format!(
            "Outages:    {} today, {} in total",
            star.outages.count,
            words::format_lasted(star.outages.seconds as f64)
        ),
        format!(
            "Sky:        {}, blocked {:.2}% of the time",
            words::verdict(star.obstructed),
            star.obstructed * 100.0
        ),
        format!("Dish:       {} ({})", star.model, star.software),
    ];
    if let Some(watts) = star.power_watts {
        lines.push(format!("Power:      {watts:.0} W"));
    }
    if let Some(router) = &star.router {
        let mesh = match router.mesh_nodes {
            0 => String::new(),
            1 => " and a mesh node".into(),
            count => format!(" and {count} mesh nodes"),
        };
        lines.push(format!(
            "Router:     {} with {} devices{mesh}",
            router.model, router.devices
        ));
    }
    let notes = star.restricted.iter().chain(&star.update).cloned();
    let alerts = star.alerts.iter().map(|alert| alert.text.clone());
    lines.extend(
        alerts
            .chain(notes)
            .map(|text| format!("Note:       {text}")),
    );
    lines.join("\n")
}

/// A line of blocks, highest where the values are.
fn spark(values: &[Option<f64>], width: usize) -> String {
    const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let chunks = values.chunks(values.len().div_ceil(width).max(1));
    let peaks = chunks
        .map(|chunk| chunk.iter().flatten().copied().reduce(f64::max))
        .collect::<Vec<_>>();
    let top = peaks.iter().flatten().copied().fold(1e-9, f64::max);
    peaks
        .into_iter()
        .map(|peak| match peak {
            Some(value) => LEVELS[((value / top * 7.0).round() as usize).min(7)],
            None => ' ',
        })
        .collect()
}

fn human_star_history(history: &star::History) -> String {
    let whole = |values: &[Option<u64>]| {
        let values = values.iter().map(|value| value.map(|value| value as f64));
        spark(&values.collect::<Vec<_>>(), 72)
    };
    let small = |values: &[Option<f32>]| {
        let values = values.iter().map(|value| value.map(f64::from));
        spark(&values.collect::<Vec<_>>(), 72)
    };
    let totals = &history.totals;
    let mut lines = vec![
        format!(
            "Last {}: {} down, {} up",
            history.window.label(),
            units::format_bytes(totals.downloaded),
            units::format_bytes(totals.uploaded)
        ),
        format!("Download  {}", whole(&history.download_bps)),
        format!("Upload    {}", whole(&history.upload_bps)),
        format!(
            "Ping      {}  {} on average",
            small(&history.latency_ms),
            words::format_ms(totals.average_latency_ms.map(f64::from))
        ),
        format!(
            "Lost      {}  {:.2}% got through",
            small(&history.loss),
            totals.success.unwrap_or(1.0) * 100.0
        ),
    ];
    if let Some(energy) = totals.energy_wh {
        lines.push(format!(
            "Power     {}  {energy:.0} Wh",
            small(&history.power_watts)
        ));
    }
    lines.join("\n")
}

async fn starlink(ctl: &Ctl, command: StarlinkCommands) -> Result<()> {
    let unexpected = || bail!("the daemon sent an unexpected answer");
    match command {
        StarlinkCommands::Status { watch, interval } => {
            let interval = parse_duration(&interval)?;
            loop {
                let star = ctl.snapshot().await?.starlink;
                ctl.emit("starlink.status", json!(star), || human_starlink(&star))?;
                if !watch {
                    return Ok(());
                }
                tokio::time::sleep(interval).await;
            }
        }
        StarlinkCommands::History { window } => {
            let reply = ctl.send(Request::StarlinkHistory { window }).await?;
            let Some(Payload::StarlinkHistory(history)) = reply.payload else {
                return unexpected();
            };
            ctl.emit("starlink.history", json!(history), || {
                human_star_history(&history)
            })
        }
        StarlinkCommands::Events {
            limit,
            outages,
            all,
        } => {
            let reply = ctl.send(Request::StarlinkEvents).await?;
            let Some(Payload::StarlinkEvents(events)) = reply.payload else {
                return unexpected();
            };
            let events = events
                .into_iter()
                .filter(|event| event.outage || (!outages && (all || event.severity != "info")))
                .take(limit)
                .collect::<Vec<_>>();
            ctl.emit("starlink.events", json!({ "items": events }), || {
                let lines = events.iter().map(|event| {
                    let at = DateTime::from_timestamp(event.at, 0).unwrap_or_default();
                    let lasted = event.seconds.map_or_else(String::new, words::format_lasted);
                    format!(
                        "{}  {lasted:>8}  {}",
                        at.with_timezone(&Local).format("%a %d %b %H:%M"),
                        words::event_title(event)
                    )
                });
                let lines = lines.collect::<Vec<_>>();
                if lines.is_empty() {
                    "Nothing to report.".into()
                } else {
                    lines.join("\n")
                }
            })
        }
        StarlinkCommands::Devices | StarlinkCommands::Mesh => {
            let reply = ctl.send(Request::StarlinkNetwork).await?;
            let Some(Payload::StarlinkNetwork(network)) = reply.payload else {
                return unexpected();
            };
            if matches!(command, StarlinkCommands::Mesh) {
                let data = json!({ "items": network.nodes, "radios": network.radios });
                return ctl.emit("starlink.mesh", data, || {
                    let lines = network.nodes.iter().map(|node| {
                        let link = match (node.online, node.main) {
                            (false, _) => "not connected".to_string(),
                            (_, true) => "main router".to_string(),
                            _ => format!("mesh node, {}", node.link),
                        };
                        format!(
                            "{:<20} {:<16} {link}, {} devices",
                            node.name, node.hardware, node.devices
                        )
                    });
                    lines.collect::<Vec<_>>().join("\n")
                });
            }
            let data = json!({ "items": network.devices });
            ctl.emit("starlink.devices", data, || {
                let lines = network.devices.iter().map(|device| {
                    let (down, up) = words::speeds(device);
                    format!(
                        "{} {:<28} ↓ {down:>10}  ↑ {up:>10}  {:<7}  {:<15}  {}",
                        words::bars(device.bars),
                        device.name,
                        device.link,
                        device.ip,
                        device.node
                    )
                });
                lines.collect::<Vec<_>>().join("\n")
            })
        }
        StarlinkCommands::Sky => {
            let star = ctl.snapshot().await?.starlink;
            let reply = ctl.send(Request::StarlinkSky).await?;
            let Some(Payload::StarlinkSky(sky)) = reply.payload else {
                return unexpected();
            };
            let data = json!({
                "map": sky,
                "alignment": star.alignment,
                "obstructed": star.obstructed,
                "advice": words::aim_advice(&star.alignment),
            });
            ctl.emit("starlink.sky", data, || {
                format!(
                    "View of the sky: {}, blocked {:.2}% of the time.\n{}.",
                    words::verdict(star.obstructed),
                    star.obstructed * 100.0,
                    words::aim_advice(&star.alignment)
                )
            })
        }
        StarlinkCommands::Set {
            enabled,
            alerts,
            dish,
            router,
        } => {
            let patch = StarlinkPatch {
                enabled: enabled.map(OnOffArg::on),
                alerts: alerts.map(OnOffArg::on),
                dish,
                router,
            };
            let patch = SettingsPatch {
                starlink: Some(patch),
                ..Default::default()
            };
            ctl.settings(patch, "Starlink settings saved.").await
        }
    }
}

fn select(snapshot: &Snapshot, selector: &Selector) -> Result<DownloadItem> {
    let torrents = snapshot.qbt_torrents.iter().map(Torrent::as_download);
    let matches = snapshot
        .current_downloads
        .iter()
        .chain(&snapshot.history_downloads)
        .cloned()
        .chain(torrents)
        .filter(|item| {
            selector.gid.as_ref().is_some_and(|gid| &item.gid == gid)
                || selector
                    .name
                    .as_ref()
                    .is_some_and(|name| &item.name == name)
        })
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [item] => Ok(item.clone()),
        [] => bail!(ApiError::not_found("no download matches")),
        items => bail!(ApiError::invalid(format!(
            "{} downloads match; use --gid: {}",
            items.len(),
            items
                .iter()
                .map(|item| format!("{} ({})", item.name, item.gid))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// Everything still to be downloaded, whichever engine does it.
fn unfinished(snapshot: &Snapshot) -> Vec<DownloadItem> {
    let torrents = snapshot.qbt_torrents.iter();
    let torrents = torrents.filter(|torrent| !torrent.is_complete());
    let mut items = snapshot.current_downloads.clone();
    items.extend(torrents.map(Torrent::as_download));
    items
}

fn filter(items: &[DownloadItem], args: &ListArgs) -> Vec<DownloadItem> {
    let name = args.name.as_ref().map(|name| name.to_lowercase());
    items
        .iter()
        .filter(|item| {
            args.status.is_empty()
                || args
                    .status
                    .iter()
                    .any(|status| status.eq_ignore_ascii_case(item.status.as_str()))
        })
        .filter(|item| {
            name.as_ref()
                .is_none_or(|name| item.name.to_lowercase().contains(name))
        })
        .cloned()
        .collect()
}

fn emit_items(ctl: &Ctl, command: &str, items: Vec<DownloadItem>) -> Result<()> {
    let human = || {
        if items.is_empty() {
            "No downloads match.".into()
        } else {
            items.iter().map(human_item).collect::<Vec<_>>().join("\n")
        }
    };
    let data = json!({ "items": items, "count": items.len() });
    ctl.emit(command, data, human)
}

fn print_tsv(data: &Value) {
    let rows = match data {
        Value::Array(rows) => rows.as_slice(),
        Value::Object(map) => match map.get("items").and_then(Value::as_array) {
            Some(rows) => rows.as_slice(),
            None => std::slice::from_ref(data),
        },
        _ => std::slice::from_ref(data),
    };
    for row in rows {
        let cells = match row {
            Value::Object(map) => map
                .values()
                .filter(|value| !value.is_object() && !value.is_array())
                .map(|value| {
                    value
                        .as_str()
                        .map_or_else(|| value.to_string(), str::to_owned)
                })
                .collect::<Vec<_>>()
                .join("\t"),
            other => other.to_string(),
        };
        println!("{cells}");
    }
}

fn human_item(item: &DownloadItem) -> String {
    format!(
        "{}  {:<8}  {:>5.1}%  {:>12}  {:>8}  {}",
        item.gid,
        item.status.as_str(),
        item.progress() * 100.0,
        units::format_bytes_per_sec(item.download_speed_bps),
        units::format_eta(item.eta_seconds),
        item.name
    )
}

fn status_json(snapshot: &Snapshot) -> Value {
    json!({
        "daemon": snapshot.daemon,
        "aria2": snapshot.aria2,
        "global": snapshot.global,
        "scheduler": snapshot.scheduler,
        "queue": snapshot.queue,
        "forecasts": snapshot.forecasts,
        "starlink": snapshot.starlink.present.then_some(&snapshot.starlink),
        "warnings": snapshot.warnings,
    })
}

fn human_status(snapshot: &Snapshot) -> String {
    let aria2 = &snapshot.aria2;
    let mut text = format!(
        "Daemon:     pid {} ({})\naria2c:     {:?}{}\nDownloads:  {} active, {} waiting, {} in history\n\
         Speed:      {}\nLimit:      {} ({:?})\nWarnings:   {}",
        snapshot.daemon.pid,
        snapshot.daemon.socket_path,
        aria2.lifecycle,
        aria2
            .pid
            .map(|pid| format!(" (pid {pid})"))
            .unwrap_or_default(),
        snapshot.global.num_active,
        snapshot.global.num_waiting,
        snapshot.history_downloads.len(),
        units::format_bytes_per_sec(snapshot.global.download_speed_bps),
        limit_text(snapshot.scheduler.effective_limit_bps),
        snapshot.scheduler.mode,
        join_or_none(&snapshot.warnings),
    );
    if let Some(all) = snapshot.forecasts.get(ALL) {
        text.push_str(&format!(
            "\nAll done:   around {}",
            units::clock(Local::now(), all.likely)
        ));
    }
    if snapshot.starlink.present {
        text.push_str(&format!("\nStarlink:   {}", snapshot.starlink.summary));
    }
    text
}

fn join_or_none(values: &[String]) -> String {
    if values.is_empty() {
        "none".into()
    } else {
        values.join("; ")
    }
}

fn limit_text(limit: Option<u64>) -> String {
    limit.map_or_else(|| "unlimited".into(), units::format_bytes_per_sec)
}

/// Resolve `~/` and relative paths against the caller, since the daemon may
/// run with a different working directory.
fn absolute_path(input: &str) -> Result<String> {
    let path = routing::expand_home(input.trim());
    let path = if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    };
    Ok(path.display().to_string())
}

fn parse_duration(input: &str) -> Result<Duration> {
    let value = input.trim();
    let split = value
        .find(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .unwrap_or(value.len());
    let invalid = || {
        ApiError::invalid(format!(
            "invalid duration '{input}' (try 500ms, 5s, 2m, 1h)"
        ))
    };
    let number: f64 = value[..split].parse().map_err(|_| invalid())?;
    let unit = match value[split..].trim() {
        "ms" => 0.001,
        "" | "s" => 1.0,
        "m" => 60.0,
        "h" => 3600.0,
        _ => bail!(invalid()),
    };
    if !number.is_finite() || number < 0.0 {
        bail!(invalid());
    }
    Ok(Duration::from_secs_f64(number * unit))
}

fn capabilities() -> Value {
    json!({
        "api_version": API_VERSION,
        "output_formats": ["human", "json", "jsonl", "tsv"],
        "exit_codes": {
            "0": "ok", "2": "invalid_input", "3": "unavailable",
            "4": "not_found", "6": "forbidden", "8": "internal",
        },
        "download_add": {
            "schemes": ["http", "https", "ftp", "sftp", "magnet", "path to a .torrent file"],
            "options": ["dir", "output-name", "batch", "header", "referer", "user-agent",
                        "checksum", "connections", "split", "max-download-limit", "paused",
                        "aria2-option", "idempotency-key", "dry-run"],
            "torrent_options": ["category", "tags", "sequential", "files", "to"],
        },
        "raw_api": "ariatui api '<request json>' and ariatui batch accept the daemon's Request \
                    JSON: {\"method\": \"...\", \"params\": {...}}",
        "event_stream": "ariatui events --format jsonl",
    })
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("2m").unwrap(), Duration::from_secs(120));
        assert_eq!(parse_duration("250ms").unwrap(), Duration::from_millis(250));
        assert!(parse_duration("tomorrow").is_err());
    }

    #[test]
    fn add_options_are_collected() {
        let args = AddArgs {
            url: "https://x/y".into(),
            dir: None,
            output_name: None,
            batch: None,
            headers: vec!["Accept: x".into()],
            referer: None,
            user_agent: None,
            checksum: None,
            connections: Some(4),
            split: None,
            max_download_limit: Some("1M".into()),
            aria2_options: vec!["continue=true".into()],
            paused: false,
            dry_run: false,
            idempotency_key: None,
            category: None,
            tags: Vec::new(),
            sequential: false,
            files: Vec::new(),
            to: None,
        };
        let options = aria2_options(&args).unwrap();
        assert_eq!(options["max-connection-per-server"], "4");
        assert_eq!(options["max-download-limit"], "1048576");
        assert_eq!(options["continue"], "true");
    }

    #[test]
    fn skill_documents_every_top_level_command() {
        let skill = include_str!("../ariatui-skill.md");
        for command in Cli::command().get_subcommands() {
            let name = command.get_name();
            assert!(
                skill.contains(&format!("ariatui {name}")),
                "ariatui {name} is undocumented"
            );
        }
    }

    #[test]
    fn cli_definition_is_consistent() {
        Cli::command().debug_assert();
    }
}
