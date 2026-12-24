//! Tabs and the key bindings shown in the footer and help overlay. The
//! handlers live in `actions.rs`; this is the one list people read.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Current,
    History,
    Scheduler,
    Torrents,
    Routing,
    Webhooks,
    WebUi,
    Starlink,
}

impl Tab {
    pub const ALL: [Tab; 8] = [
        Tab::Current,
        Tab::History,
        Tab::Scheduler,
        Tab::Torrents,
        Tab::Routing,
        Tab::Webhooks,
        Tab::WebUi,
        Tab::Starlink,
    ];

    pub fn index(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Current => "Current",
            Self::History => "History",
            Self::Scheduler => "Scheduler",
            Self::Torrents => "Torrents",
            Self::Routing => "Routing",
            Self::Webhooks => "Webhooks",
            Self::WebUi => "Web UI",
            Self::Starlink => "Starlink",
        }
    }

    pub fn cycle(self, delta: isize) -> Self {
        let len = Self::ALL.len() as isize;
        Self::ALL[(self.index() as isize + delta).rem_euclid(len) as usize]
    }

    /// Bindings specific to this tab, most useful first.
    pub fn keys(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Current => &[
                ("a", "add link"),
                ("p/r", "pause/resume"),
                ("space", "toggle pause"),
                ("c", "cancel"),
                ("C", "cancel (ask)"),
                ("P/R", "pause/resume all"),
                ("J/K", "reorder"),
                ("b", "set batch"),
                ("[/]", "batch -/+"),
                ("H", "hold batch"),
                ("S", "start batch"),
                ("Q", "slots"),
                ("/", "search"),
                ("f", "filter"),
                ("s", "sort"),
                ("enter", "details"),
            ],
            Self::History => &[
                ("a", "add link"),
                ("x", "forget"),
                ("X", "clear history"),
                ("/", "search"),
                ("f", "filter"),
                ("s", "sort"),
                ("enter", "details"),
            ],
            Self::Scheduler => &[
                ("m/space", "manual/scheduled"),
                ("enter/e", "edit"),
                ("r", "new range"),
                ("y", "sync with a machine"),
                ("d/u", "make unlimited"),
            ],
            Self::Torrents => &[
                ("m/space", "cycle streaming mode"),
                ("enter/e", "edit sizes"),
                ("a", "add link"),
                ("C", "connect qBittorrent"),
            ],
            Self::Routing => &[
                ("a", "add rule"),
                ("enter/e", "edit"),
                ("d", "delete"),
                ("J/K", "reorder"),
                ("t", "test a file name"),
            ],
            Self::Webhooks => &[("enter/e", "edit"), ("t", "send test")],
            Self::WebUi => &[
                ("m/space", "enable/disable"),
                ("p", "pair a phone"),
                ("enter/e", "edit listener"),
                ("t", "toggle tailnet access"),
                ("a", "add trusted network"),
                ("A", "add allowed host"),
                ("d", "remove selected"),
            ],
            Self::Starlink => &[
                ("d", "devices/events/sky"),
                ("w", "time range"),
                ("e", "all events"),
                ("A", "outage alerts"),
                ("m", "on/off"),
            ],
        }
    }
}

/// The Torrents tab while qBittorrent is in use.
pub const QBT_KEYS: &[(&str, &str)] = &[
    ("a", "add"),
    ("space", "start/stop"),
    ("F", "files"),
    ("x", "remove"),
    ("d", "next detail"),
    ("t", "category, tags"),
    ("L", "limits"),
    ("/", "search"),
    ("f", "filter"),
    ("s", "sort"),
    ("S", "settings"),
    ("J/K", "queue"),
    ("m", "move files"),
    ("n", "rename"),
    ("o", "in order"),
    ("!", "ignore queue"),
    ("r", "more peers"),
    ("v", "check files"),
    ("T", "alternative limits"),
    ("Y", "share speed limit"),
    ("C", "connection"),
    ("enter", "details"),
];

pub const GLOBAL_KEYS: &[(&str, &str)] = &[
    ("q / ctrl-c", "quit"),
    ("?", "help"),
    ("M", "switch server"),
    ("tab/shift-tab, h/l, ←/→", "switch tab"),
    ("1-8", "jump to tab"),
    ("j/k, ↑/↓", "move"),
    ("g/G, home/end", "first/last"),
    ("pgup/pgdn", "page"),
];

pub const FORM_KEYS: &[(&str, &str)] = &[
    ("enter", "save"),
    ("tab/shift-tab, ↑/↓", "next/previous field"),
    ("←/→, space", "change a choice"),
    ("ctrl-u/ctrl-w", "clear line/word"),
    ("esc", "cancel"),
];
