// Downloads: live queue, batches, inline edits, drag ordering, live add flow.
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import {
  html, Icon, appState, samples, useStore, useAction, usePreview, useHotkey, useLocal, getJson, request, updateSettings,
  toast, toastError, formatBytes, formatSpeed, formatEta, pct, pctLabel, batchLabel, parseBatch, plural, copyText,
  statusOf, matchesSearch,
} from "./lib.js";
import {
  Button, Badge, Card, Dialog, Popover, MenuItem, Progress, Sparkline, Segmented, Stepper, Empty, StatusLine,
  Spinner, Kbd, SearchBox, SortSelect, Highlight,
} from "./components.js";

const FILTERS = [
  { value: "all", label: "All", test: () => true },
  { value: "active", label: "Active", test: (item) => item.status === "active" },
  { value: "waiting", label: "Waiting", test: (item) => item.status === "waiting" && !item.queue_held },
  { value: "paused", label: "Paused", test: (item) => item.status === "paused" && !item.queue_held },
  { value: "held", label: "Held", test: (item) => item.queue_held },
];

const SORTS = {
  queue: { label: "Queue" },
  name: { label: "Name", compare: (a, b) => a.name.localeCompare(b.name) },
  batch: { label: "Batch", compare: (a, b) => (a.batch ?? Infinity) - (b.batch ?? Infinity) },
  progress: { label: "Progress", compare: (a, b) => pct(b) - pct(a) },
  speed: { label: "Speed", compare: (a, b) => b.download_speed_bps - a.download_speed_bps },
  eta: { label: "ETA", compare: (a, b, eta) => (eta[a.gid] ?? Infinity) - (eta[b.gid] ?? Infinity) },
};

const COLUMNS = [["name", "Name"], ["status", null], ["batch", "Batch"], ["progress", "Progress"], ["speed", "Speed"], ["eta", "ETA"]];

const canPause = (item) => item.status === "active" || item.status === "paused";

export function DownloadsPage() {
  const state = useStore(appState);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = useLocal("dl.filter", "all");
  const [sort, setSort] = useLocal("dl.sort", "queue");
  const [selected, setSelected] = useState(null);
  const [adding, setAdding] = useState(false);
  const [cancelling, setCancelling] = useState(null);
  const [pending, setPending] = useState({});
  const [busy, run] = useAction();
  const needle = search.trim().toLowerCase();

  const items = state.current_downloads;
  const counts = Object.fromEntries(FILTERS.map((entry) => [entry.value, items.filter(entry.test).length]));
  const visible = useMemo(() => {
    const test = (FILTERS.find((entry) => entry.value === filter) || FILTERS[0]).test;
    const list = items.filter((item) => test(item) && matchesSearch(item, needle));
    const compare = SORTS[sort]?.compare;
    return compare ? [...list].sort((a, b) => compare(a, b, state.eta)) : list;
  }, [items, filter, needle, sort, state.eta]);
  const selectedItem = items.find((item) => item.gid === selected);

  useHotkey("n", () => setAdding(true), []);
  useHotkey("Escape", () => setSelected(null), []);
  useHotkey("j", () => step(1), [visible, selected]);
  useHotkey("k", () => step(-1), [visible, selected]);
  useHotkey(" ", () => selectedItem && togglePause(selectedItem), [selectedItem]);
  function step(delta) {
    const index = visible.findIndex((item) => item.gid === selected);
    const next = visible[Math.max(0, Math.min(visible.length - 1, index + delta))];
    if (next) setSelected(next.gid);
  }

  async function withPending(gid, label, fn) {
    setPending((map) => ({ ...map, [gid]: label }));
    try {
      await fn();
    } catch (error) {
      toastError(error);
    } finally {
      setPending(({ [gid]: _, ...rest }) => rest);
    }
  }
  const togglePause = (item) =>
    item.status === "active"
      ? withPending(item.gid, "Pausing", () => request("pause", { gid: item.gid }))
      : withPending(item.gid, "Resuming", () => request("resume", { gid: item.gid }));
  function cancel(item) {
    const behavior = state.scheduler.remembered_cancel_behavior;
    if (behavior === "ask") return setCancelling(item);
    const deleteFiles = behavior === "delete_partials";
    return withPending(item.gid, "Cancelling", async () => {
      await request("cancel", { gid: item.gid, delete_files: deleteFiles });
      toast(`Cancelled ${item.name}`, { desc: deleteFiles ? "Partial files deleted" : "Partial files kept" });
    });
  }
  const setSlots = (slots) => run("slots", async () => {
    await updateSettings({ queue_slots: slots });
    toast(`${plural(slots, "slot")} at once`);
  });

  return html`
    <div class="toolbar">
      <${SearchBox} value=${search} onInput=${setSearch} placeholder="Search name, path, link…" shown=${visible.length} total=${items.length} />
      <${Segmented} label="Filter downloads" value=${filter} onChange=${setFilter}
        options=${FILTERS.map((entry) => ({ value: entry.value, label: entry.label, count: counts[entry.value] }))} />
      <${SortSelect} sorts=${SORTS} value=${sort} onChange=${setSort} />
      <div class="grow"></div>
      <span class="row muted" data-tip="Downloads that transfer at the same time">Slots
        <${Stepper} label="Download slots" value=${state.queue.slots} min=${1} max=${16} onChange=${setSlots} />
        ${busy === "slots" && html`<${Spinner} />`}
      </span>
      <${Button} size="sm" variant="ghost" icon="pause" loading=${busy === "pause_all"} onClick=${() => run("pause_all", () => request("pause_all"))}>Pause all</${Button}>
      <${Button} size="sm" variant="ghost" icon="play" loading=${busy === "resume_all"} onClick=${() => run("resume_all", () => request("resume_all"))}>Resume all</${Button}>
      <${Button} size="sm" variant="primary" icon="plus" onClick=${() => setAdding(true)}>Add <${Kbd}>N</${Kbd}></${Button}>
    </div>
    <${Batches} />
    <div class=${`dl-layout ${selectedItem ? "with-detail" : ""}`}>
      <${Card} class="dl-list">
        <div class="dl-head">
          <span></span>
          ${COLUMNS.map(([key, label]) => label
            ? html`<button class=${sort === key ? "on" : ""} onClick=${() => setSort(sort === key ? "queue" : key)}>
                ${label}${sort === key && html`<${Icon} name="chevron" size=${11} />`}</button>`
            : html`<span>Status</span>`)}
          <span></span>
        </div>
        ${visible.length === 0
          ? html`<${Empty} icon=${items.length ? "search" : "download"} title=${items.length ? "Nothing matches" : "No downloads yet"}>
              ${items.length
                ? html`<${Button} size="sm" variant="outline" onClick=${() => { setSearch(""); setFilter("all"); }}>Clear filters</${Button}>`
                : html`<div class="col" style="align-items:center">Paste a link or magnet to start.
                    <${Button} size="sm" variant="primary" icon="plus" onClick=${() => setAdding(true)}>Add download</${Button}></div>`}
            </${Empty}>`
          : html`<${DownloadRows} items=${visible} reorderable=${sort === "queue" && !needle} selected=${selected} pending=${pending}
              needle=${needle} onSelect=${(gid) => setSelected(gid === selected ? null : gid)} onToggle=${togglePause} onCancel=${cancel} />`}
      </${Card}>
      ${selectedItem && html`<${Details} item=${selectedItem} onClose=${() => setSelected(null)} onToggle=${togglePause} onCancel=${cancel} pending=${pending[selectedItem.gid]} />`}
    </div>
    <${AddDialog} open=${adding} onClose=${() => setAdding(false)} />
    <${CancelDialog} item=${cancelling} onClose=${() => setCancelling(null)} />`;
}

function Batches() {
  const { queue } = useStore(appState);
  const [busy, run] = useAction();
  if (!queue.batches.length) return null;
  const batchAction = (method, batch, message) =>
    run(`${method}-${batch.target}`, async () => {
      await request(method, { target: batch.target });
      toast(message);
    });
  return html`<div class="batches" aria-label="Batches">
    <span class="muted row" style="font-size:12px"><${Icon} name="layers" size=${13} />Batches run lowest first</span>
    ${queue.batches.map((batch) => {
      const live = queue.active_batch === (batch.target ?? "unassigned");
      const key = String(batch.target);
      const loading = busy?.endsWith(`-${key}`);
      return html`<span class=${`batch-chip ${live ? "live" : ""}`} key=${key}>
        ${live && html`<${Icon} name="play" size=${10} />`}
        <strong class="tabular">${batch.target == null ? "Unassigned" : `#${batch.target}`}</strong>
        <span class="counts">
          ${batch.running > 0 && html`<span data-tip="Downloading"><${Icon} name="down" size=${11} />${batch.running}</span>`}
          ${batch.waiting > 0 && html`<span data-tip="Waiting"><${Icon} name="clock" size=${11} />${batch.waiting}</span>`}
          ${batch.paused > 0 && html`<span data-tip="Paused"><${Icon} name="pause" size=${11} />${batch.paused}</span>`}
          ${batch.held > 0 && html`<span data-tip="Held for its turn"><${Icon} name="layers" size=${11} />${batch.held}</span>`}
        </span>
        <${Popover} align="left" trigger=${({ toggle }) => html`<${Button} size="xs" variant="ghost" icon=${loading ? undefined : "more"}
          loading=${loading} aria-label=${`Batch ${batchLabel(batch.target)} actions`} onClick=${toggle} />`}>
          ${({ close }) => html`
            <${MenuItem} icon="zap" desc="Pause the other batches and run this one"
              onClick=${() => { close(); batchAction("start_batch", batch, `Batch ${batchLabel(batch.target)} started`); }}>Start now</${MenuItem}>
            <${MenuItem} icon="pause" desc="Stays paused until you start it"
              onClick=${() => { close(); batchAction("hold_batch", batch, `Holding batch ${batchLabel(batch.target)}`); }}>Hold</${MenuItem}>`}
        </${Popover}>
      </span>`;
    })}
  </div>`;
}

/** How many queue places `gid` moves to land before/after `target`. */
function queueOffset(gids, gid, target, position) {
  const rest = gids.filter((id) => id !== gid);
  return rest.indexOf(target) + (position === "after" ? 1 : 0) - gids.indexOf(gid);
}

const isMovable = (item) => item.status === "waiting" || item.status === "paused";

function DownloadRows({ items, reorderable, selected, pending, needle, onSelect, onToggle, onCancel }) {
  const state = useStore(appState);
  const series = useStore(samples).items;
  const [order, setOrder] = useState(null);
  const [drag, setDrag] = useState(null);
  const [drop, setDrop] = useState(null);
  const armed = useRef(null);
  useEffect(() => setOrder(null), [items]);
  const shown = order ? order.map((gid) => items.find((item) => item.gid === gid)).filter(Boolean) : items;

  async function move(gid, target, position) {
    const offset = queueOffset(state.current_downloads.map((item) => item.gid), gid, target, position);
    if (!offset) return;
    const list = shown.map((item) => item.gid).filter((id) => id !== gid);
    list.splice(list.indexOf(target) + (position === "after" ? 1 : 0), 0, gid);
    setOrder(list);
    try {
      await request("move_download", { gid, offset });
    } catch (error) {
      setOrder(null);
      toastError(error);
    }
  }

  return shown.map((item, index) => {
    const status = statusOf(item);
    const progress = pct(item);
    const busyLabel = pending[item.gid];
    const movable = reorderable && isMovable(item);
    const speed = item.download_speed_bps ? formatSpeed(item.download_speed_bps) : null;
    return html`<div key=${item.gid} role="row" aria-selected=${item.gid === selected}
      class=${`dl-row ${item.gid === selected ? "selected" : ""} ${busyLabel ? "busy" : ""} ${drag === item.gid ? "dragging" : ""} ${drop?.gid === item.gid ? `drop-${drop.position}` : ""}`}
      draggable=${movable && armed.current === item.gid}
      onClick=${(event) => !event.target.closest("button, input, a") && onSelect(item.gid)}
      onDragStart=${(event) => { setDrag(item.gid); event.dataTransfer.effectAllowed = "move"; event.dataTransfer.setData("text/plain", item.gid); }}
      onDragOver=${(event) => {
        if (!drag || drag === item.gid || !movable) return;
        event.preventDefault();
        const rect = event.currentTarget.getBoundingClientRect();
        setDrop({ gid: item.gid, position: event.clientY < rect.top + rect.height / 2 ? "before" : "after" });
      }}
      onDrop=${(event) => { event.preventDefault(); if (drop && drag) move(drag, drop.gid, drop.position); }}
      onDragEnd=${() => { setDrag(null); setDrop(null); armed.current = null; }}>
      <span class=${`grip ${movable ? "" : "off"}`} data-tip=${movable ? "Drag, or Alt+↑/↓" : undefined} tabindex=${movable ? 0 : -1}
        onPointerDown=${() => { armed.current = item.gid; }}
        onKeyDown=${(event) => {
          if (!movable || !event.altKey || (event.key !== "ArrowUp" && event.key !== "ArrowDown")) return;
          event.preventDefault();
          const up = event.key === "ArrowUp";
          const target = shown[index + (up ? -1 : 1)];
          if (target && isMovable(target)) move(item.gid, target.gid, up ? "before" : "after");
        }}><${Icon} name="grip" size=${14} /></span>
      <div class="dl-name">
        <span class="title"><${Icon} name=${item.info_hash ? "magnet" : "file"} size=${13} />
          <span class="truncate" title=${item.name}><${Highlight} text=${item.name} needle=${needle} /></span></span>
        <${Progress} value=${progress} tone=${status} />
      </div>
      <span class="dl-cell"><${Badge} variant=${status}>${busyLabel ? html`<${Spinner} />${busyLabel}` : status}</${Badge}></span>
      <${BatchInput} item=${item} />
      <span class="dl-cell" title=${`${formatBytes(item.completed_bytes)} of ${formatBytes(item.total_bytes)}`}>
        <span>${pctLabel(progress)}</span> <span class="muted">· ${formatBytes(item.total_bytes)}</span>
      </span>
      <span class="dl-cell dl-speed">
        <${Sparkline} values=${series[item.gid]} width=${40} height=${14} color=${item.status === "active" ? "var(--success)" : "#525252"} />
        <span class=${speed ? "" : "muted"}>${speed || "—"}</span>
      </span>
      <span class="dl-cell dim">${formatEta(state.eta[item.gid])}</span>
      <span class="dl-meta-m">
        <span>${pctLabel(progress)}</span><span>${speed || status}</span>
        <span>${formatEta(state.eta[item.gid])}</span><span>batch ${batchLabel(item.batch)}</span>
      </span>
      <span class="dl-actions">
        ${canPause(item) && html`<${Button} size="sm" variant="ghost" icon=${item.status === "active" ? "pause" : "play"} disabled=${!!busyLabel}
          aria-label=${item.status === "active" ? "Pause" : "Resume"} data-tip=${item.status === "active" ? "Pause" : "Resume"}
          onClick=${() => onToggle(item)} />`}
        <${Button} size="sm" variant="ghost" class="danger" icon="x" aria-label="Cancel" data-tip="Cancel" data-tip-pos="left" disabled=${!!busyLabel} onClick=${() => onCancel(item)} />
      </span>
    </div>`;
  });
}

/** Batch number that saves itself a moment after typing stops. */
function BatchInput({ item }) {
  const server = item.batch == null ? "" : String(item.batch);
  const [text, setText] = useState(server);
  const [phase, setPhase] = useState("idle");
  const focused = useRef(false);
  useEffect(() => {
    if (!focused.current && phase !== "saving") setText(server);
  }, [server]);
  const value = parseBatch(text);
  const valid = value !== undefined;
  const changed = valid && text.trim() !== server;
  useEffect(() => {
    if (!changed) return undefined;
    const timer = setTimeout(save, 700);
    return () => clearTimeout(timer);
  }, [text]);
  async function save() {
    if (!changed) return;
    setPhase("saving");
    try {
      await request("set_batch", { gid: item.gid, batch: value });
      setPhase("saved");
      setTimeout(() => setPhase("idle"), 1200);
    } catch (error) {
      toastError(error);
      setPhase("idle");
      setText(server);
    }
  }
  return html`<span class="batch-cell" data-tip=${valid ? "Same number = download together" : "0–9999, or blank"}>
    <input class=${`batch-input ${valid ? "" : "invalid"}`} inputmode="numeric"
      aria-label=${`Batch for ${item.name}`} placeholder="—" value=${text}
      onFocus=${() => { focused.current = true; }} onBlur=${() => { focused.current = false; save(); }}
      onInput=${(event) => setText(event.target.value)}
      onKeyDown=${(event) => { if (event.key === "Enter") event.target.blur(); if (event.key === "Escape") { setText(server); event.target.blur(); } }} />
    ${phase === "saving" && html`<${Spinner} />`}
    ${phase === "saved" && html`<span class="tick"><${Icon} name="check" size=${12} /></span>`}
  </span>`;
}

const PHASE_COLORS = { schedule: "#3987e5", peer: "#199e70", done: "#c98500" };
const PHASE_NAMES = { schedule: "until the schedule changes", peer: "until a peer finishes", done: "finishes" };

function phaseNote(phase) {
  if (phase.speed === 0) return "waiting for its batch";
  const shared = phase.peer_count
    ? `shared with ${phase.peer_names.slice(0, 2).join(", ")}${phase.peer_count > 2 ? ` +${phase.peer_count - 2}` : ""}`
    : "full share";
  return phase.finished_peer ? `${shared} · until ${phase.finished_peer} ends` : shared;
}

/** The schedule-aware projection, refetched at most every 1.5 s while state changes. */
function useProjection(gid) {
  const state = useStore(appState);
  const [projection, setProjection] = useState(null);
  const lastFetch = useRef(0);
  useEffect(() => {
    setProjection(null);
    lastFetch.current = 0;
  }, [gid]);
  useEffect(() => {
    if (Date.now() - lastFetch.current < 1500) return undefined;
    lastFetch.current = Date.now();
    const controller = new AbortController();
    getJson(`/api/downloads/${encodeURIComponent(gid)}/projection`, controller.signal)
      .then((data) => setProjection(data.projection))
      .catch(() => {});
    return () => controller.abort();
  }, [gid, state]);
  return projection;
}

function Details({ item, onClose, onToggle, onCancel, pending }) {
  const series = useStore(samples).items[item.gid];
  const projection = useProjection(item.gid);
  const progress = pct(item);
  const status = statusOf(item);
  const total = projection ? Math.max(1, ...projection.phases.map((phase) => phase.start + phase.duration)) : 1;
  const now = Date.now();
  const clock = (offset) => new Date(now + offset * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

  return html`<${Card} class="detail">
    <div class="card-head">
      <div class="grow col" style="gap:2px"><div class="card-title truncate" title=${item.name}>${item.name}</div>
        <div class="row"><${Badge} variant=${status}>${pending || status}</${Badge}><span class="muted tabular">batch ${batchLabel(item.batch)}</span></div></div>
      <${Button} size="sm" variant="ghost" icon="x" aria-label="Close details" onClick=${onClose} />
    </div>
    <div class="card-body col" style="gap:12px">
      <div class="col" style="gap:6px">
        <div class="row"><span class="big-pct">${pctLabel(progress)}</span><span class="grow"></span>
          <span class="muted tabular">${formatBytes(item.completed_bytes)} / ${formatBytes(item.total_bytes)}</span></div>
        <${Progress} value=${progress} tone=${status} large />
      </div>
      <div class="row" style="justify-content:space-between">
        <div class="col" style="gap:0"><span class="muted" style="font-size:11.5px">Speed</span><strong class="tabular">${formatSpeed(item.download_speed_bps)}</strong></div>
        <${Sparkline} values=${series} width=${150} height=${30} />
      </div>
      <div class="row">
        ${canPause(item) && html`<${Button} size="sm" variant="outline" icon=${item.status === "active" ? "pause" : "play"}
          disabled=${!!pending} onClick=${() => onToggle(item)}>${item.status === "active" ? "Pause" : "Resume"}</${Button}>`}
        <${Button} size="sm" variant="outline" icon="x" class="danger" disabled=${!!pending} onClick=${() => onCancel(item)}>Cancel</${Button}>
        ${item.source_uri && html`<${Button} size="sm" variant="ghost" icon="copy" onClick=${() => copyText(item.source_uri, "Link copied")}>Link</${Button}>`}
      </div>
      <dl class="kv">
        <dt>ETA</dt><dd>${formatEta(item.eta_seconds)} <span class="muted">now</span>${projection && html` · ${formatEta(projection.eta)} <span class="muted">on schedule</span>`}</dd>
        <dt>Realtime</dt><dd>${formatSpeed(item.realtime_download_speed_bps)}</dd>
        ${item.connections != null && html`<dt>Peers</dt><dd>${item.connections}${item.num_seeders != null ? ` · ${item.num_seeders} seeders` : ""}</dd>`}
        <dt>Path</dt><dd class="mono">${item.primary_path || "—"}</dd>
        <dt>Source</dt><dd class="mono truncate" title=${item.source_uri}>${item.source_uri || "—"}</dd>
        ${item.info_hash && html`<dt>Hash</dt><dd class="mono">${item.info_hash}</dd>`}
        <dt>GID</dt><dd class="mono">${item.gid}</dd>
        ${item.error_message && html`<dt>Error</dt><dd class="err">${item.error_message}</dd>`}
      </dl>
      ${projection?.phases.length > 0 && html`<div class="col" style="gap:8px">
        <div class="row"><strong style="font-size:12.5px">Projected on schedule</strong><span class="grow"></span>
          <span class="muted tabular">${formatSpeed(projection.speed_now)} now</span></div>
        <div class="phase-bar" role="img" aria-label="Projected download phases">
          ${projection.phases.map((phase) => html`<span data-tip=${`${clock(phase.start)}–${clock(phase.start + phase.duration)} · ${formatSpeed(phase.speed)}`}
            style=${`flex:${Math.max(phase.duration / total, 0.02)};background:${PHASE_COLORS[phase.end]}`}></span>`)}
        </div>
        <div class="legend">${Object.entries(PHASE_NAMES).map(([key, label]) => html`<span><i style=${`background:${PHASE_COLORS[key]}`}></i>${label}</span>`)}</div>
        <ul class="phase-list">
          ${projection.phases.slice(0, 8).map((phase) => html`<li><i style=${`background:${PHASE_COLORS[phase.end]}`}></i>
            <span>${phase.start ? clock(phase.start) : "now"}–${phase.end === "done" ? "done" : clock(phase.start + phase.duration)}</span>
            <span>${formatSpeed(phase.speed)}</span>
            <span class="muted truncate">${phaseNote(phase)}</span></li>`)}
          ${projection.phase_count > 8 && html`<li><i></i><span class="muted">+${projection.phase_count - 8} more phases</span></li>`}
        </ul>
      </div>`}
    </div>
  </${Card}>`;
}

const SOURCE_LABELS = { server: "From the server", redirect: "After redirects", url: "From the link", magnet: "Torrent name" };
const DOWNLOADABLE = /^(https?|ftp|sftp|magnet):/i;

/** Live add flow: resolves the link and shows where it will land while you type. */
function AddDialog({ open, onClose }) {
  const { queue } = useStore(appState);
  const [url, setUrl] = useState("");
  const [batch, setBatch] = useState("");
  const [choice, setChoice] = useState(0);
  const [custom, setCustom] = useState("");
  const [directory, setDirectory] = useState("");
  const [busy, run] = useAction();
  useEffect(() => {
    if (!open) return;
    setUrl("");
    setBatch("");
    setDirectory("");
    navigator.clipboard?.readText?.().then((text) => {
      if (DOWNLOADABLE.test(text.trim())) setUrl((current) => current || text.trim());
    }).catch(() => {});
  }, [open]);

  const links = url.split(/\s+/).filter(Boolean);
  const multiple = links.length > 1;
  const batchValue = parseBatch(batch);
  const batchValid = batchValue !== undefined;
  const folder = directory.trim();

  const link = usePreview("link", { url: links[0] || "" }, { delay: 380, enabled: open && links.length === 1 });
  const resolved = link.data?.ok ? link.data.resolved : null;
  const candidates = resolved?.candidates || [];
  const isFile = resolved?.kind === "file";
  const candidatesKey = JSON.stringify(candidates);
  useEffect(() => {
    setChoice(0);
    setCustom(candidates[0]?.name || "");
  }, [candidatesKey]);
  const filename = !isFile ? undefined : choice === -1 ? custom.trim() : candidates[choice]?.name;
  const routeName = filename ?? candidates[0]?.name ?? "";

  const directories = usePreview("directories", {}, { enabled: open });
  const destination = usePreview("destination", { name: routeName, directory: folder || undefined }, { delay: 180, enabled: open && !!routeName });
  const dest = destination.fresh ? destination.data : null;
  const destError = dest?.error || dest?.name_error;

  const existing = queue.batches.find((entry) => entry.target === batchValue);
  const batchHint = !batchValid ? "Use 0–9999, or leave blank"
    : batchValue == null ? "Unassigned — runs after numbered batches"
    : existing ? `Joins batch ${batchValue} (${plural(existing.running + existing.waiting + existing.paused + existing.held, "download")})`
    : `New batch ${batchValue}`;
  const ready = batchValid && (multiple || (!!resolved && link.fresh && (!isFile || !!filename) && !!dest && !destError));

  function submit() {
    if (!ready || busy) return;
    run("add", async () => {
      const common = { batch: batchValue, directory: folder || undefined };
      if (multiple) {
        let added = 0;
        try {
          for (const each of links) {
            await request("add_download", { url: each, ...common });
            added += 1;
          }
        } catch (error) {
          throw new Error(`Added ${added} of ${links.length}: ${error.message}`);
        }
        toast(`Added ${plural(added, "download")}`);
      } else {
        const { data } = await request("add_download", { url: links[0], filename, ...common });
        toast(`Added ${data.name}`, { desc: data.directory });
      }
      onClose();
    });
  }

  let resolution = null;
  if (links.length === 0) {
    resolution = html`<${StatusLine}>HTTP(S), FTP, SFTP and magnet links · paste several to add them all</${StatusLine}>`;
  } else if (multiple) {
    resolution = html`<div class="resolve-card ready"><div class="row"><${Icon} name="layers" size=${14} /><strong>${plural(links.length, "link")}</strong>
      <span class="muted">· each uses its best filename</span></div></div>`;
  } else if (!resolved) {
    resolution = html`<div class="resolve-card">${link.loading || !link.data
      ? html`<${StatusLine} loading>Checking the link…</${StatusLine}>`
      : html`<${StatusLine} tone="error" icon="alert">${link.data.error}</${StatusLine}>`}</div>`;
  } else {
    const kindBadge = resolved.kind === "file" ? (resolved.total_bytes ? formatBytes(resolved.total_bytes) : "file") : resolved.kind;
    resolution = html`<div class="resolve-card ready">
      <div class="row">
        <${Icon} name=${isFile ? "file" : "magnet"} size=${14} />
        <strong class="truncate grow">${routeName}</strong>
        ${link.loading ? html`<${Spinner} />` : html`<${Badge} variant=${isFile ? "ok" : "info"} class=${resolved.total_bytes ? "mono" : ""}>${kindBadge}</${Badge}>`}
      </div>
      ${resolved.final_url && resolved.final_url !== links[0] && html`<div class="muted truncate" style="font-size:12px" title=${resolved.final_url}>↳ redirects to ${resolved.final_url}</div>`}
      ${resolved.warning && html`<${StatusLine} tone="warn" icon="alert">${resolved.warning}</${StatusLine}>`}
      ${isFile && html`<div class="col" role="radiogroup" aria-label="Filename">
        ${candidates.map((entry, index) => html`<label class=${`choice ${choice === index ? "checked" : ""}`}>
          <input type="radio" name="fname" checked=${choice === index} onChange=${() => setChoice(index)} />
          <span><small>${SOURCE_LABELS[entry.source] || entry.source}</small><span class="truncate">${entry.name}</span></span></label>`)}
        <label class=${`choice ${choice === -1 ? "checked" : ""}`}>
          <input type="radio" name="fname" checked=${choice === -1} onChange=${() => setChoice(-1)} />
          <span><small>Custom</small><input class="input input-sm" value=${custom} onFocus=${() => setChoice(-1)}
            onInput=${(event) => { setChoice(-1); setCustom(event.target.value); }} aria-label="Custom filename" /></span>
        </label>
      </div>`}
      ${dest && html`<div class="dest"><${Icon} name="folder" size=${13} />
        ${destError ? html`<span class="err">${destError}</span>`
          : html`<span class="mono truncate grow" title=${dest.destination}>${dest.destination}</span>
            ${!dest.exists && html`<${Badge} variant="warn">new folder</${Badge}>`}
            <${Badge} class="mono">${dest.overridden ? "chosen" : dest.rule == null ? "default folder" : `rule ${dest.rule + 1}`}</${Badge}>`}
      </div>`}
    </div>`;
  }

  return html`<${Dialog} open=${open} onClose=${onClose} title="Add download" desc="We check the link as you type." wide
    footer=${html`<span class="muted grow" style="font-size:12px">${ready ? html`<${Kbd}>Ctrl</${Kbd}><${Kbd}>Enter</${Kbd}> to add` : ""}</span>
      <${Button} variant="ghost" onClick=${onClose}>Cancel</${Button}>
      <${Button} variant="primary" icon="plus" disabled=${!ready} loading=${busy === "add"} onClick=${submit}>
        ${multiple ? `Add ${links.length}` : "Add download"}</${Button}>`}>
    <div onKeyDown=${(event) => { if (event.key === "Enter" && (event.ctrlKey || event.metaKey || !multiple)) { event.preventDefault(); submit(); } }} class="col" style="gap:12px">
      <div class="field">
        <span class="field-label">Link</span>
        <textarea class="input mono" rows=${Math.min(6, Math.max(1, url.split("\n").length))} autofocus spellcheck="false"
          placeholder="https://example.com/file.iso  or  magnet:?xt=…" value=${url} onInput=${(event) => setUrl(event.target.value)}></textarea>
      </div>
      ${resolution}
      <div class="row wrap" style="gap:12px;align-items:flex-start">
        <div class="field grow" style="min-width:220px">
          <span class="field-label">Folder <span class="muted">· optional</span></span>
          <input class=${`input mono ${dest?.error && folder ? "invalid" : ""}`} list="add-folders" placeholder="Chosen by your folder rules"
            spellcheck="false" value=${directory} onInput=${(event) => setDirectory(event.target.value)} />
          <datalist id="add-folders">${(directories.data?.directories || []).map((entry) => html`<option value=${entry.path}>${entry.source}</option>`)}</datalist>
        </div>
        <div class="field" style="width:220px">
          <span class="field-label">Batch <span class="muted">· optional</span></span>
          <input class=${`input ${batchValid ? "" : "invalid"}`} inputmode="numeric" placeholder="unassigned" value=${batch} onInput=${(event) => setBatch(event.target.value)} />
          <${StatusLine} tone=${batchValid ? "" : "error"}>${batchHint}</${StatusLine}>
        </div>
      </div>
    </div>
  </${Dialog}>`;
}

function CancelDialog({ item, onClose }) {
  const [remember, setRemember] = useState(false);
  const [busy, run] = useAction();
  useEffect(() => setRemember(false), [item?.gid]);
  const cancel = (deleteFiles) =>
    run(deleteFiles ? "delete" : "keep", async () => {
      if (remember) await updateSettings({ remembered_cancel_behavior: deleteFiles ? "delete_partials" : "keep_partials" });
      await request("cancel", { gid: item.gid, delete_files: deleteFiles });
      toast(`Cancelled ${item.name}`, { desc: deleteFiles ? "Partial files deleted" : "Partial files kept" });
      onClose();
    });
  return html`<${Dialog} open=${!!item} onClose=${onClose} title="Cancel download?" desc=${item?.name}
    footer=${html`<label class="row muted grow" style="font-size:12px;cursor:pointer"><input type="checkbox" checked=${remember}
        onChange=${(event) => setRemember(event.target.checked)} />Remember my choice</label>
      <${Button} variant="outline" loading=${busy === "keep"} onClick=${() => cancel(false)}>Keep files</${Button}>
      <${Button} variant="destructive" loading=${busy === "delete"} onClick=${() => cancel(true)}>Delete files</${Button}>`}>
    <p class="muted">${item && `${pctLabel(pct(item))} (${formatBytes(item.completed_bytes)}) has been downloaded. Keep the partial file, or delete it?`}</p>
  </${Dialog}>`;
}
