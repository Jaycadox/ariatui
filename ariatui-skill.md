# AriaTUI CLI skill

Use the `ariatui` CLI to inspect and control the local AriaTUI download daemon. Prefer it over editing `config.toml`, `state.toml`, or aria2 session files, which the daemon owns while it runs.

## Rules for agents

1. Use `--json` for one-shot commands and `--format jsonl` for streams. Never parse human output.
2. Select downloads by `--gid` for anything that changes them; `--name` fails when ambiguous.
3. Give every retried `download add` a stable `--idempotency-key`.
4. Use `download wait` instead of polling `download list`.
5. `download cancel` keeps files unless `--delete-files --yes` is given.
6. Check the exit status as well as the `ok` field.

## Connection and output

The CLI talks to the current user's daemon over a private Unix socket. Override it with `--socket PATH` or `ARIATUI_SOCKET`. `--timeout` (default `10s`) bounds each daemon request.

```bash
ariatui status --json
ariatui doctor --json
ariatui capabilities --json
```

Successful JSON output:

```json
{"api_version":"2","ok":true,"command":"status","data":{}}
```

Failures print `{"api_version":"2","ok":false,"error":{"code":"...","message":"...","retryable":false}}` and exit with:

| exit | code | meaning |
|---|---|---|
| 2 | `invalid_input` | bad arguments, or the daemon rejected the values |
| 3 | `unavailable` | daemon or aria2 unreachable, or a timeout (retryable) |
| 4 | `not_found` | no such download or rule |
| 6 | `forbidden` | the socket belongs to another user |
| 8 | `internal` | anything else (retryable) |

## Inspect downloads

```bash
ariatui download list --json
ariatui download list --status active,waiting --name iso --json
ariatui history list --status error --json
ariatui download show --gid 2089b05ecca3d829 --json
ariatui download files --gid 2089b05ecca3d829 --json
ariatui torrent show torrent:3 --json
```

When something will be done:

```bash
ariatui download forecast --json                    # everything, with likely/early/late in seconds
ariatui download forecast --gid 2089b05ecca3d829 --json   # one, step by step; a torrent is qbt:<hash>
```

## Add downloads

```bash
ariatui download add 'https://example.com/archive.iso' \
  --dir "$HOME/Downloads/ISOs" \
  --output-name archive.iso \
  --batch 2 \
  --idempotency-key task-482-download-1 \
  --json

ariatui download add 'magnet:?xt=urn:btih:...' --idempotency-key task-482-torrent-1 --json
```

Without `--dir`, folder rules pick the destination; without `--output-name`, the server's suggested name is used. The reply's `data` has `gid`, `name`, `directory`, `created` (false when an idempotency key matched), and `download`.

See what a link resolves to (kind, size, filename candidates) before adding:

```bash
ariatui download resolve 'https://example.com/latest' --json
```

Curated aria2 options, plus an escape hatch for the rest (`dir`, `out`, and `pause` are set by their own flags):

```bash
ariatui download add "$URL" \
  --header 'Authorization: Bearer ...' \
  --referer 'https://example.com/' \
  --user-agent 'automation/1.0' \
  --checksum 'sha-256=0123abcd...' \
  --connections 8 --split 8 \
  --max-download-limit '12M' \
  --aria2-option auto-file-renaming=false \
  --paused --dry-run --json
```

## Control and wait

```bash
ariatui download pause --gid "$GID" --json
ariatui download resume --gid "$GID" --json
ariatui download move --gid "$GID" --offset -1 --json
ariatui download batch --gid "$GID" --batch 3 --json
ariatui download wait --gid "$GID" --until complete,error --wait-timeout 2h --json

ariatui download cancel --gid "$GID" --json
ariatui download cancel --gid "$GID" --delete-files --yes --json
ariatui history remove --gid "$GID" --json
ariatui history purge --yes --json
```

## Queue and batches

Batches run lowest number first; unassigned downloads run after every numbered batch. Only one batch is in play at a time, with `slots` downloads transferring at once.

```bash
ariatui queue list --json
ariatui queue slots 4 --json
ariatui queue hold 2 --json     # keep batch 2 paused until started
ariatui queue start 2 --json    # run batch 2 now; others wait their turn
ariatui queue hold --json       # no number: the unassigned batch
ariatui queue pause --json      # pause everything
ariatui queue resume --json
```

## Events

`events` follows the daemon's live state and prints one line per change: `download.added`, `download.status`, `download.completed`, `download.failed`.

```bash
ariatui events --format jsonl
ariatui events --count 1 --format jsonl
```

## Speed and schedules

```bash
ariatui speed show --json
ariatui speed set 10M --json          # manual limit; switches to manual mode
ariatui speed set unlimited --json
ariatui speed usual 100M --json       # your line speed, for ETA projections
ariatui speed mode scheduled --json

ariatui schedule show --json
ariatui schedule set-range --from 8 --to 18 --limit 10M --json
ariatui schedule clear --json
ariatui schedule per-day on --json
ariatui schedule set-range --day mon --from 9 --to 17 --limit 1M --json
ariatui schedule copy --from mon --to tue,wed,thu,fri --json
ariatui schedule machines --json                      # your other AriaTUI machines
ariatui schedule pull desktop --keep --json           # follow desktop's schedule; without --keep, copy once
ariatui schedule push laptop --json                   # send this schedule there; --keep makes it follow
ariatui schedule unsync --json                        # stop following
```

## Folder rules

Rules are regexes on the file name; the first match wins and the default folder catches the rest.

```bash
ariatui route list --json
ariatui route test 'Show.S01E01.mkv' --json
ariatui route add --pattern '\.(mkv|mp4)$' --directory ~/Videos --json
ariatui route update 0 --directory ~/Media --json
ariatui route move 1 --offset -1 --json
ariatui route remove 0 --json
ariatui route set-default ~/Downloads --json
```

## Torrents

```bash
ariatui torrent list --state downloading --json     # torrents in qBittorrent
ariatui torrent inspect ./show.torrent --json       # its files, without adding it
ariatui download add ./show.torrent --category tv --files 0,2 --json
ariatui torrent show c540de11 --json                # files, trackers, peers; a name or the start of a hash
ariatui torrent stop c540de11                       # also: start, recheck, reannounce, force, sequential
ariatui torrent files c540de11 --skip 3,4 --first 0
ariatui torrent limit c540de11 --down 5M --up 500K
ariatui torrent seed-limit c540de11 --ratio 2 --minutes 600
ariatui torrent category c540de11 --name tv
ariatui torrent tag c540de11 --add keep
ariatui torrent move c540de11 --to /srv/media
ariatui torrent remove c540de11                     # keeps files; --delete-files --yes deletes them
```

Magnets and `.torrent` files go to qBittorrent when this machine uses it, and get GIDs like `qbt:<hash>` that `download show`, `pause`, `resume`, `cancel` and `wait` accept. If qBittorrent isn't answering, adding a torrent fails on purpose: don't work around that with `--to built-in`, which bypasses its VPN, unless the user asks.

```bash
ariatui qbittorrent status --json                   # connection, VPN, port, speeds, free space
ariatui qbittorrent settings queue --json           # its settings, filtered by a word
ariatui qbittorrent set max_active_downloads 5
ariatui qbittorrent share-speed on                  # one limit and schedule for both
```

For the built-in engine:

```bash
ariatui torrent show torrent:3 --json
ariatui torrent streaming show --json
ariatui torrent streaming set start-first --json   # fetch pieces in order for playback
```

## Starlink

Read-only facts about the dish and router the daemon's machine is behind. Exit code 4 means there is none.

```bash
ariatui starlink status --json                      # online, speeds, ping, alerts, outages today
ariatui starlink history --window 24h --json        # 15m, 3h, 24h, 7d, 30d
ariatui starlink events --outages --limit 20 --json
ariatui starlink devices --json
ariatui starlink mesh --json
ariatui starlink sky --json                         # obstructions and which way to turn the dish
ariatui starlink set --alerts on                    # also --enabled, --dish, --router
```

`starlink status` always succeeds; look at `present`. Speeds are bits per second here, unlike everywhere else.

## Web UI and access

The web UI has no passwords. It lets in this machine, devices on your Tailscale network (verified with the local tailscaled), and any networks you trust.

```bash
ariatui web status --json             # listener, Tailscale URL, rules, recent devices
ariatui web enable --json
ariatui web configure --bind 0.0.0.0 --port 39123 --json
ariatui web tailnet off --json
ariatui web trust 192.168.1.0/24 --json
ariatui web untrust 192.168.1.0/24 --json
ariatui web allow-host downloads.example.com --json   # for a reverse proxy
ariatui web pair --via tailscale --json               # link for the phone app; also lan, https; --fix changes what it needs
ariatui web disallow-host downloads.example.com --json
ariatui web disable --json
```

## Webhooks

```bash
ariatui webhook show --json
ariatui webhook configure --url 'https://discord.com/api/webhooks/...' --ping-mode none --json
ariatui webhook test --json
ariatui webhook disable --json
```

## Other servers

```bash
ariatui server list --json                          # saved, and found on the tailnet
ariatui server add nas --json
ariatui --server nas download list --json           # any command, on that server
```

Folders are read by the server the command runs on.

## Raw API

`ariatui api` sends one daemon request and `ariatui batch` sends a JSON array of them. Requests look like `{"method": "...", "params": {...}}`; methods include `get_snapshot`, `resolve_url`, `add_download`, `pause`, `resume`, `cancel`, `remove_history`, `move_download`, `set_batch`, `hold_batch`, `start_batch`, `pause_all`, `resume_all`, `purge_history`, `update_settings`, `test_webhook`, `enable_https`, `find_machines`, `sync_schedule`, and `stop_schedule_sync`. The web UI accepts the same JSON at `POST /api/request`.

```bash
ariatui api '{"method":"get_snapshot"}' --json
ariatui api '{"method":"update_settings","params":{"queue_slots":2,"manual_limit":"5M"}}' --json
echo '[{"method":"pause_all"},{"method":"resume_all"}]' | ariatui batch --stop-on-error --json
```

## Daemon and service

```bash
ariatui daemon                       # run in the foreground
ariatui service install --json       # user unit, enabled and started
ariatui service install --system     # system unit running as you, starts at boot
ariatui service restart
ariatui service status
ariatui service uninstall
```

`ariatui` with no arguments (or `ariatui ui`) opens the terminal UI.
