// Torrents in the extension: choosing files before sending one, and a live
// monitor of everything the remote is downloading.
import { useEffect, useMemo, useRef, useState } from "./vendor/hooks.js";
import { formatBytes, followState, request } from "./lib/common.js";
import { Icon, Spinner, html } from "./ui/kit.js";
import { StarlinkPanel } from "./starlink.js";

const speed = (bps) => `${formatBytes(bps) || "0 B"}/s`;
const eta = (seconds) => {
  if (seconds == null) return "";
  if (seconds < 3600) return `${Math.max(1, Math.round(seconds / 60))} min left`;
  if (seconds < 172800) return `${Math.round(seconds / 3600)} h left`;
  return `${Math.round(seconds / 86400)} days left`;
};
/** A clock time that many seconds from now, with the day when that could be mistaken. */
const clock = (seconds) => {
  const at = new Date(Date.now() + seconds * 1000);
  const today = seconds < 12 * 3600 || at.toDateString() === new Date().toDateString();
  return at.toLocaleString([], today ? { hour: "2-digit", minute: "2-digit" } : { weekday: "short", hour: "2-digit", minute: "2-digit" });
};
const range = (forecast) => (forecast ? `Done around ${clock(forecast.likely)}, between ${clock(forecast.early)} and ${clock(forecast.late)}` : undefined);
const percent = (done, total) => (total ? Math.min(100, (done / total) * 100) : 0);

/* ---------------- files ---------------- */

/** `files`: [{ index, path, bytes, priority, progress? }]; a priority of 0 is skipped. */
export function FileTree({ files, onPriority }) {
  const [closed, setClosed] = useState(() => new Set());
  const rows = useMemo(() => {
    const out = [];
    const folders = new Map();
    const sorted = [...files].sort((a, b) => a.path.localeCompare(b.path, undefined, { numeric: true }));
    for (const file of sorted) {
      const parts = file.path.split("/");
      parts.slice(0, -1).forEach((name, depth) => {
        const path = parts.slice(0, depth + 1).join("/");
        if (!folders.has(path)) {
          const row = { key: path, name, depth, folder: path, files: [], parent: parts.slice(0, depth).join("/") };
          folders.set(path, row);
          out.push(row);
        }
        folders.get(path).files.push(file);
      });
      out.push({ key: `#${file.index}`, name: parts.at(-1), depth: parts.length - 1, files: [file], parent: parts.slice(0, -1).join("/") });
    }
    return out;
  }, [files]);
  const hidden = (row) => [...closed].some((path) => row.parent === path || row.parent.startsWith(`${path}/`));
  const chosen = files.filter((file) => file.priority !== 0);
  const check = (list, label) => {
    const on = list.filter((file) => file.priority !== 0).length;
    return html`<input type="checkbox" aria-label=${label} checked=${on > 0 && on === list.length}
      ref=${(node) => { if (node) node.indeterminate = on > 0 && on < list.length; }}
      onChange=${(event) => onPriority(list.map((file) => file.index), event.target.checked ? 1 : 0)} />`;
  };
  return html`<div class="files">
    <div class="files-head">${check(files, "Download every file")}
      <span class="muted small">${chosen.length} of ${files.length} files · ${formatBytes(chosen.reduce((sum, file) => sum + file.bytes, 0)) || "nothing"}</span></div>
    <div class="files-body">${rows.filter((row) => !hidden(row)).map((row) => {
      const bytes = row.files.reduce((sum, file) => sum + file.bytes, 0);
      const done = row.files.reduce((sum, file) => sum + file.bytes * (file.progress || 0), 0);
      const skipped = row.files.every((file) => file.priority === 0);
      return html`<div class=${`file ${skipped ? "off" : ""}`} key=${row.key} style=${`padding-left:${8 + row.depth * 16}px`}>
        ${check(row.files, `Download ${row.name}`)}
        ${row.folder
          ? html`<button type="button" class="file-name" aria-expanded=${!closed.has(row.folder)} onClick=${() => setClosed((set) => {
              const next = new Set(set);
              if (!next.delete(row.folder)) next.add(row.folder);
              return next;
            })}><${Icon} name="chevron" size=${11} class=${closed.has(row.folder) ? "shut" : ""} /><${Icon} name="folder" size=${12} /><span class="truncate" title=${row.name}>${row.name}</span></button>`
          : html`<span class="file-name"><${Icon} name="file" size=${12} /><span class="truncate" title=${row.name}>${row.name}</span></span>`}
        <span class="muted small tabular">${row.files[0].progress != null && !skipped && done < bytes ? `${Math.floor(percent(done, bytes))}% · ` : ""}${formatBytes(bytes)}</span>
      </div>`;
    })}</div>
  </div>`;
}

/** Category, tags and start options for a torrent that goes to qBittorrent. */
export function TorrentChoices({ qbt, value, onChange, magnet }) {
  const set = (patch) => onChange({ ...value, ...patch });
  const toggle = (key, label) => html`<label class="check"><input type="checkbox" checked=${value[key]} onChange=${(event) => set({ [key]: event.target.checked })} />${label}</label>`;
  const pill = (on, label, onClick) => html`<button type="button" class=${`pill ${on ? "on" : ""}`} aria-pressed=${on} onClick=${onClick}>${label}</button>`;
  return html`
    ${qbt.categories.length > 0 && html`<div class="field"><span class="field-label">Category</span>
      <div class="chips">${pill(!value.category, "None", () => set({ category: "" }))}
        ${qbt.categories.map(({ name }) => pill(value.category === name, name, () => set({ category: name })))}</div></div>`}
    ${qbt.tags.length > 0 && html`<div class="field"><span class="field-label">Tags</span>
      <div class="chips">${qbt.tags.map((tag) => pill(value.tags.includes(tag), tag, () => set({
        tags: value.tags.includes(tag) ? value.tags.filter((each) => each !== tag) : [...value.tags, tag] })))}</div></div>`}
    <div class="checks">${magnet && toggle("choose_files", "Stop to choose files")}${toggle("sequential", "Download in order")}${toggle("paused", "Add stopped")}</div>`;
}

export const NO_CHOICES = { category: "", tags: [], sequential: false, paused: false, choose_files: false };

/* ---------------- monitor ---------------- */

const LABELS = { downloading: "Downloading", metadata: "Finding files", stalled: "Stalled", queued: "Queued", stopped: "Stopped", seeding: "Seeding", idle: "Idle",
  queued_seed: "Queued", done: "Done", checking: "Checking", moving: "Moving", error: "Error", missing_files: "Files missing" };
const TONES = { downloading: "ok", stalled: "warn", queued: "warn", metadata: "warn", seeding: "info", error: "bad", missing_files: "bad" };
const isStopped = (torrent) => torrent.state === "stopped" || torrent.state === "done";
const isDownloading = (torrent) => ["downloading", "metadata", "stalled", "queued"].includes(torrent.state);

/** The remote's downloads and torrents in one shape, busiest first. */
function collect(state, filter, needle) {
  const downloads = state.current_downloads.map((item) => ({
    id: item.gid, name: item.name, done: item.completed_bytes, total: item.total_bytes, down: item.download_speed_bps, up: 0,
    label: item.queue_held ? "Held" : { active: "Downloading", waiting: "Waiting", paused: "Paused" }[item.status] || item.status,
    tone: item.status === "active" ? "ok" : "warn", stopped: item.status === "paused", busy: true, eta: state.eta[item.gid], forecast: state.forecasts?.[item.gid],
  }));
  const torrents = state.qbt_torrents.map((torrent) => ({
    id: `qbt:${torrent.hash}`, hash: torrent.hash, name: torrent.name, done: torrent.completed_bytes, total: torrent.total_bytes,
    down: torrent.download_speed_bps, up: torrent.upload_speed_bps, label: LABELS[torrent.state] || torrent.state, tone: TONES[torrent.state] || "",
    stopped: isStopped(torrent), busy: isDownloading(torrent) || torrent.state === "stopped" || torrent.upload_speed_bps > 0 || TONES[torrent.state] === "bad",
    eta: isDownloading(torrent) && torrent.state !== "metadata" ? torrent.eta_seconds : null, forecast: state.forecasts?.[`qbt:${torrent.hash}`], category: torrent.category,
  }));
  const rank = (item) => (item.down ? 0 : item.busy && !item.stopped ? 1 : 2);
  return [...downloads, ...torrents]
    .filter((item) => (needle ? item.name.toLowerCase().includes(needle) : filter === "all" || item.busy))
    .sort((a, b) => rank(a) - rank(b));
}

function MonitorRow({ item, open, onOpen, act }) {
  const [removing, setRemoving] = useState(false);
  const progress = percent(item.done, item.total);
  useEffect(() => { if (!open) setRemoving(false); }, [open]);
  return html`<div class=${`mon ${open ? "open" : ""}`}>
    <div class="mon-main" onClick=${(event) => !event.target.closest("button") && onOpen()}>
      <div class="grow col tight"><div class="row" style="gap:6px"><${Icon} name=${item.hash ? "magnet" : "file"} size=${12} /><span class="truncate mon-name" title=${item.name}>${item.name}</span></div>
        <div class=${`bar ${item.tone}`}><span style=${`width:${progress}%`}></span></div>
        <div class="mon-meta"><span class=${item.tone === "bad" ? "error-text" : ""}>${item.label}</span><span>${Math.floor(progress)}% of ${formatBytes(item.total) || "?"}</span>
          ${item.down > 0 && html`<span class="ok-text">↓ ${speed(item.down)}</span>`}${item.up > 0 && html`<span>↑ ${speed(item.up)}</span>`}<span title=${range(item.forecast)}>${eta(item.eta)}</span></div></div>
      <button class="btn btn-ghost btn-icon btn-sm" type="button" title=${item.stopped ? "Start" : "Pause"} aria-label=${`${item.stopped ? "Start" : "Pause"} ${item.name}`}
        onClick=${() => act(item.stopped ? "resume" : "pause", { gid: item.id })}><${Icon} name=${item.stopped ? "play" : "pause"} /></button>
      <button class="btn btn-ghost btn-icon btn-sm danger" type="button" title="Remove" aria-label=${`Remove ${item.name}`} onClick=${() => { onOpen(true); setRemoving(true); }}><${Icon} name="x" /></button>
    </div>
    ${open && removing && html`<div class="mon-extra row"><span class="muted small grow">Remove this?</span>
      <button class="btn btn-ghost btn-sm" type="button" onClick=${() => setRemoving(false)}>Cancel</button>
      <button class="btn btn-destructive btn-sm" type="button" onClick=${() => act("cancel", { gid: item.id, delete_files: true })}>Delete files</button>
      <button class="btn btn-outline btn-sm" type="button" onClick=${() => act("cancel", { gid: item.id, delete_files: false })}>Keep files</button></div>`}
    ${open && !removing && item.hash && html`<${LiveFiles} hash=${item.hash} act=${act} />`}
  </div>`;
}

/** A running torrent's files, refreshed while they're open. */
function LiveFiles({ hash, act }) {
  const [files, setFiles] = useState(null);
  const load = useRef();
  load.current = () => act("torrent_details", { hash }).then((payload) => payload && setFiles(payload.data.files));
  useEffect(() => {
    load.current();
    const timer = setInterval(() => load.current(), 3000);
    return () => clearInterval(timer);
  }, [hash]);
  if (!files) return html`<div class="mon-extra"><${Spinner} /></div>`;
  if (!files.length) return html`<div class="mon-extra muted small">The files show up once a peer sends the list.</div>`;
  const setPriority = (indexes, priority) => {
    setFiles((list) => list.map((file) => (indexes.includes(file.index) ? { ...file, priority } : file)));
    act("torrents", { hashes: [hash], action: "file_priority", files: indexes, priority }).then(() => load.current());
  };
  return html`<div class="mon-extra"><${FileTree} files=${files} onPriority=${setPriority} /></div>`;
}

/** Sign in to a qBittorrent the remote found but can't use yet. */
function SignIn({ qbt, act }) {
  const [username, setUsername] = useState("admin");
  const [password, setPassword] = useState("");
  return html`<div class="connect compact"><div class="connect-title"><${Icon} name="shield" /> qBittorrent needs a login</div>
    <p class="muted small">${qbt.error}. AriaTUI keeps it on its own machine, not in this browser.</p>
    <div class="row"><input class="input input-sm" value=${username} aria-label="Name" onInput=${(event) => setUsername(event.target.value)} />
      <input class="input input-sm" type="password" value=${password} placeholder="Password" aria-label="Password" onInput=${(event) => setPassword(event.target.value)}
        onKeyDown=${(event) => { if (event.key === "Enter") { event.preventDefault(); act("connect_qbittorrent", { username, password }); } }} />
      <button class="btn btn-primary btn-sm" type="button" disabled=${!password} onClick=${() => act("connect_qbittorrent", { username, password })}>Sign in</button></div></div>`;
}

/** Everything the remote is doing, live, for the toolbar popup. */
export function Monitor({ remote, onError }) {
  const [state, setState] = useState(null);
  const [filter, setFilter] = useState("active");
  const [search, setSearch] = useState("");
  const [open, setOpen] = useState(null);
  useEffect(() => {
    setState(null);
    return followState(remote, setState);
  }, [remote.id, remote.base_url]);
  const act = (method, params) => request(remote, method, params).catch((error) => { onError(error.message); });
  if (!state) return html`<div class="monitor"><div class="mon-empty"><${Spinner} /></div></div>`;
  const qbt = state.qbittorrent || { link: "off", stats: {}, network: {} };
  const items = collect({ ...state, qbt_torrents: state.qbt_torrents || [] }, filter, search.trim().toLowerCase());
  const total = state.current_downloads.length + (state.qbt_torrents?.length || 0);
  const connected = qbt.link === "connected";
  const down = state.global.download_speed_bps + (qbt.stats.download_speed_bps || 0);
  const up = state.global.upload_speed_bps + (qbt.stats.upload_speed_bps || 0);
  const limit = state.scheduler.effective_limit_bps;
  const star = state.starlink?.present ? state.starlink : null;
  const showing = filter === "starlink" && !star ? "active" : filter;
  const all = Object.keys(state.forecasts || {}).length > 2 ? state.forecasts.all : null;
  return html`<section class="monitor">
    <div class="mon-head"><b class="tabular">↓ ${speed(down)}</b><span class="muted tabular">↑ ${speed(up)}</span>
      <span class="muted small">${limit == null ? "no limit" : `limit ${speed(limit)}`}</span>${all && html`<span class="muted small" title=${range(all)}>all done ${clock(all.likely)}</span>`}<span class="push"></span>
      ${connected && qbt.network.vpn && html`<span class=${`small ${qbt.network.interface_up ? "ok-text" : "error-text"}`} title=${`Port ${qbt.network.listen_port}, ${qbt.network.status}`}>
        <${Icon} name="shield" size=${12} /> ${qbt.network.interface_up ? qbt.network.interface : "VPN is down"}</span>`}</div>
    ${qbt.link === "needs_login" && html`<div style="padding:0 14px 10px"><${SignIn} qbt=${qbt} act=${act} /></div>`}
    ${qbt.link === "offline" && html`<div class="mon-note warn-text"><${Icon} name="alert" size=${12} /> ${qbt.error}</div>`}
    <div class="mon-tools"><div class="seg sm">${[["active", "In progress"], ["all", `All ${total}`], star && ["starlink", "Starlink"]].filter(Boolean).map(([key, label]) => html`<button type="button" class=${showing === key ? "on" : ""} onClick=${() => setFilter(key)}>${label}</button>`)}</div>
      ${showing !== "starlink" && html`<input class="input input-sm" type="search" placeholder="Search" value=${search} onInput=${(event) => setSearch(event.target.value)} aria-label="Search downloads" />`}</div>
    ${showing === "starlink" ? html`<${StarlinkPanel} remote=${remote} star=${star} />` : html`<div class="mon-list">${items.slice(0, 80).map((item) => html`<${MonitorRow} key=${item.id} item=${item} open=${open === item.id}
        onOpen=${(keep) => setOpen(open === item.id && keep !== true ? null : item.id)} act=${act} />`)}
      ${items.length > 80 && html`<div class="mon-empty muted small">${items.length - 80} more; search to find them</div>`}
      ${items.length === 0 && html`<div class="mon-empty muted">${search ? "Nothing matches" : "Nothing in progress"}</div>`}</div>`}
    <a class="mon-more" href=${`${remote.base_url}/${showing === "starlink" ? "starlink" : connected ? "torrents" : "current"}`} target="_blank" rel="noopener">Open everything <${Icon} name="external" size=${12} /></a>
  </section>`;
}
