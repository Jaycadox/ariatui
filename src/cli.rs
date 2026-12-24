use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::{
    api::PairVia,
    qbt::model::{QueuePlace, TorrentsTo},
    starlink::model::Window,
};

#[derive(Debug, Parser)]
#[command(
    name = "ariatui",
    version,
    about = "Download manager: a TUI, a background daemon, and a scriptable CLI"
)]
pub struct Cli {
    /// Log more detail.
    #[arg(short, long, global = true)]
    pub verbose: bool,
    /// Emit machine-readable JSON. Same as --format json.
    #[arg(long, global = true, conflicts_with = "format")]
    pub json: bool,
    /// Output format. Defaults to human on a terminal and JSON otherwise.
    #[arg(long, global = true, value_enum)]
    pub format: Option<OutputFormat>,
    /// Use this daemon socket instead of the default.
    #[arg(long, global = true, env = "ARIATUI_SOCKET")]
    pub socket: Option<PathBuf>,
    /// Manage another server instead of this machine: a saved name or an address.
    #[arg(long, global = true, env = "ARIATUI_SERVER", conflicts_with = "socket")]
    pub server: Option<String>,
    /// How long to wait for the daemon, such as 5s or 2m.
    #[arg(long, global = true, default_value = "10s")]
    pub timeout: String,

    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum OutputFormat {
    Human,
    Json,
    Jsonl,
    Tsv,
}

#[derive(Debug, Clone, Subcommand)]
#[allow(clippy::large_enum_variant)] // parsed once
pub enum Commands {
    /// Open the terminal UI (the default).
    Ui,
    /// Run the daemon in the foreground.
    Daemon,
    /// Install or control the systemd service.
    Service {
        #[command(subcommand)]
        command: ServiceCommands,
    },
    /// Daemon, aria2, and speed status.
    Status {
        #[arg(long)]
        watch: bool,
        #[arg(long, default_value = "1s")]
        interval: String,
    },
    /// Check that the daemon is reachable and healthy.
    Doctor,
    /// Describe the CLI for automation.
    Capabilities,
    /// Stream download changes as they happen. JSONL suits scripts.
    Events {
        /// Stop after this many events.
        #[arg(long)]
        count: Option<usize>,
    },
    /// Run daemon API requests from a JSON array (a file, or - for stdin).
    Batch {
        #[arg(long, default_value = "-")]
        file: PathBuf,
        #[arg(long)]
        stop_on_error: bool,
    },
    /// Send one raw API request, e.g. '{"method":"get_snapshot"}'.
    Api { request: String },
    Download {
        #[command(subcommand)]
        command: DownloadCommands,
    },
    Queue {
        #[command(subcommand)]
        command: QueueCommands,
    },
    History {
        #[command(subcommand)]
        command: HistoryCommands,
    },
    Speed {
        #[command(subcommand)]
        command: SpeedCommands,
    },
    Schedule {
        #[command(subcommand)]
        command: ScheduleCommands,
    },
    Route {
        #[command(subcommand)]
        command: RouteCommands,
    },
    /// Manage torrents.
    Torrent {
        #[command(subcommand)]
        command: TorrentCommands,
    },
    /// Connect to qBittorrent and change its settings.
    Qbittorrent {
        #[command(subcommand)]
        command: QbtCommands,
    },
    /// The Starlink dish and router this machine is connected to.
    Starlink {
        #[command(subcommand)]
        command: StarlinkCommands,
    },
    Web {
        #[command(subcommand)]
        command: WebCommands,
    },
    Webhook {
        #[command(subcommand)]
        command: WebhookCommands,
    },
    /// Other AriaTUI servers to manage from here.
    Server {
        #[command(subcommand)]
        command: ServerCommands,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum ServiceCommands {
    /// Write the unit file and enable it.
    Install(ServiceScope),
    /// Disable and remove the unit file.
    Uninstall(ServiceScope),
    Start(ServiceScope),
    Restart(ServiceScope),
    Status,
}

#[derive(Debug, Clone, Args)]
pub struct ServiceScope {
    /// Use a system unit (starts at boot) instead of a user unit.
    #[arg(long)]
    pub system: bool,
}

#[derive(Debug, Clone, Subcommand)]
#[allow(clippy::large_enum_variant)] // parsed once
pub enum DownloadCommands {
    Add(AddArgs),
    /// Show what a link resolves to without adding it.
    Resolve {
        url: String,
    },
    List(ListArgs),
    Show(Selector),
    Files(Selector),
    Pause {
        #[command(flatten)]
        selector: Selector,
        /// Pause immediately instead of finishing the current piece.
        #[arg(long)]
        force: bool,
    },
    Resume(Selector),
    Cancel {
        #[command(flatten)]
        selector: Selector,
        #[arg(long)]
        delete_files: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Wait until a download reaches one of the given statuses.
    Wait {
        #[command(flatten)]
        selector: Selector,
        #[arg(long, default_value = "complete,error")]
        until: String,
        #[arg(long = "wait-timeout", default_value = "1h")]
        wait_timeout: String,
    },
    /// When downloads and torrents will be done, and what holds them back.
    Forecast {
        /// Only this one, step by step. A torrent's is `qbt:<hash>`.
        #[arg(long)]
        gid: Option<String>,
    },
    /// Move a queued download up (negative) or down the queue.
    Move {
        #[command(flatten)]
        selector: Selector,
        #[arg(long, allow_hyphen_values = true)]
        offset: i32,
    },
    /// Put a download in a batch (omit --batch to unassign).
    Batch {
        #[command(flatten)]
        selector: Selector,
        #[arg(long)]
        batch: Option<u32>,
    },
}

#[derive(Debug, Clone, Args)]
pub struct AddArgs {
    /// A link, a magnet, or the path of a .torrent file.
    pub url: String,
    /// Destination folder (default: the folder rules' choice).
    #[arg(long)]
    pub dir: Option<String>,
    /// File name (default: the server's suggestion).
    #[arg(long, alias = "filename")]
    pub output_name: Option<String>,
    #[arg(long)]
    pub batch: Option<u32>,
    #[arg(long = "header")]
    pub headers: Vec<String>,
    #[arg(long)]
    pub referer: Option<String>,
    #[arg(long)]
    pub user_agent: Option<String>,
    #[arg(long)]
    pub checksum: Option<String>,
    #[arg(long)]
    pub connections: Option<u32>,
    #[arg(long)]
    pub split: Option<u32>,
    #[arg(long)]
    pub max_download_limit: Option<String>,
    /// Any other aria2 option as KEY=VALUE. Repeatable.
    #[arg(long = "aria2-option")]
    pub aria2_options: Vec<String>,
    #[arg(long)]
    pub paused: bool,
    /// qBittorrent category (torrents only).
    #[arg(long)]
    pub category: Option<String>,
    /// qBittorrent tags, separated by commas (torrents only).
    #[arg(long, value_delimiter = ',')]
    pub tags: Vec<String>,
    /// Download a torrent's pieces in order.
    #[arg(long)]
    pub sequential: bool,
    /// Only these files of a torrent, by number (see `torrent inspect`).
    #[arg(long, value_delimiter = ',')]
    pub files: Vec<usize>,
    /// Which engine takes a torrent. Default: the one in settings.
    #[arg(long, value_enum)]
    pub to: Option<TorrentsTo>,
    /// Validate and print the request without sending it.
    #[arg(long)]
    pub dry_run: bool,
    /// Retrying with the same key returns the first add instead of a duplicate.
    #[arg(long)]
    pub idempotency_key: Option<String>,
}

#[derive(Debug, Clone, Args)]
pub struct ListArgs {
    #[arg(long, value_delimiter = ',')]
    pub status: Vec<String>,
    /// Case-insensitive substring of the name.
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Args)]
#[group(required = true, multiple = false)]
pub struct Selector {
    #[arg(long)]
    pub gid: Option<String>,
    /// Exact download name.
    #[arg(long)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Subcommand)]
pub enum QueueCommands {
    List,
    /// Pause everything.
    Pause,
    /// Resume everything.
    Resume,
    /// Set how many downloads run at once.
    Slots {
        slots: u8,
    },
    /// Hold a batch until started again (omit the number for unassigned).
    Hold {
        batch: Option<u32>,
    },
    /// Give a batch the turn now (omit the number for unassigned).
    Start {
        batch: Option<u32>,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum HistoryCommands {
    List(ListArgs),
    Show(Selector),
    Remove(Selector),
    Purge {
        #[arg(long)]
        yes: bool,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum SpeedCommands {
    Show,
    /// Set the manual limit, e.g. 2M or unlimited, and switch to manual mode.
    Set {
        limit: String,
    },
    Mode {
        mode: ModeArg,
    },
    /// Your connection's usual speed, used for ETA projections.
    Usual {
        limit: String,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ModeArg {
    Manual,
    Scheduled,
}

#[derive(Debug, Clone, Subcommand)]
pub enum ScheduleCommands {
    Show {
        /// Show one weekday's plan instead of the every-day plan.
        #[arg(long)]
        day: Option<WeekdayArg>,
    },
    /// Replace all 24 hourly limits with a comma-separated list.
    Set {
        #[arg(value_delimiter = ',', num_args = 24)]
        limits: Vec<String>,
        #[arg(long)]
        day: Option<WeekdayArg>,
    },
    /// Set an hour range (end exclusive; may wrap past midnight).
    SetRange {
        #[arg(long)]
        from: u8,
        #[arg(long)]
        to: u8,
        #[arg(long)]
        limit: String,
        #[arg(long)]
        day: Option<WeekdayArg>,
    },
    Clear {
        #[arg(long)]
        day: Option<WeekdayArg>,
    },
    /// Use a separate plan per weekday (on) or one plan for every day (off).
    PerDay { state: OnOffArg },
    /// List your other AriaTUI machines on the tailnet.
    Machines,
    /// Take the schedule from another machine (a name or address).
    Pull {
        machine: String,
        /// Keep following it, instead of copying once.
        #[arg(long)]
        keep: bool,
    },
    /// Give this machine's schedule to another one (a name or address).
    Push {
        machine: String,
        /// Make it keep following this machine, instead of copying once.
        #[arg(long)]
        keep: bool,
    },
    /// Stop following another machine's schedule.
    Unsync,
    /// Copy one weekday's plan onto others.
    Copy {
        #[arg(long)]
        from: WeekdayArg,
        #[arg(long, value_delimiter = ',', required = true)]
        to: Vec<WeekdayArg>,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum WeekdayArg {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl WeekdayArg {
    /// 0 is Monday.
    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Debug, Clone, Copy, ValueEnum, PartialEq, Eq)]
pub enum OnOffArg {
    On,
    Off,
}

impl OnOffArg {
    pub fn on(self) -> bool {
        self == Self::On
    }
}

#[derive(Debug, Clone, Subcommand)]
pub enum RouteCommands {
    List,
    /// Show where a file name would be saved.
    Test {
        filename: String,
    },
    Add {
        #[arg(long)]
        pattern: String,
        #[arg(long)]
        directory: String,
        /// Insert before this rule index instead of at the end.
        #[arg(long)]
        before: Option<usize>,
    },
    Update {
        index: usize,
        #[arg(long)]
        pattern: Option<String>,
        #[arg(long)]
        directory: Option<String>,
    },
    Remove {
        index: usize,
    },
    Move {
        index: usize,
        #[arg(long, allow_hyphen_values = true)]
        offset: i32,
    },
    /// Where downloads go when no rule matches.
    SetDefault {
        directory: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum TorrentCommands {
    /// Every torrent in qBittorrent.
    List {
        /// Only these states, such as downloading, seeding, or stopped.
        #[arg(long, value_delimiter = ',')]
        state: Vec<String>,
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        /// Case-insensitive substring of the name.
        #[arg(long)]
        name: Option<String>,
    },
    /// A torrent's files, trackers, and peers.
    Show {
        #[arg(required_unless_present = "gid")]
        torrent: Option<String>,
        /// The same, as an option.
        #[arg(long, alias = "name", conflicts_with = "torrent")]
        gid: Option<String>,
    },
    /// Read a .torrent file or link without adding it.
    Inspect {
        source: String,
    },
    Start(Torrents),
    Stop(Torrents),
    /// Take torrents out of qBittorrent, keeping their files.
    Remove {
        #[command(flatten)]
        torrents: Torrents,
        #[arg(long)]
        delete_files: bool,
        #[arg(long)]
        yes: bool,
    },
    /// Choose files by number: what to download, skip, or fetch first.
    Files {
        torrent: String,
        #[arg(long, value_delimiter = ',')]
        skip: Vec<u32>,
        #[arg(long, value_delimiter = ',')]
        normal: Vec<u32>,
        #[arg(long, value_delimiter = ',')]
        high: Vec<u32>,
        #[arg(long, value_delimiter = ',')]
        first: Vec<u32>,
    },
    /// Speed limits, such as 2M or unlimited.
    Limit {
        #[command(flatten)]
        torrents: Torrents,
        #[arg(long)]
        down: Option<String>,
        #[arg(long)]
        up: Option<String>,
    },
    /// When to stop seeding: a number, `none`, or `global`.
    SeedLimit {
        #[command(flatten)]
        torrents: Torrents,
        #[arg(long, default_value = "global")]
        ratio: String,
        #[arg(long, default_value = "global")]
        minutes: String,
        #[arg(long, default_value = "global")]
        idle_minutes: String,
    },
    /// Set the category (leave it out for none).
    Category {
        #[command(flatten)]
        torrents: Torrents,
        #[arg(long)]
        name: Option<String>,
    },
    Tag {
        #[command(flatten)]
        torrents: Torrents,
        #[arg(long, value_delimiter = ',')]
        add: Vec<String>,
        #[arg(long, value_delimiter = ',')]
        remove: Vec<String>,
    },
    /// Move the files to another folder.
    Move {
        #[command(flatten)]
        torrents: Torrents,
        #[arg(long)]
        to: String,
    },
    Rename {
        torrent: String,
        name: String,
    },
    Queue {
        #[command(flatten)]
        torrents: Torrents,
        #[arg(long, value_enum)]
        to: QueuePlace,
    },
    /// Download pieces in order.
    Sequential {
        #[command(flatten)]
        torrents: Torrents,
        #[arg(long)]
        off: bool,
    },
    /// Ignore the queue.
    Force {
        #[command(flatten)]
        torrents: Torrents,
        #[arg(long)]
        off: bool,
    },
    /// Check the files on disk again.
    Recheck(Torrents),
    /// Ask the trackers for more peers.
    Reannounce(Torrents),
    /// Save a torrent as a .torrent file.
    Export {
        torrent: String,
        #[arg(long)]
        output: Option<PathBuf>,
    },
    Streaming {
        #[command(subcommand)]
        command: StreamingCommands,
    },
}

#[derive(Debug, Clone, Args)]
pub struct Torrents {
    /// Names, the start of a hash, or `all`.
    #[arg(required = true)]
    pub torrents: Vec<String>,
}

#[derive(Debug, Clone, Subcommand)]
pub enum QbtCommands {
    /// Connection, VPN, speed, and disk space.
    Status,
    /// Sign in, or use a qBittorrent at another address.
    Connect {
        /// Leave out to find it on this machine.
        #[arg(long, default_value = "")]
        url: String,
        #[arg(long, default_value = "admin")]
        username: String,
        /// Read the password from standard input.
        #[arg(long)]
        password_stdin: bool,
        /// Read an API key from standard input instead.
        #[arg(long, conflicts_with = "password_stdin")]
        api_key_stdin: bool,
    },
    /// Forget its address and login.
    Forget,
    /// Work with qBittorrent, or ignore it.
    Use {
        state: OnOffArg,
    },
    /// Where new torrents go.
    NewTorrents {
        to: TorrentsTo,
    },
    /// Let AriaTUI's limit and schedule cover qBittorrent.
    ShareSpeed {
        state: OnOffArg,
    },
    AlternativeLimits {
        state: OnOffArg,
    },
    /// Show its settings, or the ones matching a word.
    Settings {
        search: Option<String>,
    },
    /// Change one setting, e.g. `max_active_downloads 5`.
    Set {
        key: String,
        value: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum StreamingCommands {
    Show,
    Set {
        mode: StreamingModeArg,
        #[arg(long, default_value_t = 32)]
        head_mib: u32,
        #[arg(long, default_value_t = 4)]
        tail_mib: u32,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum StreamingModeArg {
    Off,
    StartFirst,
    StartAndEndFirst,
}

#[derive(Debug, Clone, Subcommand)]
pub enum StarlinkCommands {
    /// Whether it is online, how fast it is, and what is wrong.
    Status {
        #[arg(long)]
        watch: bool,
        #[arg(long, default_value = "2s")]
        interval: String,
    },
    /// Speed, ping, lost pings, and power over time.
    History {
        #[arg(long, value_enum, default_value = "24h")]
        window: Window,
    },
    /// Outages and warnings, newest first.
    Events {
        #[arg(long, default_value_t = 30)]
        limit: usize,
        /// Only times the connection was down.
        #[arg(long)]
        outages: bool,
        /// Also devices that moved about and the like.
        #[arg(long)]
        all: bool,
    },
    /// Devices on the router, busiest first.
    Devices,
    /// The router and its mesh nodes.
    Mesh,
    /// What blocks the dish's view, and where it should point.
    Sky,
    Set {
        /// Look for a dish at all.
        #[arg(long)]
        enabled: Option<OnOffArg>,
        /// Tell Discord about outages.
        #[arg(long)]
        alerts: Option<OnOffArg>,
        /// The dish's address; empty for the usual one.
        #[arg(long)]
        dish: Option<String>,
        /// The router's address; empty for the usual one.
        #[arg(long)]
        router: Option<String>,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum WebCommands {
    /// Listener, Tailscale, access rules, and recent devices.
    Status,
    Enable,
    Disable,
    /// Show a QR code that adds this machine to the AriaTUI phone app.
    Pair {
        /// How the phone will connect. Default: the first way that works.
        #[arg(long, value_enum)]
        via: Option<PairVia>,
        /// Change whatever settings that way of connecting needs.
        #[arg(long)]
        fix: bool,
    },
    Configure {
        #[arg(long)]
        bind: Option<String>,
        #[arg(long)]
        port: Option<u16>,
    },
    /// Let devices on your Tailscale network in (on by default).
    Tailnet {
        state: OnOffArg,
    },
    /// Let devices in a network in, e.g. 192.168.1.0/24.
    Trust {
        network: String,
    },
    Untrust {
        network: String,
    },
    /// Accept another Host name, e.g. for a reverse proxy.
    AllowHost {
        host: String,
    },
    DisallowHost {
        host: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum ServerCommands {
    /// Saved servers, and others found on the tailnet.
    List,
    /// Save a server, by address or by its pairing link.
    Add {
        address: String,
        /// What to call it. Default: its host name.
        #[arg(long, default_value = "")]
        name: String,
    },
    Remove {
        name: String,
    },
}

#[derive(Debug, Clone, Subcommand)]
pub enum WebhookCommands {
    Show,
    Configure {
        #[arg(long)]
        url: String,
        #[arg(long, value_enum, default_value = "none")]
        ping_mode: PingModeArg,
        #[arg(long)]
        ping_id: Option<String>,
    },
    Disable,
    Test,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum PingModeArg {
    None,
    Everyone,
    SpecificId,
}
