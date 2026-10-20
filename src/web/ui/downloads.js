// Downloads: live queue, batches, inline edits, drag ordering, live add flow.
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import {
  html, Icon, act, appState, samples, useStore, useAction, usePreview, useHotkey, getJson, preview, toast, toastError,
  formatBytes, formatSpeed, formatEta, pct, pctLabel, batchLabel, plural, copyText,
} from "./lib.js";
import {
  Button, Badge, Card, Dialog, Popover, MenuItem, Progress, Sparkline, Segmented, Stepper, Empty, StatusLine,
  Spinner, Kbd,
} from "./components.js";

const FILTERS = [
  { value: "all", label: "All", test: () => true },
  { value: "active", label: "Active", test: (item) => item.status === "active" },
  { value: "waiting", label: "Waiting", test: (item) => item.status === "waiting" && !item.queue_held },
  { value: "paused", label: "Paused", test: (item) => item.status === "paused" && !item.queue_held },
  { value: "held", label: "Held", test: (item) => item.queue_held },
];

const SORTS = {
  queue: { label: "Queue", compare: () => 0 },
  name: { label: "Name", compare: (a, b) => a.name.localeCompare(b.name) },
  batch: { label: "Batch", compare: (a, b) => (a.batch ?? Infinity) - (b.batch ?? Infinity) },
  progress: { label: "Progress", compare: (a, b) => pct(b) - pct(a) },
  speed: { label: "Speed", compare: (a, b) => b.download_speed_bps - a.download_speed_bps },
  eta: { label: "ETA", compare: (a, b, eta) => (eta[a.gid] ?? Infinity) - (eta[b.gid] ?? Infinity) },
};

const remembered = (key, fallback) => localStorage.getItem(`ariatui.${key}`) || fallback;
function usePersisted(key, fallback) {
  const [value, setValue] = useState(() => remembered(key, fallback));
  return [value, (next) => { localStorage.setItem(`ariatui.${key}`, next); setValue(next); }];
}

export const statusOf = (item) => (item.queue_held ? "held" : item.status);

function matches(item, needle) {
  if (!needle) return true;
  return [item.name, item.gid, item.primary_path, item.source_uri, item.info_hash, item.error_message]
    .some((value) => value && value.toLowerCase().includes(needle));
}

/** Name with the live search match highlighted. */
export function Highlight({ text, needle }) {
  if (!needle) return text;
  const index = text.toLowerCase().indexOf(needle);
  if (index < 0) return text;
  return html`${text.slice(0, index)}<mark style="background:#fafafa;color:#000;border-radius:2px">${text.slice(index, index + needle.length)}</mark>${text.slice(index + needle.length)}`;
}

export function DownloadsPage() {
  const state = useStore(appState);
  const [search, setSearch] = useState("");
  const [filter, setFilter] = usePersisted("dl.filter", "all");
  const [sort, setSort] = usePersisted("dl.sort", "queue");
  const [selected, setSelected] = useState(null);
  const [adding, setAdding] = useState(false);
  const [cancelling, setCancelling] = useState(null);
  const [pending, setPending] = useState({});
  const [busy, run] = useAction();
  const searchRef = useRef();
  const needle = search.trim().toLowerCase();

  const items = state.current_downloads;
  const counts = Object.fromEntries(FILTERS.map((entry) => [entry.value, items.filter(entry.test).length]));
  const visible = useMemo(() => {
    const test = FILTERS.find((entry) => entry.value === filter)?.test || (() => true);
    const list = items.filter((item) => test(item) && matches(item, needle));
    const compare = SORTS[sort]?.compare;
    return compare && sort !== "queue" ? [...list].sort((a, b) => compare(a, b, state.eta)) : list;
  }, [items, filter, needle, sort, state.eta]);
  const selectedItem = items.find((item) => item.gid === selected);

  useHotkey("/", () => searchRef.current?.focus(), []);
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
      return await fn();
    } catch (error) {
      toastError(error);
      return undefined;
    } finally {
      setPending((map) => {
        const next = { ...map };
        delete next[gid];
        return next;
      });
    }
  }
  const togglePause = (item) =>
    item.status === "active"
      ? withPending(item.gid, "Pausing…", () => act("pause", { gid: item.gid }))
      : withPending(item.gid, "Resuming…", () => act("resume", { gid: item.gid }));
  function cancel(item) {
    const behavior = state.scheduler.remembered_cancel_behavior;
    if (behavior === "ask") return setCancelling(item);
    const deleteFiles = behavior === "delete_partials";
    withPending(item.gid, "Cancelling…", async () => {
      await act("cancel", { gid: item.gid, delete_files: deleteFiles });
      toast(`Cancelled ${item.name}`, { desc: deleteFiles ? "Partial files deleted" : "Partial files kept" });
    });
  }

  return html`
    <div class="toolbar">
      <div class="input-wrap search">
        <${Icon} name="search" size=${13} />
        <input ref=${searchRef} class="input" type="search" placeholder="Search name, path, link…" value=${search}
          onInput=${(event) => setSearch(event.target.value)} onKeyDown=${(event) => event.key === "Escape" && setSearch("")} />
        <span class="adornment">${needle ? html`<span class="tabular">${visible.length}/${items.length}</span>` : html`<${Kbd}>/</${Kbd}>`}</span>
      </div>
      <${Segmented} label="Filter downloads" value=${filter} onChange=${setFilter}
        options=${FILTERS.map((entry) => ({ value: entry.value, label: entry.label, count: counts[entry.value] }))} />
      <select class="select" style="width:auto" value=${sort} onChange=${(event) => setSort(event.target.value)} aria-label="Sort">
        ${Object.entries(SORTS).map(([value, entry]) => html`<option value=${value}>Sort: ${entry.label}</option>`)}
      </select>
      <div class="grow"></div>
      <span class="row muted" data-tip="Downloads that transfer at the same time">Slots
        <${Stepper} label="Download slots" value=${state.queue.slots} min=${1} max=${16}
          onChange=${(slots) => run("slots", () => act("set_slots", { slots }).then(() => toast(`${plural(slots, "slot")} at once`)))} />
        ${busy === "slots" && html`<${Spinner} />`}
      </span>
      <${Button} size="sm" variant="ghost" icon="pause" loading=${busy === "pause_all"} onClick=${() => run("pause_all", () => act("pause_all"))}>Pause all</${Button}>
      <${Button} size="sm" variant="ghost" icon="play" loading=${busy === "resume_all"} onClick=${() => run("resume_all", () => act("resume_all"))}>Resume all</${Button}>
      <${Button} size="sm" variant="primary" icon="plus" onClick=${() => setAdding(true)}>Add <${Kbd}>N</${Kbd}></${Button}>
    </div>
    <${Batches} />
    <div class=${`dl-layout ${selectedItem ? "with-detail" : ""}`}>
      <${Card} class="dl-list">
        <div class="dl-head">
          <span></span>
          ${[["name", "Name"], ["status", null], ["batch", "Batch"], ["progress", "Progress"], ["speed", "Speed"], ["eta", "ETA"]].map(([key, label]) =>
            key === "status" ? html`<span>Status</span>` : html`<button class=${sort === key ? "on" : ""} onClick=${() => setSort(sort === key ? "queue" : key)}>
              ${label}${sort === key && html`<${Icon} name="chevron" size=${11} />`}</button>`)}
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
  const hold = (batch) => run(`hold-${batch.target}`, () => act("hold_batch", { batch: batch.target }).then(() => toast(`Holding batch ${batchLabel(batch.target)}`)));
  const start = (batch) => run(`start-${batch.target}`, () => act("start_batch", { batch: batch.target }).then(() => toast(`Batch ${batchLabel(batch.target)} started`)));
  return html`<div class="batches" aria-label="Batches">
    <span class="muted row" style="font-size:12px"><${Icon} name="layers" size=${13} />Batches run lowest first</span>
    ${queue.batches.map((batch) => {
      const live = JSON.stringify(queue.active_batch) === JSON.stringify(batch.target);
      const key = String(batch.target);
      return html`<span class=${`batch-chip ${live ? "live" : ""}`} key=${key}>
        ${live && html`<${Icon} name="play" size=${10} />`}
        <strong class="tabular">${batch.target == null ? "Unassigned" : `#${batch.target}`}</strong>
        <span class="counts">
          ${batch.running > 0 && html`<span data-tip="Downloading"><${Icon} name="down" size=${11} />${batch.running}</span>`}
          ${batch.waiting > 0 && html`<span data-tip="Waiting"><${Icon} name="clock" size=${11} />${batch.waiting}</span>`}
          ${batch.paused > 0 && html`<span data-tip="Paused"><${Icon} name="pause" size=${11} />${batch.paused}</span>`}
          ${batch.held > 0 && html`<span data-tip="Held for its turn"><${Icon} name="layers" size=${11} />${batch.held}</span>`}
        </span>
        <${Popover} align="left" trigger=${({ toggle }) => html`<${Button} size="xs" variant="ghost" icon=${busy?.endsWith(key) ? undefined : "more"}
          loading=${busy?.endsWith(key)} aria-label=${`Batch ${key} actions`} onClick=${toggle} />`}>
          ${({ close }) => html`
            <${MenuItem} icon="zap" desc="Pause the other batches and run this one" onClick=${() => { close(); start(batch); }}>Start now</${MenuItem}>
            <${MenuItem} icon="pause" desc="Stays paused until you start it" onClick=${() => { close(); hold(batch); }}>Hold</${MenuItem}>`}
        </${Popover}>
      </span>`;
    })}
  </div>`;
}

function DownloadRows({ items, reorderable, selected, pending, needle, onSelect, onToggle, onCancel }) {
  const state = useStore(appState);
  const series = useStore(samples).items;
  const [order, setOrder] = useState(null);
  const [drag, setDrag] = useState(null);
  const [drop, setDrop] = useState(null);
  const armed = useRef(null);
  useEffect(() => setOrder(null), [items]);
  const shown = order ? order.map((gid) => items.find((item) => item.gid === gid)).filter(Boolean) : items;

  async function reorder(gid, target, position) {
    const list = shown.map((item) => item.gid).filter((id) => id !== gid);
    list.splice(list.indexOf(target) + (position === "after" ? 1 : 0), 0, gid);
    setOrder(list);
    try {
      await act("reorder", { gid, target, position });
    } catch (error) {
      setOrder(null);
      toastError(error);
    }
  }
  const canMove = (item) => reorderable && (item.status === "waiting" || item.status === "paused");

  return shown.map((item) => {
    const status = statusOf(item);
    const progress = pct(item);
    const busyLabel = pending[item.gid];
    const movable = canMove(item);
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
      onDrop=${(event) => { event.preventDefault(); if (drop && drag) reorder(drag, drop.gid, drop.position); }}
      onDragEnd=${() => { setDrag(null); setDrop(null); armed.current = null; }}>
      <span class=${`grip ${movable ? "" : "off"}`} data-tip=${movable ? "Drag, or Alt+↑/↓" : undefined} tabindex=${movable ? 0 : -1}
        onPointerDown=${() => { armed.current = item.gid; }}
        onKeyDown=${(event) => {
          if (!event.altKey || !["ArrowUp", "ArrowDown"].includes(event.key)) return;
          event.preventDefault();
          const index = shown.indexOf(item);
          const target = shown[index + (event.key === "ArrowUp" ? -1 : 1)];
          if (target) reorder(item.gid, target.gid, event.key === "ArrowUp" ? "before" : "after");
        }}><${Icon} name="grip" size=${14} /></span>
      <div class="dl-name">
        <span class="title"><${Icon} name=${item.info_hash ? "magnet" : "file"} size=${13} />
          <span class="truncate" title=${item.name}><${Highlight} text=${item.name} needle=${needle} /></span></span>
        <${Progress} value=${progress} tone=${status} />
      </div>
      <span class="dl-cell"><${Badge} variant=${status}>${busyLabel ? html`<${Spinner} />${busyLabel.replace("…", "")}` : status}</${Badge}></span>
      <${BatchInput} item=${item} />
      <span class="dl-cell" title=${`${formatBytes(item.completed_bytes)} of ${formatBytes(item.total_bytes)}`}>
        <span>${pctLabel(progress)}</span> <span class="muted">· ${formatBytes(item.total_bytes)}</span>
      </span>
      <span class="dl-cell dl-speed">
        <${Sparkline} values=${series[item.gid]} width=${40} height=${14} color=${item.status === "active" ? "var(--success)" : "#525252"} />
        <span class=${item.download_speed_bps ? "" : "muted"}>${item.download_speed_bps ? formatSpeed(item.download_speed_bps) : "—"}</span>
      </span>
      <span class="dl-cell dim">${formatEta(state.eta[item.gid])}</span>
      <span class="dl-meta-m">
        <span>${pctLabel(progress)}</span><span>${item.download_speed_bps ? formatSpeed(item.download_speed_bps) : status}</span>
        <span>${formatEta(state.eta[item.gid])}</span><span>batch ${batchLabel(item.batch)}</span>
      </span>
      <span class="dl-actions">
        ${(item.status === "active" || item.status === "paused") && html`<${Button} size="sm" variant="ghost"
          icon=${item.status === "active" ? "pause" : "play"} disabled=${!!busyLabel}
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
  const valid = text.trim() === "" || (/^\d+$/.test(text.trim()) && Number(text) <= 9999);
  useEffect(() => {
    if (text.trim() === server || !valid) return undefined;
    const timer = setTimeout(save, 700);
    return () => clearTimeout(timer);
  }, [text]);
  async function save() {
    if (text.trim() === server || !valid) return;
    setPhase("saving");
    try {
      await act("set_batch", { gid: item.gid, batch: text.trim() === "" ? null : Number(text) });
      setPhase("saved");
      setTimeout(() => setPhase("idle"), 1200);
    } catch (error) {
      toastError(error);
      setPhase("idle");
      setText(server);
    }
  }
  return html`<span class="batch-cell" data-tip=${valid ? "Same number = download together" : "0–9999, or blank"}>
    <input class=${`batch-input ${valid ? "" : "invalid"}`} style=${valid ? "" : "border-color:#6b2525"} inputmode="numeric"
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

function Details({ item, onClose, onToggle, onCancel, pending }) {
  const state = useStore(appState);
  const series = useStore(samples).items[item.gid];
  const [detail, setDetail] = useState(null);
  const lastFetch = useRef(0);
  useEffect(() => setDetail(null), [item.gid]);
  useEffect(() => {
    if (Date.now() - lastFetch.current < 1500 && detail) return undefined;
    const controller = new AbortController();
    lastFetch.current = Date.now();
    getJson(`/api/ui/downloads/${encodeURIComponent(item.gid)}`, controller.signal).then(setDetail).catch(() => {});
    return () => controller.abort();
  }, [item.gid, state]);
  const progress = pct(item);
  const status = statusOf(item);
  const projection = detail?.projection;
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
        ${(item.status === "active" || item.status === "paused") && html`<${Button} size="sm" variant="outline" icon=${item.status === "active" ? "pause" : "play"}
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
        ${item.error_message && html`<dt>Error</dt><dd style="color:#fca5a5">${item.error_message}</dd>`}
      </dl>
      ${projection && projection.phases.length > 0 && html`<div class="col" style="gap:8px">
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
            <span class="muted truncate">${phase.speed === 0 ? "waiting for its batch" : phase.peer_count ? `shared with ${phase.peer_names.slice(0, 2).join(", ")}${phase.peer_count > 2 ? ` +${phase.peer_count - 2}` : ""}` : "full share"}${phase.finished_peer ? ` · until ${phase.finished_peer} ends` : ""}</span></li>`)}
          ${projection.phase_count > 8 && html`<li><i></i><span class="muted">+${projection.phase_count - 8} more phases</span></li>`}
        </ul>
      </div>`}
    </div>
  </${Card}>`;
}

/** Live add flow: classifies, resolves and routes the link while you type. */
function AddDialog({ open, onClose }) {
  const state = useStore(appState);
  const [url, setUrl] = useState("");
  const [batch, setBatch] = useState("");
  const [choice, setChoice] = useState(0);
  const [custom, setCustom] = useState("");
  const [busy, run] = useAction();
  useEffect(() => {
    if (!open) return;
    setUrl("");
    setBatch("");
    setChoice(0);
    setCustom("");
    navigator.clipboard?.readText?.().then((text) => {
      if (/^(https?|ftp|sftp|magnet):/i.test(text.trim())) setUrl((current) => current || text.trim());
    }).catch(() => {});
  }, [open]);

  const links = url.split(/\s+/).map((line) => line.trim()).filter(Boolean);
  const multiple = links.length > 1;
  const batchValid = batch.trim() === "" || (/^\d+$/.test(batch.trim()) && Number(batch) <= 9999);
  const batchValue = batch.trim() === "" ? null : Number(batch);
  const { data: resolved, loading } = usePreview("download", { url: links[0] || "" }, { delay: 380, enabled: open && links.length === 1 });
  const customRoute = usePreview("route", { name: custom.trim() }, { delay: 180, enabled: open && choice === -1 && !!custom.trim() });
  useEffect(() => { setChoice(0); setCustom(resolved?.display_name || ""); }, [resolved?.display_name]);

  const existing = state.queue.batches.find((entry) => entry.target === batchValue);
  const batchHint = !batchValid ? "Use 0–9999, or leave blank"
    : batchValue == null ? "Unassigned — runs after numbered batches"
    : existing ? `Joins batch ${batchValue} (${plural(existing.running + existing.waiting + existing.paused + existing.held, "download")})`
    : `New batch ${batchValue}`;
  const filename = !resolved?.needs_filename ? undefined : choice === -1 ? custom.trim() : resolved.choices[choice]?.name;
  const route = choice === -1 ? customRoute.data : resolved?.needs_filename ? resolved.choices[choice]?.route : resolved?.route;
  const ready = multiple ? batchValid : resolved?.ok && batchValid && (!resolved.needs_filename || !!filename);

  async function submit() {
    if (!ready) return;
    await run("add", async () => {
      if (multiple) {
        let added = 0;
        for (const link of links) {
          const result = await act("add", { url: link, batch: batchValue });
          if (result?.needs_filename) {
            const resolvedLink = await preview("download", { url: link });
            await act("add", { url: link, batch: batchValue, filename: resolvedLink.display_name });
          }
          added += 1;
        }
        toast(`Added ${plural(added, "download")}`);
      } else {
        await act("add", { url: links[0], batch: batchValue, filename });
        toast(`Added ${filename || resolved.display_name}`, { desc: route?.destination });
      }
      onClose();
    });
  }

  const resolution = links.length === 0 ? html`<${StatusLine}>HTTP(S), FTP, SFTP and magnet links · paste several to add them all</${StatusLine}>`
    : multiple ? html`<div class="resolve-card ready"><div class="row"><${Icon} name="layers" size=${14} /><strong>${plural(links.length, "link")}</strong>
        <span class="muted">· each uses its server filename</span></div></div>`
    : loading && !resolved ? html`<div class="resolve-card"><${StatusLine} loading>Checking the link…</${StatusLine}></div>`
    : resolved && !resolved.ok ? html`<div class="resolve-card"><${StatusLine} tone="error" icon="alert">${resolved.error}</${StatusLine}></div>`
    : resolved ? html`<div class="resolve-card ready">
        <div class="row">
          <${Icon} name=${resolved.kind === "magnet" ? "magnet" : "file"} size=${14} />
          <strong class="truncate grow">${filename || resolved.display_name}</strong>
          ${loading ? html`<${Spinner} />` : html`<${Badge} variant="ok">${resolved.kind === "magnet" ? "magnet" : "resolved"}</${Badge}>`}
        </div>
        ${resolved.final_url && resolved.final_url !== links[0] && html`<div class="muted truncate" style="font-size:12px" title=${resolved.final_url}>↳ redirects to ${resolved.final_url}</div>`}
        ${resolved.needs_filename && html`<div class="col" role="radiogroup" aria-label="Filename">
          ${resolved.choices.map((entry, index) => html`<label class=${`choice ${choice === index ? "checked" : ""}`}>
            <input type="radio" name="fname" checked=${choice === index} onChange=${() => setChoice(index)} />
            <span><small>${entry.label}</small><span class="truncate">${entry.name}</span></span></label>`)}
          <label class=${`choice ${choice === -1 ? "checked" : ""}`}>
            <input type="radio" name="fname" checked=${choice === -1} onChange=${() => setChoice(-1)} />
            <span><small>Custom</small><input class="input input-sm" value=${custom} onFocus=${() => setChoice(-1)}
              onInput=${(event) => { setChoice(-1); setCustom(event.target.value); }} aria-label="Custom filename" /></span>
          </label>
        </div>`}
        ${route && html`<div class="dest"><${Icon} name="folder" size=${13} />
          ${route.error ? html`<span style="color:#fca5a5">${route.error}</span>`
            : html`<span class="mono truncate grow" title=${route.destination}>${route.destination}</span>
              <${Badge} class="mono">${route.fallback ? "fallback" : `rule ${route.index + 1}`}</${Badge}>`}
        </div>`}
      </div>`
    : null;

  return html`<${Dialog} open=${open} onClose=${onClose} title="Add download" desc="We check the link as you type." wide
    footer=${html`<span class="muted grow" style="font-size:12px">${ready ? html`<${Kbd}>Ctrl</${Kbd}><${Kbd}>Enter</${Kbd}> to add` : ""}</span>
      <${Button} variant="ghost" onClick=${onClose}>Cancel</${Button}>
      <${Button} variant="primary" icon="plus" disabled=${!ready} loading=${busy === "add"} onClick=${submit}>
        ${multiple ? `Add ${links.length}` : filename || resolved?.display_name ? "Add download" : "Add"}</${Button}>`}>
    <div onKeyDown=${(event) => { if (event.key === "Enter" && (event.ctrlKey || event.metaKey || !multiple)) { event.preventDefault(); submit(); } }} class="col" style="gap:12px">
      <div class="field">
        <span class="field-label">Link</span>
        <textarea class="input mono" rows=${Math.min(6, Math.max(1, url.split("\n").length))} autofocus spellcheck="false"
          placeholder="https://example.com/file.iso  or  magnet:?xt=…" value=${url} onInput=${(event) => setUrl(event.target.value)}></textarea>
      </div>
      ${resolution}
      <div class="field" style="max-width:260px">
        <span class="field-label">Batch <span class="muted">· optional</span></span>
        <input class=${`input ${batchValid ? "" : "invalid"}`} inputmode="numeric" placeholder="unassigned" value=${batch} onInput=${(event) => setBatch(event.target.value)} />
        <${StatusLine} tone=${batchValid ? "" : "error"}>${batchHint}</${StatusLine}>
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
      await act("cancel", {
        gid: item.gid,
        delete_files: deleteFiles,
        remember: remember ? (deleteFiles ? "delete_partials" : "keep_partials") : undefined,
      });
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
