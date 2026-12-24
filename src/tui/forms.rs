//! Every editor in the TUI is a `Form`: a list of fields plus a `FormKind`
//! that knows how to fill the fields from the snapshot and turn them back
//! into a request. Validation runs on every keystroke (it is cheap) and the
//! first problem is shown under its field.

use crossterm::event::{KeyCode, KeyEvent};

use super::{input::TextInput, plan};
use crate::{
    api::{
        AddDownload, Request, RoutingPatch, ScheduleSync, SettingsPatch, Snapshot, SyncDirection,
        TorrentStreamingPatch, WebUiPatch, WebhookPatch,
    },
    links,
    qbt::model::{QbtLogin, Torrent, TorrentAction},
    routing::{self, RoutingRule},
    state::{self, Limit, MAX_QUEUE_BATCH, TorrentStreamingMode},
    units, web,
    webhook::{self, PingMode},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormKind {
    AddLink,
    Batch {
        gid: String,
        name: String,
    },
    Slots,
    ManualLimit,
    UsualSpeed,
    Range,
    TorrentStreaming,
    /// `None` adds a new rule.
    Rule {
        index: Option<usize>,
    },
    DefaultFolder,
    Webhook,
    Listener,
    TrustedNetwork,
    AllowedHost,
    /// Another AriaTUI server to manage from here.
    AddServer,
    /// Where qBittorrent is and how to sign in.
    Qbittorrent,
    TorrentLabels {
        hash: String,
    },
    TorrentLimits {
        hash: String,
    },
    TorrentMove {
        hash: String,
    },
    TorrentRename {
        hash: String,
    },
    FileRename {
        hash: String,
        from: String,
    },
    /// Share the schedule with a machine that wasn't found by itself.
    SyncAddress {
        push: bool,
    },
}

#[derive(Debug, Clone)]
pub enum Input {
    Text(TextInput),
    Choice {
        options: &'static [&'static str],
        selected: usize,
    },
}

#[derive(Debug, Clone)]
pub struct Field {
    pub label: &'static str,
    pub placeholder: &'static str,
    pub input: Input,
}

impl Field {
    fn text(label: &'static str, placeholder: &'static str, value: impl Into<String>) -> Self {
        Self {
            label,
            placeholder,
            input: Input::Text(TextInput::new(value)),
        }
    }

    fn secret(label: &'static str, placeholder: &'static str) -> Self {
        Self {
            label,
            placeholder,
            input: Input::Text(TextInput::secret()),
        }
    }

    fn choice(label: &'static str, options: &'static [&'static str], selected: usize) -> Self {
        Self {
            label,
            placeholder: "",
            input: Input::Choice { options, selected },
        }
    }
}

/// The first invalid field and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invalid {
    pub field: usize,
    pub message: String,
}

fn invalid(field: usize, message: impl ToString) -> Invalid {
    Invalid {
        field,
        message: message.to_string(),
    }
}

#[derive(Debug, Clone)]
pub enum Submit {
    Send(Request),
    /// An http(s) link: probe it for filename choices before adding.
    Resolve(AddDownload),
    Server {
        address: String,
        name: String,
    },
    /// Several requests; the last one decides whether the dialog closes.
    Many(Vec<Request>),
    /// Give a torrent these labels, making what doesn't exist yet.
    Labels {
        hash: String,
        category: String,
        tags: Vec<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormEvent {
    Submit,
    Close,
    None,
}

const TORRENT_MODES: &[&str] = &["Off", "Start first", "Start and end first"];
const SYNC_DIRECTIONS: &[&str] = &["Take from it", "Send to it"];
const SYNC_WAYS: &[&str] = &["Keep in sync", "Copy once"];
const PING_MODES: &[&str] = &["No ping", "@everyone", "A user or role ID"];

#[derive(Debug, Clone)]
pub struct Form {
    pub kind: FormKind,
    pub fields: Vec<Field>,
    pub focus: usize,
    /// Set once the user tried to submit, so empty fields show their errors.
    pub attempted: bool,
}

impl Form {
    /// A form for `kind`, filled from the current settings. `range` seeds the
    /// schedule range editor.
    pub fn new(kind: FormKind, snapshot: &Snapshot, range: plan::Range) -> Self {
        let s = snapshot;
        let fields = match &kind {
            FormKind::AddLink => return Self::add_link("", None),
            FormKind::Batch { gid, .. } => {
                let batch = s.find(gid).and_then(|item| item.batch);
                vec![Field::text(
                    "Batch",
                    "blank = unassigned",
                    batch.map(|b| b.to_string()).unwrap_or_default(),
                )]
            }
            FormKind::Slots => vec![Field::text(
                "Downloads at once",
                "3",
                s.queue.slots.to_string(),
            )],
            FormKind::ManualLimit => {
                vec![limit_field("Manual limit", s.scheduler.manual_limit_bps)]
            }
            FormKind::UsualSpeed => vec![limit_field(
                "Usual internet speed",
                s.scheduler.usual_internet_speed_bps,
            )],
            FormKind::Range => vec![
                Field::text("Start hour", "0-23", range.start.to_string()),
                Field::text("End hour", "1-24", range.end.to_string()),
                limit_field("Limit", range.limit),
            ],
            FormKind::TorrentStreaming => vec![
                Field::choice(
                    "Streaming mode",
                    TORRENT_MODES,
                    torrent_mode_index(s.torrents.mode),
                ),
                Field::text(
                    "Sequential buffer (MiB)",
                    "32",
                    s.torrents.head_size_mib.to_string(),
                ),
                Field::text(
                    "End-first size (MiB)",
                    "4",
                    s.torrents.tail_size_mib.to_string(),
                ),
            ],
            FormKind::Rule { index } => {
                let rule = index.and_then(|index| s.routing.rules.get(index));
                vec![
                    Field::text(
                        "Pattern (regex on the file name)",
                        r"\.iso$",
                        rule.map(|r| r.pattern.clone()).unwrap_or_default(),
                    ),
                    Field::text(
                        "Folder",
                        "~/Downloads/isos",
                        rule.map_or_else(
                            || s.routing.default_download_dir.clone(),
                            |r| r.directory.clone(),
                        ),
                    ),
                ]
            }
            FormKind::DefaultFolder => vec![Field::text(
                "Default folder",
                "~/Downloads",
                s.routing.default_download_dir.clone(),
            )],
            FormKind::Webhook => vec![
                Field::text(
                    "Discord webhook URL",
                    "blank = off",
                    s.webhooks.discord_webhook_url.clone(),
                ),
                Field::choice("Ping", PING_MODES, ping_mode_index(s.webhooks.ping_mode)),
                Field::text(
                    "User or role ID",
                    "only for the ID ping mode",
                    s.webhooks.ping_id.clone().unwrap_or_default(),
                ),
            ],
            FormKind::Listener => vec![
                Field::text("Bind address", "0.0.0.0", s.web_ui.bind_address.clone()),
                Field::text("Port", "39123", s.web_ui.port.to_string()),
            ],
            FormKind::TrustedNetwork => {
                vec![Field::text("Network", "192.168.1.0/24 or 10.0.0.5", "")]
            }
            FormKind::AllowedHost => vec![Field::text("Host name", "downloads.example.com", "")],
            FormKind::AddServer => vec![
                Field::text("Address", "a host name, address, or pairing link", ""),
                Field::text("Name", "blank = its host name", ""),
            ],
            FormKind::Qbittorrent => vec![
                Field::text(
                    "Address",
                    "blank = find it on this machine",
                    if s.qbittorrent.custom_url {
                        s.qbittorrent.url.clone()
                    } else {
                        String::new()
                    },
                ),
                Field::text("Name", "admin", ""),
                Field::secret("Password", "blank if it doesn't ask"),
                Field::secret("API key", "instead of a name and password"),
            ],
            FormKind::TorrentLabels { hash } => {
                let torrent = torrent(s, hash);
                vec![
                    Field::text("Category", "blank = none", torrent.category),
                    Field::text("Tags", "separated by commas", torrent.tags.join(", ")),
                ]
            }
            FormKind::TorrentLimits { hash } => {
                let torrent = torrent(s, hash);
                let share = |value: f64| match value {
                    -2.0 => "global".to_string(),
                    value if value < 0.0 => "none".into(),
                    value => value.to_string(),
                };
                vec![
                    limit_field("Download limit", torrent.download_limit_bps),
                    limit_field("Upload limit", torrent.upload_limit_bps),
                    Field::text("Stop at ratio", SHARE_HINT, share(torrent.ratio_limit)),
                    Field::text(
                        "Stop after seeding, minutes",
                        SHARE_HINT,
                        share(torrent.seeding_minutes_limit as f64),
                    ),
                ]
            }
            FormKind::TorrentMove { hash } => vec![Field::text(
                "New folder",
                "/path/on/that/machine",
                torrent(s, hash).save_path,
            )],
            FormKind::TorrentRename { hash } => {
                vec![Field::text("Name", "", torrent(s, hash).name)]
            }
            FormKind::FileRename { from, .. } => vec![Field::text("Name", "", file_name(from))],
            FormKind::SyncAddress { push } => vec![
                Field::text("Machine", "a name or address", ""),
                Field::choice("Direction", SYNC_DIRECTIONS, usize::from(*push)),
                Field::choice("How", SYNC_WAYS, 0),
            ],
        };
        Self {
            kind,
            fields,
            focus: 0,
            attempted: false,
        }
    }

    pub fn add_link(url: &str, batch: Option<u32>) -> Self {
        Self {
            kind: FormKind::AddLink,
            fields: vec![
                Field::text("Link", "https://…, magnet:?…, or a .torrent file", url),
                Field::text(
                    "Batch",
                    "blank = unassigned",
                    batch.map(|b| b.to_string()).unwrap_or_default(),
                ),
            ],
            focus: 0,
            attempted: false,
        }
    }

    pub fn title(&self) -> String {
        match &self.kind {
            FormKind::AddLink => "Add download".into(),
            FormKind::Batch { name, .. } => format!("Batch for {name}"),
            FormKind::Slots => "Download slots".into(),
            FormKind::ManualLimit => "Manual speed limit".into(),
            FormKind::UsualSpeed => "Usual internet speed".into(),
            FormKind::Range => "Schedule range".into(),
            FormKind::TorrentStreaming => "Torrent streaming".into(),
            FormKind::Rule { index: None } => "New folder rule".into(),
            FormKind::Rule { index: Some(index) } => format!("Folder rule {}", index + 1),
            FormKind::DefaultFolder => "Default folder".into(),
            FormKind::Webhook => "Discord webhook".into(),
            FormKind::Listener => "Web UI listener".into(),
            FormKind::TrustedNetwork => "Add trusted network".into(),
            FormKind::AllowedHost => "Add allowed host".into(),
            FormKind::AddServer => "Add a server".into(),
            FormKind::Qbittorrent => "Connect to qBittorrent".into(),
            FormKind::TorrentLabels { .. } => "Category and tags".into(),
            FormKind::TorrentLimits { .. } => "Torrent limits".into(),
            FormKind::TorrentMove { .. } => "Move files".into(),
            FormKind::TorrentRename { .. } => "Rename torrent".into(),
            FormKind::FileRename { .. } => "Rename file".into(),
            FormKind::SyncAddress { .. } => "Sync schedule".into(),
        }
    }

    pub fn intro(&self) -> &'static str {
        match self.kind {
            FormKind::AddLink => {
                "Paste a link, a magnet, or the path of a .torrent file. Lower batch numbers download first; links sharing a number download together."
            }
            FormKind::Batch { .. } => {
                "Downloads sharing a batch number transfer together. Batches run lowest number first; unassigned downloads go last."
            }
            FormKind::Slots => "How many downloads may transfer at once inside a batch.",
            FormKind::ManualLimit | FormKind::UsualSpeed => {
                "Examples: 10M, 10 mb/s, 512K, 1.5 MiB/s, unlimited."
            }
            FormKind::Range => {
                "Hours run from the start hour up to (not including) the end hour. Limits: 10M, 512K, unlimited."
            }
            FormKind::TorrentStreaming => {
                "Applies to new magnet and .torrent downloads. Streaming reads files in order so playback can start early."
            }
            FormKind::Rule { .. } => {
                "The first rule whose regex matches the file name picks the folder; otherwise the default folder is used."
            }
            FormKind::DefaultFolder => "Where downloads go when no folder rule matches.",
            FormKind::Webhook => "Posts to Discord when downloads finish, fail, or are removed.",
            FormKind::Listener => {
                "Use 127.0.0.1 for this machine only, or 0.0.0.0 to listen on every network."
            }
            FormKind::TrustedNetwork => {
                "Every device in this network can use the web UI without signing in."
            }
            FormKind::AllowedHost => {
                "Extra Host names the web UI answers to, for reverse proxies or custom DNS. *.example.com matches subdomains."
            }
            FormKind::AddServer => {
                "The other machine's web UI must be on and let this one in, which it does over Tailscale unless you changed that."
            }
            FormKind::Qbittorrent => {
                "The login is kept in a file only you can read. Leave it blank if qBittorrent lets this machine in."
            }
            FormKind::TorrentLabels { .. } => "A category that doesn't exist yet is created.",
            FormKind::TorrentLimits { .. } => {
                "Limits: 10M, 512K, unlimited. Seeding: a number, none, or global for qBittorrent's own setting."
            }
            FormKind::TorrentMove { .. } => {
                "qBittorrent moves the files itself, so its user needs access to the folder."
            }
            FormKind::TorrentRename { .. } => "Changes the name in the list, not the files.",
            FormKind::FileRename { .. } => "Renames the file on disk.",
            FormKind::SyncAddress { .. } => {
                "The other machine's web UI must be on and let this one in."
            }
        }
    }

    pub fn text(&self, field: usize) -> &str {
        match self.fields.get(field).map(|f| &f.input) {
            Some(Input::Text(input)) => input.trimmed(),
            _ => "",
        }
    }

    pub fn selected(&self, field: usize) -> usize {
        match self.fields.get(field).map(|f| &f.input) {
            Some(Input::Choice { selected, .. }) => *selected,
            _ => 0,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> FormEvent {
        let count = self.fields.len();
        match key.code {
            KeyCode::Esc => return FormEvent::Close,
            KeyCode::Enter => return FormEvent::Submit,
            KeyCode::Tab | KeyCode::Down => self.focus = (self.focus + 1) % count,
            KeyCode::BackTab | KeyCode::Up => self.focus = (self.focus + count - 1) % count,
            _ => match &mut self.fields[self.focus].input {
                Input::Text(input) => {
                    input.handle_key(key);
                }
                Input::Choice { options, selected } => {
                    let len = options.len();
                    match key.code {
                        KeyCode::Left | KeyCode::Char('h') => {
                            *selected = (*selected + len - 1) % len
                        }
                        KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(' ') => {
                            *selected = (*selected + 1) % len;
                        }
                        _ => {}
                    }
                }
            },
        }
        FormEvent::None
    }

    pub fn paste(&mut self, text: &str) {
        if let Input::Text(input) = &mut self.fields[self.focus].input {
            input.insert_str(text);
        }
    }

    /// Validate the fields and build what submitting would send.
    pub fn submit(&self, snapshot: &Snapshot) -> Result<Submit, Invalid> {
        let settings = |patch: SettingsPatch| Ok(Submit::Send(Request::UpdateSettings(patch)));
        match &self.kind {
            FormKind::AddLink => {
                let url = self.text(0);
                if !links::is_torrent_path(url) {
                    links::classify(url).map_err(|e| invalid(0, e))?;
                }
                let batch = parse_batch(self.text(1)).map_err(|e| invalid(1, e))?;
                let add = AddDownload {
                    url: url.to_string(),
                    batch,
                    ..Default::default()
                };
                Ok(if links::is_http(url) {
                    Submit::Resolve(add)
                } else {
                    Submit::Send(Request::AddDownload(add))
                })
            }
            FormKind::Batch { gid, .. } => {
                let batch = parse_batch(self.text(0)).map_err(|e| invalid(0, e))?;
                Ok(Submit::Send(Request::SetBatch {
                    gid: gid.clone(),
                    batch,
                }))
            }
            FormKind::Slots => {
                let slots = self
                    .text(0)
                    .parse::<u8>()
                    .ok()
                    .and_then(|slots| state::validate_queue_slots(slots).ok())
                    .ok_or_else(|| {
                        invalid(
                            0,
                            format!(
                                "enter a whole number from {} to {}",
                                state::MIN_QUEUE_SLOTS,
                                state::MAX_QUEUE_SLOTS
                            ),
                        )
                    })?;
                settings(SettingsPatch {
                    queue_slots: Some(slots),
                    ..Default::default()
                })
            }
            FormKind::ManualLimit => settings(SettingsPatch {
                manual_limit: Some(self.limit(0)?),
                ..Default::default()
            }),
            FormKind::UsualSpeed => settings(SettingsPatch {
                usual_internet_speed: Some(self.limit(0)?),
                ..Default::default()
            }),
            FormKind::Range => {
                let range = self.range()?;
                settings(plan::patch_with(&snapshot.scheduler, range))
            }
            FormKind::TorrentStreaming => {
                let size = |field: usize, label: &str| {
                    let value = self
                        .text(field)
                        .parse::<u32>()
                        .map_err(|_| invalid(field, "enter a whole number of MiB"))?;
                    state::validate_torrent_size_mib(value, label)
                        .map_err(|e| invalid(field, e))?;
                    Ok(value)
                };
                settings(SettingsPatch {
                    torrent_streaming: Some(TorrentStreamingPatch {
                        mode: TORRENT_MODE_VALUES[self.selected(0)],
                        head_size_mib: size(1, "sequential buffer")?,
                        tail_size_mib: size(2, "end-first size")?,
                    }),
                    ..Default::default()
                })
            }
            FormKind::Rule { index } => {
                let rule = RoutingRule {
                    pattern: self.text(0).to_string(),
                    directory: self.text(1).to_string(),
                };
                routing::validate_directory(&rule.directory).map_err(|e| invalid(1, e))?;
                routing::validate_rule(&rule).map_err(|e| invalid(0, e))?;
                let mut rules = snapshot.routing.rules.clone();
                match index.filter(|index| *index < rules.len()) {
                    Some(index) => rules[index] = rule,
                    None => rules.push(rule),
                }
                settings(routing_patch(&snapshot.routing.default_download_dir, rules))
            }
            FormKind::DefaultFolder => {
                routing::validate_directory(self.text(0)).map_err(|e| invalid(0, e))?;
                settings(routing_patch(self.text(0), snapshot.routing.rules.clone()))
            }
            FormKind::Webhook => {
                let url = self.text(0);
                webhook::validate_url(url).map_err(|e| invalid(0, e))?;
                let ping_mode = PING_MODE_VALUES[self.selected(1)];
                webhook::validate_ping_id(ping_mode, self.text(2)).map_err(|e| invalid(2, e))?;
                settings(SettingsPatch {
                    webhook: Some(WebhookPatch {
                        discord_webhook_url: url.to_string(),
                        ping_mode,
                        ping_id: (ping_mode == PingMode::SpecificId)
                            .then(|| self.text(2).to_string()),
                    }),
                    ..Default::default()
                })
            }
            FormKind::Listener => {
                web::validate_bind_address(self.text(0)).map_err(|e| invalid(0, e))?;
                let port = self
                    .text(1)
                    .parse::<u16>()
                    .ok()
                    .filter(|port| *port > 0)
                    .ok_or_else(|| invalid(1, "port must be between 1 and 65535"))?;
                settings(web_patch(WebUiPatch {
                    bind_address: Some(self.text(0).to_string()),
                    port: Some(port),
                    ..Default::default()
                }))
            }
            FormKind::TrustedNetwork => {
                let network = web::access::parse_network(self.text(0))
                    .map_err(|e| invalid(0, e))?
                    .to_string();
                let mut networks = snapshot.web_ui.trusted_networks.clone();
                if networks.contains(&network) {
                    return Err(invalid(0, format!("{network} is already trusted")));
                }
                networks.push(network);
                settings(web_patch(WebUiPatch {
                    trusted_networks: Some(networks),
                    ..Default::default()
                }))
            }
            FormKind::AllowedHost => {
                let host = self.text(0).to_ascii_lowercase();
                web::access::validate_host(&host).map_err(|e| invalid(0, e))?;
                let mut hosts = snapshot.web_ui.allowed_hosts.clone();
                if hosts.contains(&host) {
                    return Err(invalid(0, format!("{host} is already allowed")));
                }
                hosts.push(host);
                settings(web_patch(WebUiPatch {
                    allowed_hosts: Some(hosts),
                    ..Default::default()
                }))
            }
            FormKind::AddServer => match self.text(0) {
                "" => Err(invalid(0, "type an address")),
                address => Ok(Submit::Server {
                    address: address.to_string(),
                    name: self.text(1).to_string(),
                }),
            },
            FormKind::Qbittorrent => Ok(Submit::Send(Request::ConnectQbittorrent(QbtLogin {
                url: self.text(0).to_string(),
                username: match self.text(1) {
                    "" if !self.text(2).is_empty() => "admin".into(),
                    name => name.to_string(),
                },
                password: self.text(2).to_string(),
                api_key: self.text(3).to_string(),
            }))),
            FormKind::TorrentLabels { hash } => Ok(Submit::Labels {
                hash: hash.clone(),
                category: self.text(0).to_string(),
                tags: self
                    .text(1)
                    .split(',')
                    .map(|tag| tag.trim().to_string())
                    .filter(|tag| !tag.is_empty())
                    .collect(),
            }),
            FormKind::TorrentLimits { hash } => {
                let share = |field: usize| match self.text(field) {
                    "global" => Ok(-2.0),
                    "" | "none" | "unlimited" => Ok(-1.0),
                    text => text
                        .parse::<f64>()
                        .ok()
                        .filter(|number| *number >= 0.0)
                        .ok_or_else(|| invalid(field, "type a number, none, or global")),
                };
                Ok(Submit::Many(vec![
                    on_torrent(
                        hash,
                        TorrentAction::ShareLimits {
                            ratio: share(2)?,
                            seeding_minutes: share(3)? as i64,
                            inactive_minutes: torrent(snapshot, hash).inactive_minutes_limit,
                        },
                    ),
                    on_torrent(
                        hash,
                        TorrentAction::Limits {
                            download: Some(self.limit(0)?),
                            upload: Some(self.limit(1)?),
                        },
                    ),
                ]))
            }
            FormKind::TorrentMove { hash } => Ok(Submit::Send(on_torrent(
                hash,
                TorrentAction::MoveTo {
                    path: self.text(0).to_string(),
                },
            ))),
            FormKind::TorrentRename { hash } => {
                let name = self.text(0).to_string();
                if name.is_empty() {
                    return Err(invalid(0, "type a name"));
                }
                Ok(Submit::Send(on_torrent(
                    hash,
                    TorrentAction::Rename { name },
                )))
            }
            FormKind::FileRename { hash, from } => {
                let name = links::validate_filename(self.text(0)).map_err(|e| invalid(0, e))?;
                let to = match from.rsplit_once('/') {
                    Some((folder, _)) => format!("{folder}/{name}"),
                    None => name.to_string(),
                };
                let action = TorrentAction::RenameFile {
                    from: from.clone(),
                    to,
                };
                Ok(Submit::Send(on_torrent(hash, action)))
            }
            FormKind::SyncAddress { .. } => {
                if self.text(0).is_empty() {
                    return Err(invalid(0, "name the other machine"));
                }
                Ok(Submit::Send(Request::SyncSchedule(ScheduleSync {
                    machine: self.text(0).to_string(),
                    direction: match self.selected(1) {
                        0 => SyncDirection::Pull,
                        _ => SyncDirection::Push,
                    },
                    keep: self.selected(2) == 0,
                })))
            }
        }
    }

    /// A confirmation of what the current input means, when it is valid.
    pub fn preview(&self) -> Option<String> {
        match &self.kind {
            FormKind::AddLink => {
                let batch = parse_batch(self.text(1)).ok()?;
                if !links::is_torrent_path(self.text(0)) {
                    links::classify(self.text(0)).ok()?;
                }
                Some(match batch {
                    Some(batch) => format!("Joins batch {batch}"),
                    None => "Unassigned: downloads after every numbered batch".into(),
                })
            }
            FormKind::Batch { .. } => match parse_batch(self.text(0)).ok()? {
                Some(batch) => Some(format!("Moves to batch {batch}")),
                None => Some("Unassigned: downloads after every numbered batch".into()),
            },
            FormKind::ManualLimit | FormKind::UsualSpeed => {
                units::describe_limit_input(self.text(0)).ok()
            }
            FormKind::Range => {
                let range = self.range().ok()?;
                Some(format!(
                    "{:02}:00–{:02}:00 at {}",
                    range.start,
                    range.end,
                    units::format_limit(range.limit)
                ))
            }
            FormKind::Rule { .. } | FormKind::DefaultFolder => {
                let field = self.fields.len() - 1;
                routing::validate_directory(self.text(field))
                    .ok()
                    .map(|path| format!("Saves into {}", path.display()))
            }
            FormKind::Webhook if self.text(0).is_empty() => {
                Some("Notifications are off while the URL is blank".into())
            }
            FormKind::TrustedNetwork => web::access::parse_network(self.text(0))
                .ok()
                .map(|net| format!("Trusts {net}")),
            _ => None,
        }
    }

    fn limit(&self, field: usize) -> Result<Limit, Invalid> {
        Limit::parse(self.text(field)).map_err(|e| invalid(field, e))
    }

    fn range(&self) -> Result<plan::Range, Invalid> {
        let start = plan::parse_hour(self.text(0), false).map_err(|e| invalid(0, e))?;
        let end = plan::parse_hour(self.text(1), true).map_err(|e| invalid(1, e))?;
        if end <= start {
            return Err(invalid(1, "end hour must be after the start hour"));
        }
        Ok(plan::Range {
            start,
            end,
            limit: self.limit(2)?.bps(),
        })
    }
}

const SHARE_HINT: &str = "a number, none, or global";

fn torrent(snapshot: &Snapshot, hash: &str) -> Torrent {
    let found = snapshot.qbt_torrents.iter().find(|t| t.hash == hash);
    found.cloned().unwrap_or_default()
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn on_torrent(hash: &str, action: TorrentAction) -> Request {
    Request::Torrents {
        hashes: vec![hash.to_string()],
        action,
    }
}

fn limit_field(label: &'static str, bps: Option<u64>) -> Field {
    Field::text(label, "10M or unlimited", units::format_limit(bps))
}

fn parse_batch(input: &str) -> Result<Option<u32>, String> {
    state::parse_batch_input(input).ok_or_else(|| {
        format!("batch must be a whole number from 0 to {MAX_QUEUE_BATCH}, or blank")
    })
}

pub fn routing_patch(default_dir: &str, rules: Vec<RoutingRule>) -> SettingsPatch {
    SettingsPatch {
        routing: Some(RoutingPatch {
            default_download_dir: default_dir.to_string(),
            rules,
        }),
        ..Default::default()
    }
}

pub fn web_patch(patch: WebUiPatch) -> SettingsPatch {
    SettingsPatch {
        web_ui: Some(patch),
        ..Default::default()
    }
}

const TORRENT_MODE_VALUES: [TorrentStreamingMode; 3] = [
    TorrentStreamingMode::Off,
    TorrentStreamingMode::StartFirst,
    TorrentStreamingMode::StartAndEndFirst,
];
const PING_MODE_VALUES: [PingMode; 3] = [PingMode::None, PingMode::Everyone, PingMode::SpecificId];

fn torrent_mode_index(mode: TorrentStreamingMode) -> usize {
    TORRENT_MODE_VALUES
        .iter()
        .position(|m| *m == mode)
        .unwrap_or(0)
}

fn ping_mode_index(mode: PingMode) -> usize {
    PING_MODE_VALUES
        .iter()
        .position(|m| *m == mode)
        .unwrap_or(0)
}

pub fn torrent_mode_label(mode: TorrentStreamingMode) -> &'static str {
    TORRENT_MODES[torrent_mode_index(mode)]
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyModifiers;

    use super::*;

    fn type_into(form: &mut Form, text: &str) {
        for ch in text.chars() {
            form.handle_key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE));
        }
    }

    #[test]
    fn add_link_validates_each_field_and_resolves_http() {
        let snapshot = Snapshot::default();
        let mut form = Form::new(FormKind::AddLink, &snapshot, plan::Range::WHOLE_DAY);
        assert_eq!(form.submit(&snapshot).unwrap_err().field, 0);

        type_into(&mut form, "https://example.com/a.iso");
        form.handle_key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        type_into(&mut form, "abc");
        assert_eq!(form.submit(&snapshot).unwrap_err().field, 1);

        form.handle_key(KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL));
        type_into(&mut form, "2");
        match form.submit(&snapshot).unwrap() {
            Submit::Resolve(add) => assert_eq!(add.batch, Some(2)),
            other => panic!("expected a resolve, got {other:?}"),
        }
    }

    #[test]
    fn magnets_are_added_without_probing() {
        let snapshot = Snapshot::default();
        let mut form = Form::new(FormKind::AddLink, &snapshot, plan::Range::WHOLE_DAY);
        form.paste("magnet:?xt=urn:btih:abc\n");
        assert!(matches!(
            form.submit(&snapshot),
            Ok(Submit::Send(Request::AddDownload(_)))
        ));
    }

    #[test]
    fn webhook_form_only_needs_an_id_for_the_id_ping_mode() {
        let snapshot = Snapshot::default();
        let mut form = Form::new(FormKind::Webhook, &snapshot, plan::Range::WHOLE_DAY);
        type_into(&mut form, "https://example.com/hook");
        assert_eq!(form.submit(&snapshot).unwrap_err().field, 0);

        form.fields[0].input = Input::Text(TextInput::new("https://discord.com/api/webhooks/1/x"));
        form.focus = 1;
        form.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(form.selected(1), 2, "choices wrap around");
        assert_eq!(form.submit(&snapshot).unwrap_err().field, 2);

        form.fields[2].input = Input::Text(TextInput::new("1234"));
        let Ok(Submit::Send(Request::UpdateSettings(patch))) = form.submit(&snapshot) else {
            panic!("expected a settings update");
        };
        let hook = patch.webhook.unwrap();
        assert_eq!(hook.ping_mode, PingMode::SpecificId);
        assert_eq!(hook.ping_id.as_deref(), Some("1234"));
    }

    #[test]
    fn range_editor_rejects_backwards_hours() {
        let snapshot = Snapshot::default();
        let range = plan::Range {
            start: 9,
            end: 5,
            limit: Some(1024),
        };
        let form = Form::new(FormKind::Range, &snapshot, range);
        assert_eq!(form.submit(&snapshot).unwrap_err().field, 1);
    }

    #[test]
    fn trusted_networks_are_normalized_and_deduplicated() {
        let mut snapshot = Snapshot::default();
        snapshot.web_ui.trusted_networks = vec!["10.0.0.0/8".into()];
        let mut form = Form::new(FormKind::TrustedNetwork, &snapshot, plan::Range::WHOLE_DAY);
        type_into(&mut form, "10.1.2.3/8");
        assert!(
            form.submit(&snapshot)
                .unwrap_err()
                .message
                .contains("already")
        );

        let mut form = Form::new(FormKind::TrustedNetwork, &snapshot, plan::Range::WHOLE_DAY);
        type_into(&mut form, "192.168.1.7/24");
        let Ok(Submit::Send(Request::UpdateSettings(patch))) = form.submit(&snapshot) else {
            panic!("expected a settings update");
        };
        assert_eq!(
            patch.web_ui.unwrap().trusted_networks.unwrap(),
            vec!["10.0.0.0/8".to_string(), "192.168.1.0/24".to_string()]
        );
    }
}
