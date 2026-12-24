// Torrents: everything qBittorrent has, live, with its files, trackers, peers
// and limits one click away.
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import {
  html, Icon, appState, samples, request, useStore, useAction, useHotkey, useLocal, toast, toastError, copyText,
  formatBytes, formatSpeed, formatCap, formatEta, formatLimit, parseLimit, pct, pctLabel, plural, shortLimit,
} from "./lib.js";
import {
  Button, Badge, Card, Dialog, Popover, MenuItem, Progress, Sparkline, Segmented, SearchBox, SortSelect, Highlight, Empty,
  SpeedInput, StatusLine, Field, Spinner, LiveDot,
} from "./components.js";
import { FileTree } from "./files.js";
import { BuiltInTorrents } from "./settings.js";
import { ConnectCard, QbtSettingsDialog } from "./qbt-settings.js";
import { openAdd } from "./add.js";
import { ForecastPanel } from "./forecast.js";

/* ---------------- states ---------------- */
// [label, badge look, progress look]
const STATES = {
  downloading: ["downloading", "active", "active"],
  metadata: ["finding files", "info", "waiting"],
  stalled: ["stalled", "waiting", "waiting"],
  queued: ["queued", "waiting", "waiting"],
  stopped: ["stopped", "paused", "paused"],
  seeding: ["seeding", "info", "seeding"],
  idle: ["idle", "", "seeding-idle"],
  queued_seed: ["queued", "", "seeding-idle"],
  done: ["done", "complete", "done"],
  checking: ["checking", "held", "held"],
  moving: ["moving", "held", "held"],
  error: ["error", "error", "error"],
  missing_files: ["files missing", "error", "error"],
  unknown: ["unknown", "", ""],
};
const look = (torrent) => STATES[torrent.state] || STATES.unknown;

export const isDownloading = (torrent) => ["downloading", "metadata", "stalled", "queued"].includes(torrent.state);
const isSeeding = (torrent) => ["seeding", "idle", "queued_seed"].includes(torrent.state);
const isStopped = (torrent) => torrent.state === "stopped" || torrent.state === "done";
const isActive = (torrent) => torrent.download_speed_bps > 0 || torrent.upload_speed_bps > 0;
const isProblem = (torrent) => torrent.state === "error" || torrent.state === "missing_files";

const FILTERS = [
  { value: "all", label: "All", test: () => true },
  { value: "downloading", label: "Downloading", test: isDownloading },
  { value: "seeding", label: "Seeding", test: isSeeding },
  { value: "stopped", label: "Stopped", test: isStopped },
  { value: "active", label: "Active", test: isActive },
  { value: "problems", label: "Problems", test: isProblem },
];

const moving = (torrent) => (isActive(torrent) ? 0 : isDownloading(torrent) ? 1 : 2);
const SORTS = {
  activity: { label: "Activity", compare: (a, b) => moving(a) - moving(b) || (a.position ?? 1e9) - (b.position ?? 1e9) || b.added_at - a.added_at },
  added: { label: "Newest", compare: (a, b) => b.added_at - a.added_at },
  name: { label: "Name", compare: (a, b) => a.name.localeCompare(b.name) },
  size: { label: "Size", compare: (a, b) => b.total_bytes - a.total_bytes },
  progress: { label: "Progress", compare: (a, b) => pct(b) - pct(a) },
  speed: { label: "Speed", compare: (a, b) => b.download_speed_bps + b.upload_speed_bps - a.download_speed_bps - a.upload_speed_bps },
  ratio: { label: "Ratio", compare: (a, b) => b.ratio - a.ratio },
  queue: { label: "Queue", compare: (a, b) => (a.position ?? 1e9) - (b.position ?? 1e9) },
};

const act = (hashes, action, fields = {}) => request("torrents", { hashes: Array.isArray(hashes) ? hashes : [hashes], action, ...fields });

/* ---------------- health ---------------- */
const REACH = {
  connected: ["ok", "Reachable", "Other peers can connect to you"],
  firewalled: ["warn", "Not reachable", "Nobody has connected from outside yet. With a VPN, check that its forwarded port still works."],
  disconnected: ["bad", "No connection", "qBittorrent can't reach the internet"],
};

/** How the shared limit is divided right now. */
export function ShareBar({ compact }) {
  const { qbittorrent: qbt, scheduler, global } = useStore(appState);
  const { speed } = qbt;
  if (qbt.link !== "connected" || !qbt.local || !speed.sync) return null;
  const whole = scheduler.effective_limit_bps;
  if (whole == null) {
    return html`<div class="share-note muted"><${Icon} name="gauge" size=${13} />
      <span>AriaTUI has no limit right now, so qBittorrent uses its own${speed.own_limit_bps ? `: ${formatSpeed(speed.own_limit_bps)}` : ", which is unlimited"}.</span></div>`;
  }
  const mine = global.download_speed_bps;
  const theirs = qbt.stats.download_speed_bps;
  const width = (value) => `width:${Math.min(100, (value / whole) * 100)}%`;
  return html`<div class=${`share ${compact ? "compact" : ""}`}>
    <div class="row"><strong>One limit, ${formatSpeed(whole)}</strong><span class="grow"></span>
      <span class="muted tabular">${formatSpeed(mine + theirs)} in use</span></div>
    <div class="share-bar" role="img" aria-label=${`AriaTUI ${formatSpeed(mine)}, qBittorrent ${formatSpeed(theirs)}, of ${formatSpeed(whole)}`}>
      <span class="mine" style=${width(mine)}></span><span class="theirs" style=${width(theirs)}></span></div>
    <div class="share-legend"><span><i class="mine"></i>AriaTUI <b class="tabular">${formatSpeed(mine)}</b> of ${formatCap(speed.ariatui_limit_bps ?? whole)}</span>
      <span><i class="theirs"></i>qBittorrent <b class="tabular">${formatSpeed(theirs)}</b> of ${formatCap(speed.limit_bps)}</span></div>
  </div>`;
}

function Health({ onSettings }) {
  const { qbittorrent: qbt } = useStore(appState);
  const { network, stats } = qbt;
  const [busy, run] = useAction();
  const [tone, reach, why] = REACH[network.status] || ["warn", "Starting", "Waiting for qBittorrent's network"];
  return html`<${Card} class="health">
    <div class="health-row">
      <span class="health-item"><${LiveDot} tone=${network.interface_up ? tone : "bad"} pulse=${tone === "ok" && network.interface_up} />
        <span><b>${network.interface_up ? reach : "VPN is down"}</b><small data-tip=${why} data-tip-pos="bottom">port ${network.listen_port || "—"}</small></span></span>
      ${network.interface && html`<span class="health-item"><${Icon} name=${network.vpn ? "shield" : "network"} size=${15} class=${network.vpn && network.interface_up ? "good" : ""} />
        <span><b>${network.vpn ? "VPN" : "Bound to"} ${network.interface}</b><small class="tabular">${network.external_ip || (network.vpn ? "finding exit address…" : "network interface")}</small></span></span>`}
      <span class="health-item"><${Icon} name="down" size=${15} /><span><b class="tabular">${formatSpeed(stats.download_speed_bps)}</b>
        <small class="tabular">limit ${shortLimit(qbt.speed.limit_bps)}</small></span></span>
      <span class="health-item"><${Icon} name="up" size=${15} /><span><b class="tabular">${formatSpeed(stats.upload_speed_bps)}</b>
        <small class="tabular">limit ${shortLimit(stats.upload_limit_bps)}</small></span></span>
      ${stats.free_space != null && html`<span class="health-item wide"><${Icon} name="disk" size=${15} /><span><b class="tabular">${formatBytes(stats.free_space)}</b><small>free</small></span></span>`}
      <span class="health-item wide"><${Icon} name="network" size=${15} /><span><b class="tabular">${stats.peers}</b><small>peers</small></span></span>
      <span class="grow"></span>
      <${Button} size="sm" variant=${stats.alternative_limits ? "secondary" : "ghost"} class=${stats.alternative_limits ? "on" : ""} icon="turtle" loading=${busy === "alt"}
        data-tip="qBittorrent's alternative limits" data-tip-pos="bottom"
        onClick=${() => run("alt", () => request("alternative_limits", { enabled: !stats.alternative_limits }))}>${stats.alternative_limits ? "Alternative" : "Normal"}</${Button}>
      <${Button} size="sm" variant="outline" icon="settings" onClick=${onSettings}>Settings</${Button}>
    </div>
    ${!network.interface_up && html`<div class="health-warn"><${StatusLine} tone="error" icon="alert">${qbt.error}</${StatusLine}></div>`}
    <${ShareBar} compact />
  </${Card}>`;
}

/* ---------------- list ---------------- */
function Row({ torrent, selected, checked, needle, series, onSelect, onCheck, onToggle, onMenu }) {
  const [label, badge, bar] = look(torrent);
  const progress = pct(torrent);
  const down = torrent.download_speed_bps;
  const up = torrent.upload_speed_bps;
  return html`<div role="row" aria-selected=${selected} class=${`tor-row ${selected ? "selected" : ""} ${checked ? "checked" : ""}`}
    onClick=${(event) => !event.target.closest("button, input, a, .popover") && onSelect(torrent.hash)}
    onContextMenu=${(event) => { event.preventDefault(); onSelect(torrent.hash, true); }}>
    <input type="checkbox" checked=${checked} aria-label=${`Choose ${torrent.name}`} onClick=${(event) => onCheck(torrent.hash, event.shiftKey)} />
    <div class="dl-name">
      <span class="title"><span class="truncate" title=${torrent.name}><${Highlight} text=${torrent.name} needle=${needle} /></span>
        ${torrent.category && html`<span class="chip">${torrent.category}</span>`}
        ${torrent.tags.slice(0, 2).map((tag) => html`<span class="chip tag">${tag}</span>`)}
        ${torrent.forced && html`<${Icon} name="zap" size=${11} class="forced" />`}</span>
      <${Progress} value=${torrent.state === "metadata" ? 0 : progress} tone=${bar} />
      <span class="tor-meta-m"><span>${label}</span><span>${pctLabel(progress)} of ${formatBytes(torrent.total_bytes)}</span>
        ${down > 0 && html`<span>↓ ${formatSpeed(down)}</span>`}${up > 0 && html`<span>↑ ${formatSpeed(up)}</span>`}${torrent.eta_seconds && down > 0 && html`<span>${formatEta(torrent.eta_seconds)}</span>`}</span>
    </div>
    <span class="dl-cell c-state"><${Badge} variant=${badge}>${label}</${Badge}></span>
    <span class="dl-cell c-size"><span>${pctLabel(progress)}</span> <span class="muted">· ${formatBytes(torrent.total_bytes)}</span></span>
    <span class="dl-cell dl-speed c-speed">${series && html`<${Sparkline} values=${series} width=${36} height=${14} color=${down ? "var(--success)" : "var(--info)"} />`}
      ${down ? html`<span>${formatSpeed(down)}</span>` : up ? html`<span class="up">↑ ${formatSpeed(up)}</span>` : html`<span class="muted">—</span>`}</span>
    <span class="dl-cell dim c-eta">${isDownloading(torrent) ? formatEta(torrent.eta_seconds) : ""}</span>
    <span class="dl-cell dim c-ratio" title=${`Uploaded ${formatBytes(torrent.uploaded_bytes)}`}>${torrent.ratio.toFixed(2)}</span>
    <span class="dl-cell dim c-peers" title="Connected seeds / peers">${torrent.seeds}<span class="subtle"> / ${torrent.peers}</span></span>
    <span class="dl-actions"><${Button} size="sm" variant="ghost" icon=${isStopped(torrent) ? "play" : "pause"} aria-label=${isStopped(torrent) ? "Start" : "Stop"}
        onClick=${() => onToggle(torrent)} />
      <${Popover} trigger=${({ toggle }) => html`<${Button} size="sm" variant="ghost" icon="more" aria-label="More" onClick=${toggle} />`}>
        ${({ close }) => html`<${Actions} torrents=${[torrent]} close=${close} ...${onMenu} />`}</${Popover}></span>
  </div>`;
}

/** Everything that can be done to one or several torrents. */
function Actions({ torrents, close, onAsk, onDelete }) {
  const { qbittorrent: qbt } = useStore(appState);
  const hashes = torrents.map((torrent) => torrent.hash);
  const one = torrents.length === 1 ? torrents[0] : null;
  const every = (key) => torrents.every((torrent) => torrent[key]);
  const go = (action, fields, message) => {
    close?.();
    act(hashes, action, fields).then(() => message && toast(message), toastError);
  };
  const ask = (kind) => { close?.(); onAsk({ kind, torrents }); };
  const flip = (key, action, label, icon) => html`<${MenuItem} icon=${icon} on=${every(key)} onClick=${() => go(action, { enabled: !every(key) })}>${label}</${MenuItem}>`;
  return html`<div class="tor-menu">
    ${!torrents.every((torrent) => !isStopped(torrent)) && html`<${MenuItem} icon="play" onClick=${() => go("start")}>Start</${MenuItem}>`}
    ${!torrents.every(isStopped) && html`<${MenuItem} icon="pause" onClick=${() => go("stop")}>Stop</${MenuItem}>`}
    ${flip("forced", "force_start", "Ignore the queue", "zap")}
    ${flip("sequential", "sequential", "Download in order", "layers")}
    ${flip("first_last", "first_last", "First and last pieces first", "film")}
    ${qbt.queueing && torrents.some((torrent) => torrent.position) && html`<div class="menu-sep"></div>
      <div class="queue-buttons"><span class="muted">Queue</span>
        ${[["top", "Top"], ["up", "Up"], ["down", "Down"], ["bottom", "Bottom"]].map(([to, label]) => html`<${Button} size="xs" variant="ghost" onClick=${() => act(hashes, "queue", { to }).catch(toastError)}>${label}</${Button}>`)}</div>`}
    <div class="menu-sep"></div>
    <${MenuItem} icon="tag" onClick=${() => ask("labels")}>Category and tags…</${MenuItem}>
    <${MenuItem} icon="gauge" onClick=${() => ask("limits")}>Limits…</${MenuItem}>
    <${MenuItem} icon="folder" onClick=${() => ask("move")}>Move files…</${MenuItem}>
    ${one && html`<${MenuItem} icon="pipette" onClick=${() => ask("rename")}>Rename…</${MenuItem}>`}
    <div class="menu-sep"></div>
    <${MenuItem} icon="ok" onClick=${() => go("recheck", {}, "Checking files")}>Check files</${MenuItem}>
    <${MenuItem} icon="sync" onClick=${() => go("reannounce", {}, "Asking trackers for peers")}>Ask for more peers</${MenuItem}>
    ${one && html`<${MenuItem} icon="download" onClick=${() => { close?.(); saveTorrent(one); }}>Save .torrent file</${MenuItem}>
      <${MenuItem} icon="magnet" onClick=${() => { close?.(); copyText(`magnet:?xt=urn:btih:${one.hash}&dn=${encodeURIComponent(one.name)}`, "Magnet link copied"); }}>Copy magnet link</${MenuItem}>`}
    <div class="menu-sep"></div>
    <${MenuItem} icon="trash" danger onClick=${() => { close?.(); onDelete(torrents); }}>Remove…</${MenuItem}>
  </div>`;
}

async function saveTorrent(torrent) {
  try {
    const { data } = await request("export_torrent", { hash: torrent.hash });
    const bytes = Uint8Array.from(atob(data.file), (char) => char.charCodeAt(0));
    const link = document.createElement("a");
    link.href = URL.createObjectURL(new Blob([bytes], { type: "application/x-bittorrent" }));
    link.download = data.name;
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 1000);
  } catch (error) {
    toastError(error);
  }
}

export function TorrentsPage() {
  const state = useStore(appState);
  const series = useStore(samples).items;
  const { qbittorrent: qbt, qbt_torrents: torrents } = state;
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useLocal("tor.filter", "all");
  const [sort, setSort] = useLocal("tor.sort", "activity");
  const [label, setLabel] = useState("");
  const [selected, setSelected] = useState(null);
  const [checked, setChecked] = useState(() => new Set());
  const [settings, setSettings] = useState(false);
  const [asking, setAsking] = useState(null);
  const [deleting, setDeleting] = useState(null);
  const last = useRef(null);
  const rows = useRef(new Map());
  const needle = search.trim().toLowerCase();

  const labelled = useMemo(() => torrents.filter((torrent) => !label
    || (label === "c:" ? !torrent.category : label.startsWith("c:") ? torrent.category === label.slice(2) : torrent.tags.includes(label.slice(2)))), [torrents, label]);
  const counts = Object.fromEntries(FILTERS.map((entry) => [entry.value, labelled.filter(entry.test).length]));
  const visible = useMemo(() => {
    const test = (FILTERS.find((entry) => entry.value === filter) || FILTERS[0]).test;
    return labelled.filter((torrent) => test(torrent) && (!needle || [torrent.name, torrent.hash, torrent.category, torrent.tracker, torrent.save_path, ...torrent.tags]
      .some((value) => value.toLowerCase().includes(needle)))).sort((SORTS[sort] || SORTS.activity).compare);
  }, [labelled, filter, needle, sort]);
  const current = torrents.find((torrent) => torrent.hash === selected);
  const chosen = torrents.filter((torrent) => checked.has(torrent.hash));

  useHotkey("n", () => openAdd(), []);
  useHotkey("Escape", () => { setSelected(null); setChecked(new Set()); }, []);
  useHotkey("j", () => step(1), [visible, selected]);
  useHotkey("k", () => step(-1), [visible, selected]);
  useHotkey(" ", () => current && toggle(current), [current]);
  useHotkey("a", () => setChecked(new Set(visible.map((torrent) => torrent.hash))), [visible]);
  useHotkey("Delete", () => (chosen.length || current) && setDeleting(chosen.length ? chosen : [current]), [chosen, current]);
  function step(delta) {
    const index = visible.findIndex((torrent) => torrent.hash === selected);
    const next = visible[Math.max(0, Math.min(visible.length - 1, index + delta))];
    if (next) setSelected(next.hash);
  }
  const toggle = (torrent) => act(torrent.hash, isStopped(torrent) ? "start" : "stop").catch(toastError);
  const select = (hash, keep) => setSelected((now) => (now === hash && !keep ? null : hash));
  function check(hash, range) {
    setChecked((set) => {
      const next = new Set(set);
      const order = visible.map((torrent) => torrent.hash);
      const [from, to] = [order.indexOf(last.current), order.indexOf(hash)].sort((a, b) => a - b);
      if (range && from >= 0) order.slice(from, to + 1).forEach((each) => next.add(each));
      else if (!next.delete(hash)) next.add(hash);
      return next;
    });
    last.current = hash;
  }

  if (qbt.link !== "connected") {
    return html`<div class="col" style="gap:10px"><${ConnectCard} />
      ${(state.torrents.downloads.length > 0 || !qbt.takes_torrents) && html`<${BuiltInTorrents} />`}</div>`;
  }
  // Unchanged torrents keep their object, so their rows needn't be drawn again.
  const draw = (torrent) => {
    const own = series[torrent.hash];
    const key = [torrent, selected === torrent.hash, checked.has(torrent.hash), needle, visible, isActive(torrent) ? own : null];
    const known = rows.current.get(torrent.hash);
    if (known && known.key.every((value, index) => value === key[index])) return known.node;
    const node = html`<${Row} key=${torrent.hash} torrent=${torrent} selected=${key[1]} checked=${key[2]} needle=${needle} series=${key[5]}
      onSelect=${select} onCheck=${check} onToggle=${toggle} onMenu=${{ onAsk: setAsking, onDelete: setDeleting }} />`;
    rows.current.set(torrent.hash, { key, node });
    return node;
  };
  const clear = () => { setSearch(""); setFilter("all"); setLabel(""); };

  return html`
    <${Health} onSettings=${() => setSettings(true)} />
    <div class="toolbar">
      <${SearchBox} value=${search} onInput=${setSearch} placeholder="Search name, tag, tracker…" shown=${visible.length} total=${torrents.length} />
      <${Segmented} label="Filter torrents" value=${filter} onChange=${setFilter}
        options=${FILTERS.filter((entry) => entry.value !== "problems" || counts.problems > 0 || filter === "problems").map((entry) => ({ value: entry.value, label: entry.label, count: counts[entry.value] }))} />
      <select class="select" style="width:auto;max-width:170px" value=${label} aria-label="Category or tag" onChange=${(event) => setLabel(event.target.value)}>
        <option value="">Any category</option>
        ${qbt.categories.length > 0 && html`<optgroup label="Categories">${qbt.categories.map((entry) => html`<option value=${`c:${entry.name}`}>${entry.name}</option>`)}<option value="c:">No category</option></optgroup>`}
        ${qbt.tags.length > 0 && html`<optgroup label="Tags">${qbt.tags.map((tag) => html`<option value=${`t:${tag}`}>${tag}</option>`)}</optgroup>`}
      </select>
      <${SortSelect} sorts=${SORTS} value=${sort} onChange=${setSort} />
      <div class="grow"></div>
      <${Button} size="sm" variant="primary" icon="plus" onClick=${() => openAdd()}>Add</${Button}>
    </div>
    ${chosen.length > 0 && html`<div class="bulk" role="toolbar" aria-label="Chosen torrents">
      <strong>${plural(chosen.length, "torrent")}</strong><span class="muted tabular">${formatBytes(chosen.reduce((sum, torrent) => sum + torrent.total_bytes, 0))}</span>
      <${Button} size="sm" variant="ghost" onClick=${() => setChecked(new Set(visible.map((torrent) => torrent.hash)))}>Choose all ${visible.length}</${Button}>
      <span class="grow"></span>
      <${Button} size="sm" variant="ghost" icon="play" onClick=${() => act([...checked], "start").catch(toastError)}>Start</${Button}>
      <${Button} size="sm" variant="ghost" icon="pause" onClick=${() => act([...checked], "stop").catch(toastError)}>Stop</${Button}>
      <${Popover} trigger=${({ toggle: open }) => html`<${Button} size="sm" variant="ghost" icon="more" onClick=${open}>More</${Button}>`}>
        ${({ close }) => html`<${Actions} torrents=${chosen} close=${close} onAsk=${setAsking} onDelete=${setDeleting} />`}</${Popover}>
      <${Button} size="sm" variant="ghost" class="danger" icon="trash" onClick=${() => setDeleting(chosen)}>Remove</${Button}>
      <${Button} size="sm" variant="ghost" icon="x" aria-label="Clear choice" onClick=${() => setChecked(new Set())} />
    </div>`}
    <div class=${`dl-layout ${current ? "with-detail wide-detail" : ""}`}>
      <${Card} class="dl-list tor-list">
        <div class="tor-head"><input type="checkbox" aria-label="Choose all" checked=${visible.length > 0 && visible.every((torrent) => checked.has(torrent.hash))}
            onChange=${(event) => setChecked(new Set(event.target.checked ? visible.map((torrent) => torrent.hash) : []))} />
          <span>Name</span><span class="c-state">Status</span><span class="c-size">Progress</span><span class="c-speed">Speed</span><span class="c-eta">ETA</span><span class="c-ratio">Ratio</span><span class="c-peers">Peers</span><span></span></div>
        ${visible.length ? visible.map(draw)
          : html`<${Empty} icon=${torrents.length ? "search" : "magnet"} title=${torrents.length ? "Nothing matches" : "No torrents yet"}>
            ${torrents.length ? html`<${Button} size="sm" variant="outline" onClick=${clear}>Clear filters</${Button}>`
              : html`Paste a magnet link, or drop a .torrent file anywhere on this page.`}</${Empty}>`}
      </${Card}>
      ${current && html`<${Details} key=${current.hash} torrent=${current} onClose=${() => setSelected(null)} onAsk=${setAsking} onDelete=${setDeleting} onToggle=${toggle} />`}
    </div>
    ${state.torrents.downloads.length > 0 && html`<div style="margin-top:10px"><${BuiltInTorrents} /></div>`}
    <${QbtSettingsDialog} open=${settings} onClose=${() => setSettings(false)} />
    <${DeleteDialog} torrents=${deleting} onClose=${(done) => { setDeleting(null); if (done) setChecked(new Set()); }} />
    ${asking && html`<${AskDialog} key=${asking.kind} ...${asking} onClose=${() => setAsking(null)} />`}`;
}

/* ---------------- details ---------------- */
function useDetails(hash) {
  const [details, setDetails] = useState(null);
  const refresh = useRef(() => {});
  useEffect(() => {
    let stopped = false;
    let timer;
    const load = async () => {
      clearTimeout(timer);
      try {
        const { data } = await request("torrent_details", { hash });
        if (!stopped) setDetails(data);
      } catch (_) {}
      if (!stopped) timer = setTimeout(load, document.hidden ? 10000 : 2000);
    };
    refresh.current = load;
    load();
    return () => { stopped = true; clearTimeout(timer); };
  }, [hash]);
  return [details, setDetails, () => refresh.current()];
}

/** The torrent as one strip: solid where pieces are there, bright where they arrive. */
function Pieces({ map }) {
  if (!map) return null;
  return html`<div class="pieces" role="img" aria-label="Pieces">${[...map].map((piece) => html`<i style=${piece === "*" ? "background:var(--warning)" : `opacity:${0.1 + (Number(piece) / 8) * 0.9}`}></i>`)}</div>`;
}

const TABS = [["overview", "Overview"], ["files", "Files"], ["trackers", "Trackers"], ["peers", "Peers"]];
const when = (unix) => (unix ? new Date(unix * 1000).toLocaleString([], { dateStyle: "medium", timeStyle: "short" }) : "—");

function Details({ torrent, onClose, onAsk, onDelete, onToggle }) {
  const [tab, setTab] = useLocal("tor.tab", "overview");
  const [details, setDetails, refresh] = useDetails(torrent.hash);
  const [renaming, setRenaming] = useState(null);
  const [label, badge, bar] = look(torrent);
  const progress = pct(torrent);
  const change = (action, fields) => act(torrent.hash, action, fields).then(refresh, toastError);
  const setPriority = async (files, priority) => {
    // Show the choice at once; the next refresh confirms it.
    setDetails((now) => now && { ...now, files: now.files.map((file) => (files.includes(file.index) ? { ...file, priority } : file)) });
    try {
      await act(torrent.hash, "file_priority", { files, priority });
    } catch (error) {
      toastError(error);
      refresh();
    }
  };
  const count = { files: details?.files.length, trackers: details?.trackers.filter((tracker) => !tracker.builtin).length, peers: details?.peers.length };
  return html`<${Card} class="detail tor-detail">
    <div class="card-head">
      <div class="grow col" style="gap:3px"><div class="card-title truncate" title=${torrent.name}>${torrent.name}</div>
        <div class="row"><${Badge} variant=${badge}>${label}</${Badge}>${torrent.private && html`<${Badge}>private</${Badge}>`}
          <span class="muted tabular">${pctLabel(progress)} of ${formatBytes(torrent.total_bytes)}</span></div></div>
      <${Button} size="sm" variant="ghost" icon=${isStopped(torrent) ? "play" : "pause"} aria-label=${isStopped(torrent) ? "Start" : "Stop"} onClick=${() => onToggle(torrent)} />
      <${Popover} trigger=${({ toggle }) => html`<${Button} size="sm" variant="ghost" icon="more" aria-label="More" onClick=${toggle} />`}>
        ${({ close }) => html`<${Actions} torrents=${[torrent]} close=${close} onAsk=${onAsk} onDelete=${onDelete} />`}</${Popover}>
      <${Button} size="sm" variant="ghost" icon="x" aria-label="Close details" onClick=${onClose} />
    </div>
    <div class="tabs" role="tablist">${TABS.map(([key, title]) => html`<button type="button" role="tab" aria-selected=${tab === key} class=${tab === key ? "on" : ""} onClick=${() => setTab(key)}>
      ${title}${count[key] != null && html`<span class="n">${count[key]}</span>`}</button>`)}</div>
    ${!details ? html`<div class="card-body row muted"><${Spinner} />Loading…</div>`
      : tab === "files" ? (details.files.length
        ? html`<div class="card-body tight"><${FileTree} files=${details.files} onPriority=${setPriority} onRename=${setRenaming} height=${520} /></div>`
        : html`<${Empty} icon="magnet" title="Finding the files">They show up once a peer sends the list.</${Empty}>`)
      : tab === "trackers" ? html`<${Trackers} torrent=${torrent} details=${details} change=${change} />`
      : tab === "peers" ? html`<${Peers} details=${details} change=${change} />`
      : html`<${Overview} torrent=${torrent} details=${details} bar=${bar} onAsk=${onAsk} />`}
    ${renaming && html`<${AskDialog} kind="file" torrents=${[torrent]} file=${renaming} onClose=${() => { setRenaming(null); refresh(); }} />`}
  </${Card}>`;
}

const shareText = (value, format) => (value === -2 ? "global setting" : value < 0 ? "no limit" : format(value));

function Overview({ torrent, details, bar, onAsk }) {
  const series = useStore(samples).items[torrent.hash];
  const stat = (label, value, note) => html`<div class="stat-box"><small>${label}</small><b class="tabular">${value}</b>${note && html`<small class="tabular">${note}</small>`}</div>`;
  return html`<div class="card-body col" style="gap:12px">
    <${Progress} value=${pct(torrent)} tone=${bar} large />
    <${Pieces} map=${details.pieces} />
    <div class="stat-grid">
      ${stat("Down", formatSpeed(torrent.download_speed_bps), `avg ${formatSpeed(details.average_download_bps)}`)}
      ${stat("Up", formatSpeed(torrent.upload_speed_bps), `avg ${formatSpeed(details.average_upload_bps)}`)}
      ${stat(isDownloading(torrent) ? "Left" : "Ratio", isDownloading(torrent) ? formatEta(torrent.eta_seconds) : torrent.ratio.toFixed(2), isDownloading(torrent) ? formatBytes(torrent.total_bytes - torrent.completed_bytes) : `${formatBytes(torrent.uploaded_bytes)} sent`)}
      ${stat("Seeds", `${torrent.seeds}`, `of ${torrent.seeds_total}`)}
      ${stat("Peers", `${torrent.peers}`, `of ${torrent.peers_total}`)}
      ${stat("Copies", torrent.availability?.toFixed(2) ?? "—", "among peers")}
    </div>
    ${series?.some(Boolean) && html`<${Sparkline} values=${series} width=${420} height=${44} color=${torrent.download_speed_bps ? "var(--success)" : "var(--info)"} />`}
    <${ForecastPanel} gid=${`qbt:${torrent.hash}`} />
    <dl class="kv">
      <dt>Folder</dt><dd class="mono">${torrent.save_path} <button class="link" onClick=${() => onAsk({ kind: "move", torrents: [torrent] })}>Move</button></dd>
      <dt>Category</dt><dd>${torrent.category || html`<span class="muted">none</span>`} <button class="link" onClick=${() => onAsk({ kind: "labels", torrents: [torrent] })}>Change</button></dd>
      ${torrent.tags.length > 0 && html`<dt>Tags</dt><dd>${torrent.tags.join(", ")}</dd>`}
      <dt>Limits</dt><dd>↓ ${formatCap(torrent.download_limit_bps)} · ↑ ${formatCap(torrent.upload_limit_bps)} <button class="link" onClick=${() => onAsk({ kind: "limits", torrents: [torrent] })}>Change</button></dd>
      <dt>Seeds until</dt><dd>${shareText(torrent.ratio_limit, (ratio) => `ratio ${ratio}`)}${torrent.seeding_minutes_limit >= 0 ? ` or ${formatEta(torrent.seeding_minutes_limit * 60)}` : ""}</dd>
      <dt>Added</dt><dd>${when(torrent.added_at)}</dd>
      ${torrent.completed_at && html`<dt>Finished</dt><dd>${when(torrent.completed_at)}</dd>`}
      <dt>Active for</dt><dd>${formatEta(details.active_seconds)}${details.seeding_seconds > 0 ? ` · seeding ${formatEta(details.seeding_seconds)}` : ""}</dd>
      <dt>Pieces</dt><dd>${details.pieces_have} of ${details.pieces_total} · ${formatBytes(details.piece_bytes)} each</dd>
      ${details.comment && html`<dt>Comment</dt><dd>${details.comment}</dd>`}
      <dt>Hash</dt><dd class="mono">${torrent.hash} <button class="link" onClick=${() => copyText(torrent.hash)}>Copy</button></dd>
    </dl>
  </div>`;
}

const TRACKER_TONES = { working: "ok", failing: "bad", updating: "info" };

function Trackers({ torrent, details, change }) {
  const [adding, setAdding] = useState("");
  return html`<div class="card-body tight col" style="gap:0">
    ${details.trackers.filter((tracker) => !(torrent.private && tracker.builtin)).map((tracker) => html`<div class="line-row">
      <div class="grow"><div class="truncate">${tracker.host || "tracker"}</div>
        <div class="note truncate" title=${tracker.message}>${tracker.message || (tracker.builtin ? "built in" : `tier ${tracker.tier}`)}</div></div>
      ${tracker.seeds != null && !tracker.builtin && html`<span class="muted tabular">${tracker.seeds} seeds · ${tracker.peers ?? 0} peers</span>`}
      <${Badge} variant=${TRACKER_TONES[tracker.status] || ""}>${tracker.status}</${Badge}>
      ${!tracker.builtin && html`<${Popover} trigger=${({ toggle }) => html`<${Button} size="xs" variant="ghost" icon="more" aria-label="Tracker actions" onClick=${toggle} />`}>
        ${({ close }) => html`<${MenuItem} icon="copy" desc="It can contain your personal key" onClick=${() => { close(); copyText(tracker.url, "Tracker address copied"); }}>Copy address</${MenuItem}>
          <${MenuItem} icon="trash" danger onClick=${() => { close(); change("remove_trackers", { urls: [tracker.url] }); }}>Remove</${MenuItem}>`}</${Popover}>`}
    </div>`)}
    <form class="row" style="padding:10px 0 4px" onSubmit=${(event) => { event.preventDefault(); change("add_trackers", { urls: adding.split(/\s+/) }).then(() => setAdding("")); }}>
      <input class="input input-sm mono" placeholder="Add trackers, one or more addresses" value=${adding} onInput=${(event) => setAdding(event.target.value)} aria-label="New trackers" />
      <${Button} size="sm" type="submit" disabled=${!adding.trim()}>Add</${Button}>
    </form>
  </div>`;
}

const flag = (code) => (/^[a-z]{2}$/.test(code) ? String.fromCodePoint(...[...code].map((char) => 0x1f1a5 + char.toUpperCase().charCodeAt(0))) : "");

function Peers({ details, change }) {
  const [adding, setAdding] = useState("");
  return html`<div class="card-body tight col" style="gap:0">
    ${details.peers.length === 0 && html`<${Empty} icon="network" title="No peers connected" />`}
    ${details.peers.map((peer) => html`<div class="line-row" key=${peer.address}>
      <span class="peer-flag" title=${peer.country}>${flag(peer.country)}</span>
      <div class="grow"><div class="truncate mono">${peer.address}</div><div class="note truncate">${peer.client || "unknown client"} · ${pctLabel(peer.progress * 100)}</div></div>
      <span class="tabular muted" style="text-align:right">${peer.download_speed_bps > 0 && html`<div class="good">↓ ${formatSpeed(peer.download_speed_bps)}</div>`}
        ${peer.upload_speed_bps > 0 && html`<div>↑ ${formatSpeed(peer.upload_speed_bps)}</div>`}</span>
      <${Button} size="xs" variant="ghost" class="danger" data-tip="Ban" data-tip-pos="left" icon="x" aria-label=${`Ban ${peer.address}`}
        onClick=${() => change("ban_peers", { peers: [peer.address] }).then(() => toast("Peer banned"))} />
    </div>`)}
    <form class="row" style="padding:10px 0 4px" onSubmit=${(event) => { event.preventDefault(); change("add_peers", { peers: adding.split(/[\s,]+/) }).then(() => setAdding("")); }}>
      <input class="input input-sm mono" placeholder="Add a peer, 1.2.3.4:6881" value=${adding} onInput=${(event) => setAdding(event.target.value)} aria-label="New peer" />
      <${Button} size="sm" type="submit" disabled=${!adding.trim()}>Add</${Button}>
    </form>
  </div>`;
}

/* ---------------- dialogs ---------------- */
function DeleteDialog({ torrents, onClose }) {
  const [busy, run] = useAction();
  const many = torrents?.length > 1;
  const bytes = torrents?.reduce((sum, torrent) => sum + torrent.completed_bytes, 0);
  const remove = (delete_files) => run(delete_files ? "files" : "keep", async () => {
    await act(torrents.map((torrent) => torrent.hash), "delete", { delete_files });
    toast(many ? `Removed ${plural(torrents.length, "torrent")}` : `Removed ${torrents[0].name}`, { desc: delete_files ? "Files deleted" : "Files kept" });
    onClose(true);
  });
  return html`<${Dialog} open=${!!torrents} onClose=${() => onClose(false)} title=${many ? `Remove ${plural(torrents.length, "torrent")}?` : "Remove torrent?"} desc=${many ? undefined : torrents?.[0].name}
    footer=${html`<${Button} variant="ghost" onClick=${() => onClose(false)}>Cancel</${Button}><span class="grow"></span>
      <${Button} variant="destructive" loading=${busy === "files"} onClick=${() => remove(true)}>Delete files too</${Button}>
      <${Button} variant="outline" loading=${busy === "keep"} onClick=${() => remove(false)}>Keep files</${Button}>`}>
    ${many && html`<ul class="name-list">${torrents.slice(0, 6).map((torrent) => html`<li class="truncate">${torrent.name}</li>`)}${torrents.length > 6 && html`<li class="muted">and ${torrents.length - 6} more</li>`}</ul>`}
    <p class="muted">${formatBytes(bytes)} on disk. Deleting files can't be undone.</p>
  </${Dialog}>`;
}

const TITLES = { labels: "Category and tags", limits: "Limits", move: "Move files", rename: "Rename torrent", file: "Rename file" };

function AskDialog({ kind, torrents, file, onClose }) {
  const { qbittorrent: qbt } = useStore(appState);
  const first = torrents[0];
  const hashes = torrents.map((torrent) => torrent.hash);
  const [busy, run] = useAction();
  const save = useRef(async () => {});
  const submit = (event) => {
    event?.preventDefault();
    run("save", async () => {
      await save.current();
      onClose();
    });
  };
  const Body = { labels: LabelsForm, limits: LimitsForm, move: PathForm, rename: PathForm, file: PathForm }[kind];
  return html`<${Dialog} open onClose=${onClose} title=${TITLES[kind]} desc=${torrents.length > 1 ? plural(torrents.length, "torrent") : first.name}
    footer=${html`<${Button} variant="ghost" onClick=${onClose}>Cancel</${Button}><${Button} variant="primary" loading=${busy === "save"} onClick=${submit}>Save</${Button}>`}>
    <form class="col" style="gap:12px" onSubmit=${submit}><${Body} kind=${kind} torrents=${torrents} hashes=${hashes} file=${file} qbt=${qbt} save=${save} /><button type="submit" hidden></button></form>
  </${Dialog}>`;
}

function PathForm({ kind, torrents, hashes, file, qbt, save }) {
  const start = kind === "move" ? torrents[0].save_path : kind === "file" ? file.path.split("/").at(-1) : torrents[0].name;
  const [value, setValue] = useState(start);
  save.current = () => {
    if (kind === "move") return act(hashes, "move_to", { path: value });
    if (kind === "rename") return act(hashes, "rename", { name: value });
    const folder = file.path.split("/").slice(0, -1);
    return act(hashes, "rename_file", { from: file.path, to: [...folder, value].join("/") });
  };
  const folders = [...new Set([qbt.default_save_path, ...qbt.categories.map((entry) => entry.save_path)].filter(Boolean))];
  return html`<${Field} label=${kind === "move" ? "New folder" : "New name"}><input class="input mono" autofocus list=${kind === "move" ? "qbt-folders" : undefined}
      spellcheck="false" value=${value} onInput=${(event) => setValue(event.target.value)} /></${Field}>
    ${kind === "move" && html`<datalist id="qbt-folders">${folders.map((folder) => html`<option value=${folder} />`)}</datalist>
      <${StatusLine} icon="folder">qBittorrent moves the files itself, so its user needs access to the folder.</${StatusLine}>`}
    ${kind === "rename" && html`<${StatusLine}>Changes the name in the list, not the files.</${StatusLine}>`}`;
}

function LabelsForm({ torrents, hashes, qbt, save }) {
  const [category, setCategory] = useState(torrents.every((torrent) => torrent.category === torrents[0].category) ? torrents[0].category : null);
  const common = qbt.tags.filter((tag) => torrents.every((torrent) => torrent.tags.includes(tag)));
  const [tags, setTags] = useState(common);
  const [fresh, setFresh] = useState("");
  const [name, setName] = useState("");
  const all = [...new Set([...qbt.tags, ...tags])];
  const addTag = () => { const tag = fresh.trim(); if (tag) setTags([...new Set([...tags, tag])]); setFresh(""); };
  save.current = async () => {
    let next = category;
    if (name.trim()) {
      next = name.trim();
      if (!qbt.categories.some((entry) => entry.name === next)) await request("torrent_labels", { change: "save_category", name: next });
    }
    if (next != null) await act(hashes, "set_category", { category: next });
    const wanted = fresh.trim() ? [...tags, fresh.trim()] : tags;
    const add = wanted.filter((tag) => !common.includes(tag));
    const remove = common.filter((tag) => !wanted.includes(tag));
    if (add.length) await act(hashes, "add_tags", { tags: add });
    if (remove.length) await act(hashes, "remove_tags", { tags: remove });
  };
  return html`<div class="col"><span class="field-label">Category</span>
      <div class="row wrap" style="gap:5px">${["", ...qbt.categories.map((entry) => entry.name)].map((entry) => html`<button type="button" class=${`brush ${!name && category === entry ? "on" : ""}`}
        onClick=${() => { setCategory(entry); setName(""); }}>${entry || "None"}</button>`)}
        <input class="input input-sm" style="width:130px" placeholder="New category" value=${name} onInput=${(event) => setName(event.target.value)} aria-label="New category" /></div></div>
    <div class="col"><span class="field-label">Tags</span>
      <div class="row wrap" style="gap:5px">${all.map((tag) => html`<button type="button" class=${`brush ${tags.includes(tag) ? "on" : ""}`}
        onClick=${() => setTags(tags.includes(tag) ? tags.filter((each) => each !== tag) : [...tags, tag])}>${tag}</button>`)}
        <input class="input input-sm" style="width:130px" placeholder="New tag" value=${fresh} aria-label="New tag" onInput=${(event) => setFresh(event.target.value)}
          onKeyDown=${(event) => { if (event.key === "Enter" && fresh.trim()) { event.preventDefault(); addTag(); } }} onBlur=${addTag} /></div></div>`;
}

function LimitsForm({ torrents, hashes, save }) {
  const first = torrents[0];
  const [down, setDown] = useState(formatLimit(first.download_limit_bps));
  const [up, setUp] = useState(formatLimit(first.upload_limit_bps));
  const modeOf = (value) => (value === -2 ? "global" : value < 0 ? "none" : "custom");
  const [mode, setMode] = useState(modeOf(first.ratio_limit) === "custom" || first.seeding_minutes_limit >= 0 || first.inactive_minutes_limit >= 0 ? "custom" : modeOf(first.ratio_limit));
  const text = (value) => (value >= 0 ? String(value) : "");
  const [ratio, setRatio] = useState(text(first.ratio_limit));
  const [minutes, setMinutes] = useState(text(first.seeding_minutes_limit));
  const [idle, setIdle] = useState(text(first.inactive_minutes_limit));
  save.current = async () => {
    const [download, upload] = [parseLimit(down || "unlimited"), parseLimit(up || "unlimited")];
    if (!download.ok || !upload.ok) throw new Error(download.error || upload.error);
    const number = (value) => {
      if (!value.trim()) return -1;
      const parsed = Number(value);
      if (!(parsed >= 0)) throw new Error("Type a number, or leave it empty for no limit");
      return parsed;
    };
    const none = { global: -2, none: -1 }[mode];
    const share = none != null ? { ratio: none, seeding_minutes: none, inactive_minutes: none }
      : { ratio: number(ratio), seeding_minutes: Math.round(number(minutes)), inactive_minutes: Math.round(number(idle)) };
    await act(hashes, "limits", { download: download.bps, upload: upload.bps });
    await act(hashes, "share_limits", share);
  };
  const small = (label, value, set, unit) => html`<${Field} label=${label} hint=${unit}><input class="input tabular" inputmode="decimal" placeholder="no limit" value=${value} onInput=${(event) => set(event.target.value)} /></${Field}>`;
  return html`<${Field} label="Download"><${SpeedInput} value=${down} onInput=${setDown} /></${Field}>
    <${Field} label="Upload"><${SpeedInput} value=${up} onInput=${setUp} /></${Field}>
    <div class="col"><span class="field-label">Stop seeding</span>
      <${Segmented} label="Stop seeding" value=${mode} onChange=${setMode} options=${[{ value: "global", label: "Global setting" }, { value: "none", label: "Never" }, { value: "custom", label: "When…" }]} />
      ${mode === "custom" && html`<div class="row" style="gap:10px">${small("Ratio", ratio, setRatio)}${small("Seeded for", minutes, setMinutes, "minutes")}${small("Idle for", idle, setIdle, "minutes")}</div>`}</div>`;
}
