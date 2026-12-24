# AriaTUI

Warning: this entire project is vibe coded. Use at your own risk.

AriaTUI is a download manager for Linux: a background daemon that drives `aria2c` and a built-in torrent engine, with a terminal UI, a browser UI, an iPhone app, a Firefox extension, and a scriptable CLI on top.

- HTTP(S), FTP, and SFTP through a supervised `aria2c`
- torrents and magnets through your qBittorrent, found and managed from every UI, or through a built-in engine when there is none
- one speed limit and schedule shared between AriaTUI and qBittorrent
- a TUI and CLI that can manage your other servers too
- numbered download batches that run one at a time
- manual or scheduled speed limits, with one plan for every day or one per weekday
- schedules copied between your machines, or kept in sync
- finish times forecast from the whole queue, your schedule, and how your connection usually does
- Starlink's speed, outages, view of the sky, devices, and mesh, when you are behind a dish
- regex folder rules
- automatic retries with backoff for failed downloads
- Discord notifications
- a web UI that devices on your Tailscale network can use without logging in
- an iPhone app that controls your machines and sends them links from the share sheet, paired with a QR code
- a qBittorrent-compatible API for Sonarr, Radarr, and similar tools

## Run

```bash
cargo run
```

This opens the TUI. If no daemon is running it offers to install a systemd user service, a system service, or start a background daemon for now. If the running daemon is from a different build, it offers to update and restart the service.

```bash
cargo run -- ui        # just the TUI
cargo run -- daemon    # the daemon in the foreground
cargo run -- --help    # everything else
```

## CLI and automation

Everything the UIs can do is also a CLI command, with JSON output for scripts and agents:

```bash
ariatui status
ariatui download add 'https://example.com/file.iso' --batch 1 --idempotency-key file-1 --json
ariatui download wait --gid 2089b05ecca3d829 --until complete,error --json
ariatui events --format jsonl
```

See [ariatui-skill.md](ariatui-skill.md) for the full guide, including exit codes and the raw request API.

## Service

```bash
ariatui service install            # user unit (runs while you're logged in, or with lingering)
ariatui service install --system   # system unit that runs as you and starts at boot
ariatui service status
ariatui service uninstall [--system]
```

The daemon shuts `aria2c` down cleanly on stop, and `aria2c` also exits if the daemon is killed outright, so downloads never keep running unsupervised. Only one daemon runs per user.

## Queue and batches

Every download can carry a batch number from `0` to `9999`, or none.

Batches run in ascending order and only one batch is in play at a time: downloads in later batches are paused by the scheduler and shown as `held`. When a batch finishes, the next one starts on its own. Downloads without a number run after every numbered batch. The slot count (1–16, default 3) is how many downloads in the batch in play transfer at once.

Holding is not pausing: a held download starts again when its batch comes up, while a download you paused yourself stays paused. You can also hold a whole batch (it waits until you start it, and later batches get their turn) or start a batch out of order.

### Parallel HTTP downloads

When a server advertises byte ranges or returns partial content, AriaTUI chooses a connection count when adding the file. It budgets one connection per 16 MiB, starting with one and topping out at eight by default. Under a speed limit it estimates how many connections can use the available bandwidth from the active slot count, the per-file limit and observed speed per connection on the same origin. The fallback estimate is 2 MiB/s per connection. aria2 enforces the actual limits and may use fewer connections.

Set `auto_connections` under `[daemon]` in `config.toml` to change the per-file ceiling (1–16) or use 0 to leave aria2 defaults intact. Supplying `--connections`, `--split` or an explicit `min-split-size` skips automatic tuning. Existing transfers keep their settings. Automatic retries use the existing retry defaults.

## Terminal UI keys

Press `?` in the TUI for this list.

| Where | Keys |
|---|---|
| Everywhere | `q`/`Ctrl-C` quit · `Tab`/`Shift-Tab`, `h`/`l`, `←`/`→` switch tab · `1`–`8` jump to a tab · `j`/`k`, `↑`/`↓` move · `g`/`G` first/last · `M` switch server · `PgUp`/`PgDn` page · paste a link to add it |
| Current | `a` add link · `p`/`r` pause/resume · `Space` toggle pause · `c` cancel (uses your saved keep/delete choice) · `C` cancel and choose · `P`/`R` pause/resume all · `J`/`K` reorder · `b` set batch · `[`/`]` batch −/+ · `H` hold batch · `S` start batch · `Q` download slots · `/` search · `f` filter · `s` sort · `Enter` details |
| History | `a` add link · `x` forget selected · `X` clear history · `/` search · `f` filter · `s` sort · `Enter` details |
| Scheduler | `m`/`Space` manual/scheduled · `y` sync with a machine · `Enter`/`e` edit the selected row · `r` new range · `d`/`u` make unlimited |
| Torrents, with qBittorrent | `a` add · `Space` start/stop · `F` files · `x` remove · `d` next detail · `t` category and tags · `L` limits · `/` search · `f` filter · `s` sort · `S` qBittorrent settings · `J`/`K` queue · `m` move files · `n` rename · `o` in order · `!` ignore the queue · `r` more peers · `v` check files · `T` alternative limits · `Y` share the speed limit · `C` connection |
| Torrents, built in | `m`/`Space` cycle streaming mode · `Enter`/`e` edit sizes · `a` add link · `C` connect qBittorrent |
| Routing | `a` add rule · `Enter`/`e` edit (including the default folder) · `d` delete · `J`/`K` reorder · `t` test a file name |
| Webhooks | `Enter`/`e` edit · `t` send a test |
| Web UI | `m`/`Space` enable/disable · `p` pair a phone · `Enter`/`e` edit listener · `t` toggle tailnet access · `a` add trusted network · `A` add allowed host · `d` remove selected |
| Starlink | `d` devices, events, sky · `w` time range · `e` all events · `A` outage alerts · `m` on/off |
| Dialogs | `Enter` save · `Tab`/`↑`/`↓` next field · `←`/`→`/`Space` change a choice · `Ctrl-U`/`Ctrl-W` clear line/word · `Esc` cancel |

The TUI never exits on errors: failed actions show a message, and if the daemon goes away it keeps the last state on screen and reconnects on its own.

### Speed and ETA estimation

Displayed speeds come from byte-counter deltas rather than aria2's instantaneous sample: isolated outliers are rejected, fast and slow averages are blended, and sustained changes become the new baseline. Short stalls decay smoothly; long stalls clear the ETA. Pauses and holds reset sampling so idle time is never averaged in.

Times left come from playing the whole queue forward 96 times over a connection that behaves like yours does. Each run follows the hourly limits, slots, batches in order, downloads that finish and free their share, servers that are no faster, qBittorrent's part of the limit, and outages. You get the likely time, the range four out of five runs land in, what holds the download back, and what to expect step by step. A size the server gave when you added a link counts before aria2 has started it.

The daemon learns how your connection does at each hour and how far off its earlier forecasts were, and corrects for both. It keeps that in `eta-model.json`; delete the file to start over. Downloads you paused yourself, or whose size nobody knows, get no forecast.

In simulated queues with batches, fluctuating lines, evening slowdowns, and outages, the forecast is typically 7.5% off, against 19% for size divided by speed. `cargo test --release forecasts_hold_up` repeats that measurement.

`ariatui download forecast` lists when everything will be done, and `--gid` shows one download's steps.

### Sharing a schedule between machines

A machine can take its schedule from another one, or send its own there: once, or by keeping in sync. Look for **Sync** next to the schedule in the web UI, the iPhone app, and a remote's settings in the Firefox extension, press `y` on the TUI's Scheduler tab, or use the CLI:

```bash
ariatui schedule machines                # your other machines, found over Tailscale
ariatui schedule pull desktop            # copy desktop's schedule here
ariatui schedule pull desktop --keep     # and keep following it
ariatui schedule push laptop --keep      # make laptop follow this machine
ariatui schedule unsync                  # stop following; the schedule stays as it is
```

The daemons do the syncing, so nothing else has to stay open. A follower asks for changes every 20 seconds, keeps the last schedule it got when the other machine is away, and can't be edited until it stops syncing. Only the hourly plans are shared: each machine keeps its own manual limit, usual speed, and choice between manual and scheduled mode.

Both machines need this version and their web UI on, and must let each other in. Machines outside your tailnet can be given by address.

## qBittorrent

When qBittorrent runs on the same machine, AriaTUI finds it and uses it for torrents. Nothing needs configuring if it lets this machine in without a login ("Bypass authentication for clients on localhost"). Otherwise every UI asks for the login once, or use:

```bash
ariatui qbittorrent status
ariatui qbittorrent connect --password-stdin          # name defaults to admin
ariatui qbittorrent connect --url nas:8080 --password-stdin
```

A name and password or an API key (qBittorrent 5.2 and later) both work. They are kept in `~/.local/state/ariatui/qbittorrent.json`, which only you can read, and never leave the daemon.

Once it is connected:

- **New magnets and `.torrent` files go to qBittorrent.** Links to `.torrent` files are read first, so you can choose files before adding. Folder rules don't apply: qBittorrent saves to its own default folder, the category's, or the one you type, and its user needs access to that.
- **If qBittorrent stops answering, new torrents are refused.** They never fall back to the built-in engine, because that one doesn't use qBittorrent's VPN. `ariatui qbittorrent new-torrents built-in` chooses the built-in engine on purpose.
- **The download limit is shared** when both run on this machine. AriaTUI's manual limit or schedule becomes the limit for the two together. While both download they split it, and whatever one can't use goes to the other. qBittorrent's own download limit stays its ceiling and comes back when AriaTUI has no limit, stops, or `ariatui qbittorrent share-speed off` is set. Its alternative limits are covered too. Upload limits are never touched.
- **VPNs are respected.** The UIs show the interface qBittorrent is bound to, whether that is up, the exit address, the port, and whether peers can connect. While it is bound to a tunnel, its port and interface can't be changed from AriaTUI, so tools that keep a forwarded port in step (such as NAT-PMP scripts) keep working.

qBittorrent's settings are available from every UI and with `ariatui qbittorrent settings`, except those that run programs or concern its own web UI.

Discord alerts cover torrents that were added through AriaTUI.

## Starlink

If the machine running AriaTUI is behind a Starlink dish, every UI shows it: a Starlink page in the web UI, a tab in the TUI, a tab in the Firefox extension's popup, a screen in the iPhone app, and `ariatui starlink` on the command line. Without a dish, none of them mention it.

- **Connection**: current download and upload, ping, lost pings, power, and charts of the last 15 minutes, 3 hours, day, week, or month
- **Sky**: what blocks the dish's view, where it points, and which way to turn it
- **Network**: the router and mesh nodes, with each device's speed, signal, and total. The router doesn't measure wired devices.
- **Events**: outages with their cause and length, warnings, and devices that moved about
- **Alerts**: anything the dish or router complains about, and optionally a Discord message after an outage of 30 seconds or more

The daemon asks the dish (`192.168.100.1`) and router over your own network, without an account, and sends nothing anywhere. It looks for a dish every minute and a half, reads it every 10 seconds, and every 2 while someone looks. If yours has other addresses, set them in the page's settings or with `ariatui starlink set --dish … --router …`. In bypass mode there is no router to ask, so devices and mesh are missing.

It only reads. Current firmware refuses changes that don't come through Starlink's own app. The dish remembers 15 minutes, so longer charts start on the day you install this. Outages the dish has recorded also go into the download forecasts.

SpaceX doesn't document this interface. The field numbers follow [Dishylink](https://github.com/DaveyHert/dishylink) (MIT).

## Other servers

The TUI manages this machine by default. Press `M` to switch to another AriaTUI: servers on your tailnet are listed by themselves, and `a` adds one by address or pairing link. The CLI does the same with `--server`:

```bash
ariatui server add nas                 # by host name, address, or pairing link
ariatui server list
ariatui --server nas                   # open the TUI on it
ariatui --server nas download list
export ARIATUI_SERVER=nas              # for everything that follows
```

This uses the other machine's web UI, so that has to be on and let this machine in. The list is in `~/.local/state/ariatui/servers.json`.

## Web UI

The web UI is off by default. Turn it on from the TUI's Web UI tab, the browser's Access page, or `ariatui web enable`. It listens on `0.0.0.0:39123` by default.

There are no passwords, PINs, or sessions. A request is let in because of where it comes from:

- **this machine**: always;
- **your tailnet**: devices on your Tailscale network, confirmed by asking the local `tailscaled` who owns the connecting address, so Tailscale's own login is what grants access. On by default; `ariatui web tailnet off` disables it;
- **trusted networks**: any CIDR ranges you add, e.g. `ariatui web trust 192.168.1.0/24`.

Everyone else gets a "not allowed" page. Because access follows the network, the server also refuses requests whose `Host` header is a public domain name (which blocks DNS-rebinding attacks from web pages) and refuses cross-site requests that change anything. If you put AriaTUI behind a reverse proxy with its own domain, allow that name with `ariatui web allow-host downloads.example.com`.

`tailscale serve` can put the web UI on HTTPS for your tailnet. Requests it forwards are judged by the device that sent them, like any other tailnet device, and requests from Tailscale Funnel (the public internet) are always refused.

The web UI and the Access page show the URL other tailnet devices should open (its MagicDNS name) and which devices used it recently.

The UI is a Preact + htm single-page app with no build step: the files in `src/web/ui/` are embedded into the binary and served with content-hashed URLs. State streams over server-sent events (`GET /api/events`; add `?delta=true` for the full state once and then only what changes), and the browser sends the same requests as the CLI to `POST /api/request`.

### qBittorrent API

Sonarr, Radarr, and similar tools can add AriaTUI as a qBittorrent download client pointing at the web UI's address and port; any username and password work. They are subject to the same access rules, so run them on this machine, on your tailnet, or in a trusted network. When AriaTUI sends torrents to a real qBittorrent, these tools see and use that one through AriaTUI; its settings stay out of their reach.

## iPhone app

`ios/` has a native app for iOS 15.2 and later. It doesn't download anything itself: it adds, watches, and manages downloads on your machines, and its share sheet takes links from any app. See [its README](ios/README.md) for installing it.

To add a machine, show its pairing code and scan it with the phone's camera or the app:

- web UI: the phone button in the top bar, or **Access → Pair a phone**;
- TUI: `p` on the Web UI tab;
- CLI: `ariatui web pair`, with `--via lan`, `--via tailscale`, or `--via https` to choose the route.

Each route has its own code:

| Route | Works | Needs |
|---|---|---|
| LAN | on the same network, unencrypted | the network to be trusted, which lets every device on it in |
| Tailscale IP | anywhere, encrypted by Tailscale | Tailscale on the phone |
| Tailscale HTTPS | anywhere, with a certificate too | HTTPS certificates turned on for your tailnet |

If a route isn't ready, the dialog says why and offers the change it needs; `--fix` does the same on the command line. For HTTPS that is `tailscale serve` on a port of its own, which needs your user to be the Tailscale operator (`sudo tailscale set --operator=$USER`). The code holds only a name and an address, so it grants nothing by itself.

## Firefox extension

There is a Firefox extension in `extensions/firefox/`; see [its README](extensions/firefox/README.md).

```bash
./scripts/package_firefox_extension.sh
```

Install the generated `.xpi`, then right-click any link, image, or video and choose **Download with AriaTUI**. The extension works with any AriaTUI that lets its browser in: the same machine, or one on your tailnet.

## Files

```text
~/.config/ariatui/config.toml        aria2c path, base download folder, polling
~/.local/state/ariatui/state.toml    settings you change at runtime
~/.local/state/ariatui/history.json  finished downloads
~/.local/state/ariatui/queue-state.json  batch numbers and holds
~/.local/state/ariatui/retry-state.json  pending retries
~/.local/state/ariatui/qbittorrent.json  qBittorrent's address and login (private to you)
~/.local/state/ariatui/eta-model.json  what the forecasts learned about your connection
~/.local/state/ariatui/starlink-history.bin  a month of the Starlink connection
~/.local/state/ariatui/servers.json  other servers you manage from here
$XDG_RUNTIME_DIR/ariatui/            the daemon socket and lock (private to you)
```

State files are written atomically. Settings files from older versions load as they are; the old web UI login settings are simply dropped.

## Notes

- Linux only
- `aria2c` must be installed; Tailscale is optional
