// Shared runtime: rendering, the live state store, API calls, formatting,
// and hooks for live previews and autosave. No build step: plain ES modules.
import { h } from "preact";
import { useCallback, useEffect, useReducer, useRef, useState } from "preact/hooks";
import htm from "htm";

export const html = htm.bind(h);

/* ---------------- tiny observable store ---------------- */
export function createStore(initial) {
  let value = initial;
  const listeners = new Set();
  return {
    get: () => value,
    set(next) {
      value = typeof next === "function" ? next(value) : next;
      listeners.forEach((listener) => listener());
    },
    subscribe(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };
}

export function useStore(store) {
  const value = store.get();
  const [, force] = useReducer((n) => n + 1, 0);
  const rendered = useRef(value);
  rendered.current = value;
  useEffect(() => {
    // Catch updates that landed between render and subscribing.
    if (store.get() !== rendered.current) force();
    return store.subscribe(force);
  }, [store]);
  return value;
}

/** The latest daemon state, pushed over the live stream. */
export const appState = createStore(null);
/** Stream health: connecting | live | reconnecting | offline | forbidden. */
export const connection = createStore({ status: "connecting" });
/** Rolling throughput samples for sparklines. */
export const samples = createStore({ global: [], items: {} });
/** Everything moving right now: AriaTUI's own downloads and qBittorrent. */
export const totalDown = (state) => state.global.download_speed_bps + state.qbittorrent.stats.download_speed_bps;
export const totalUp = (state) => state.global.upload_speed_bps + state.qbittorrent.stats.upload_speed_bps;

const GLOBAL_SAMPLES = 90;
const ITEM_SAMPLES = 60;

function recordSamples(state) {
  samples.set((previous) => {
    const global = [...previous.global, { down: totalDown(state), up: totalUp(state) }].slice(-GLOBAL_SAMPLES);
    const items = {};
    for (const item of state.current_downloads) {
      items[item.gid] = [...(previous.items[item.gid] || []), item.download_speed_bps].slice(-ITEM_SAMPLES);
    }
    for (const torrent of state.qbt_torrents) {
      const known = previous.items[torrent.hash];
      const speed = torrent.download_speed_bps || torrent.upload_speed_bps;
      if (known || speed) items[torrent.hash] = [...(known || []), speed].slice(-ITEM_SAMPLES);
    }
    return { global, items };
  });
}

function applyState(state) {
  if (!state) return;
  appState.set(state);
  connection.set({ status: "live" });
  recordSamples(state);
}

const LISTS = { current_downloads: "gid", history_downloads: "gid", qbt_torrents: "hash" };

/** The state after one `delta` event (see src/web/stream.rs). */
function mergeDelta(state, delta) {
  const next = { ...state, ...delta };
  for (const [list, key] of Object.entries(LISTS)) {
    const change = delta[`${list}_delta`];
    if (!change) continue;
    const items = new Map(state[list].map((item) => [item[key], item]));
    // Torrents only bring the fields that changed.
    for (const item of change.changed) items.set(item[key], list === "qbt_torrents" ? { ...items.get(item[key]), ...item } : item);
    next[list] = (change.order || state[list].map((item) => item[key])).map((id) => items.get(id));
    delete next[`${list}_delta`];
  }
  return next;
}

function forbid(message) {
  source?.close();
  connection.set({ status: "forbidden", message });
}

let source;
let retry;
export function startStream() {
  source?.close();
  clearTimeout(retry);
  source = new EventSource("/api/events?delta=true");
  source.onmessage = (event) => applyState(JSON.parse(event.data));
  source.addEventListener("delta", (event) => applyState(mergeDelta(appState.get(), JSON.parse(event.data))));
  source.onerror = () => {
    if (connection.get().status === "forbidden") return;
    connection.set({ status: navigator.onLine ? "reconnecting" : "offline" });
    // EventSource retries network errors itself but gives up on HTTP errors.
    // Ask once why, then try again.
    if (source.readyState !== EventSource.CLOSED) return;
    getJson("/api/state").then(applyState, () => {}).finally(() => {
      if (connection.get().status !== "forbidden") retry = setTimeout(startStream, 3000);
    });
  };
}
addEventListener("offline", () => connection.set({ status: "offline" }));
addEventListener("online", () => startStream());

/* ---------------- API ---------------- */
class ApiError extends Error {
  constructor(message, code) {
    super(message);
    this.code = code;
  }
}

async function call(url, { body, signal } = {}) {
  const init = body === undefined
    ? { signal }
    : { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body), signal };
  const response = await fetch(url, init);
  const data = await response.json().catch(() => null);
  if (response.ok) return data;
  const message = data?.error?.message || `Request failed (${response.status})`;
  if (response.status === 403) forbid(message);
  throw new ApiError(message, data?.error?.code);
}

export const getJson = (url, signal) => call(url, { signal });

/** Runs a daemon request, applies the fresh state it returns, and resolves to its payload. */
export async function request(method, params) {
  const data = await call("/api/request", { body: params === undefined ? { method } : { method, params } });
  applyState(data.state);
  return data.payload;
}

export const updateSettings = (patch) => request("update_settings", patch);

/** Side-effect-free server validation / preview. */
export const preview = (type, fields = {}, signal) => call("/api/preview", { body: { type, ...fields }, signal });

/* ---------------- toasts ---------------- */
export const toasts = createStore([]);
let toastId = 0;
export function toast(title, options = {}) {
  const id = ++toastId;
  toasts.set((list) => [...list.slice(-3), { id, title, ...options }]);
  setTimeout(() => toasts.set((list) => list.filter((entry) => entry.id !== id)), options.duration || 3200);
}
export const toastError = (error) => toast(error?.message || String(error), { kind: "error", duration: 5000 });

/** Wraps an action so callers get a busy key and errors become toasts. */
export function useAction() {
  const [busy, setBusy] = useState(null);
  const run = useCallback(async (key, fn) => {
    setBusy(key);
    try {
      return await fn();
    } catch (error) {
      toastError(error);
      return undefined;
    } finally {
      setBusy(null);
    }
  }, []);
  return [busy, run];
}

/* ---------------- routing ---------------- */
export const route = createStore(location.pathname);
export function navigate(path) {
  if (path === location.pathname) return;
  history.pushState({}, "", path);
  route.set(path);
  scrollTo({ top: 0 });
}
addEventListener("popstate", () => route.set(location.pathname));

/* ---------------- formatting (mirrors src/units.rs) ---------------- */
const KIB = 1024;
const MIB = KIB ** 2;
const GIB = KIB ** 3;
const UNITS = ["B", "KiB", "MiB", "GiB", "TiB"];

export function formatBytes(bytes) {
  let value = Number(bytes) || 0;
  let index = 0;
  while (value >= 1024 && index < UNITS.length - 1) {
    value /= 1024;
    index += 1;
  }
  return index === 0 ? `${value} B` : `${value.toFixed(1)} ${UNITS[index]}`;
}
export const formatSpeed = (bps) => `${formatBytes(bps)}/s`;
export const formatCap = (bps) => (bps == null ? "Unlimited" : formatSpeed(bps));

/** Exact, re-parseable form: `10M`, `256K`, `unlimited`. */
export function formatLimit(bps) {
  if (bps == null) return "unlimited";
  for (const [suffix, size] of [["G", GIB], ["M", MIB], ["K", KIB]]) {
    if (bps >= size && bps % size === 0) return `${bps / size}${suffix}`;
  }
  return String(bps);
}

/** Compact label for chart cells and chips, e.g. `1.5M`, `256K`, `∞`. */
export function shortLimit(bps) {
  if (bps == null) return "∞";
  for (const [suffix, size] of [["G", GIB], ["M", MIB], ["K", KIB]]) {
    if (bps >= size) {
      const value = bps / size;
      return `${value >= 10 || Number.isInteger(value) ? Math.round(value) : value.toFixed(1)}${suffix}`;
    }
  }
  return `${bps}B`;
}

const MULTIPLIERS = {
  "": 1, B: 1, BYTE: 1, BYTES: 1,
  K: KIB, KB: KIB, KIB, KBYTE: KIB, KBYTES: KIB,
  M: MIB, MB: MIB, MIB, MPBS: MIB,
  G: GIB, GB: GIB, GIB,
};

/** Parses a typed speed the same way the daemon does, for instant feedback. */
export function parseLimit(input) {
  const value = String(input ?? "").trim();
  if (value.toLowerCase() === "unlimited") return { ok: true, bps: null, label: "Unlimited" };
  if (!value) return { ok: false, empty: true, error: "Type a speed like 500K, 10M or unlimited" };
  const [, digits, rest] = value.match(/^([\d.]*)(.*)$/);
  if (!digits) return { ok: false, error: "Start with a number, or type “unlimited”" };
  const base = Number(digits);
  if (!Number.isFinite(base) || base < 0) return { ok: false, error: "That number doesn’t look right" };
  const suffix = rest.trim().toUpperCase().replace(/[ \-_.]/g, "").replaceAll("/S", "").replaceAll("PS", "");
  if (!(suffix in MULTIPLIERS)) return { ok: false, error: `Unknown unit “${rest.trim()}” — try K, M, G or MB/s` };
  const bps = Math.round(base * MULTIPLIERS[suffix]);
  return { ok: true, bps, label: formatSpeed(bps) };
}

export function formatEta(seconds) {
  if (seconds == null) return "—";
  const s = Math.max(0, Math.round(seconds));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m ${String(s % 60).padStart(2, "0")}s`;
  const hours = Math.floor(m / 60);
  if (hours < 48) return `${hours}h ${String(m % 60).padStart(2, "0")}m`;
  return `${Math.floor(hours / 24)}d ${hours % 24}h`;
}

/** A clock time that many seconds from now, with the day when that could be mistaken. */
export function clockIn(seconds) {
  const at = new Date(Date.now() + seconds * 1000);
  const time = at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const midnight = new Date();
  midnight.setHours(24, 0, 0, 0);
  const days = Math.floor((at - midnight) / 86400000) + 1;
  if (days <= 0 || seconds < 12 * 3600) return time;
  if (days === 1) return `tomorrow ${time}`;
  if (days < 7) return `${at.toLocaleDateString([], { weekday: "short" })} ${time}`;
  return at.toLocaleDateString([], { day: "numeric", month: "short" });
}

/** "just now", "5m ago", "3h ago", "2d ago". */
export function timeAgo(unixSeconds, now = Date.now()) {
  const s = Math.max(0, Math.round(now / 1000 - unixSeconds));
  if (s < 45) return "just now";
  if (s < 3600) return `${Math.round(s / 60)}m ago`;
  if (s < 86400) return `${Math.round(s / 3600)}h ago`;
  return `${Math.round(s / 86400)}d ago`;
}

export const pct = (item) => (item.total_bytes ? Math.min(100, (item.completed_bytes / item.total_bytes) * 100) : 0);
export const pctLabel = (value) => `${value >= 99.95 || value === 0 ? value.toFixed(0) : value.toFixed(1)}%`;
export const batchLabel = (batch) => (batch == null ? "unassigned" : String(batch));
/** Badge status: "held" when the batch scheduler (not the user) paused it. */
export const statusOf = (item) => (item.queue_held ? "held" : item.status);

/** Whether a download matches a lowercase search needle. */
export function matchesSearch(item, needle) {
  return !needle || [item.name, item.gid, item.primary_path, item.source_uri, item.info_hash, item.error_message]
    .some((value) => value && value.toLowerCase().includes(needle));
}
export const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
export const DAYS_LONG = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
export const hh = (hour) => `${String(hour).padStart(2, "0")}:00`;
export const plural = (count, word, many = `${word}s`) => `${count} ${count === 1 ? word : many}`;

/** "" → null, "12" → 12, anything else → undefined (invalid). Batches are 0–9999. */
export function parseBatch(text) {
  const value = String(text).trim();
  if (!value) return null;
  return /^\d{1,4}$/.test(value) ? Number(value) : undefined;
}

/* ---------------- hooks ---------------- */
function useDebounced(value, delay) {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(value), delay);
    return () => clearTimeout(timer);
  }, [value, delay]);
  return debounced;
}

/**
 * Live server preview that follows the user's typing. `fresh` is true once
 * `data` answers the current payload; stale requests are aborted.
 */
export function usePreview(type, payload, { delay = 220, enabled = true } = {}) {
  const key = JSON.stringify(payload);
  const debounced = useDebounced(key, delay);
  const [result, setResult] = useState({ data: null, key: null, loading: false });
  useEffect(() => {
    if (!enabled) {
      setResult({ data: null, key: null, loading: false });
      return undefined;
    }
    const controller = new AbortController();
    setResult((previous) => ({ ...previous, loading: true }));
    preview(type, JSON.parse(debounced), controller.signal)
      .then((data) => setResult({ data, key: debounced, loading: false }))
      .catch((error) => {
        if (error.name !== "AbortError") setResult({ data: null, key: debounced, loading: false });
      });
    return () => controller.abort();
  }, [type, debounced, enabled]);
  return { data: result.data, loading: result.loading || key !== debounced, fresh: result.key === key };
}

/**
 * Saves `value` a moment after the user stops changing it, as long as it is
 * valid and differs from what the daemon has. Pass `checking` while a live
 * validation is still catching up. Status kinds:
 * idle | dirty | invalid | saving | saved | error.
 */
export function useAutosave({ value, saved, valid = true, checking = false, save, delay = 650 }) {
  const [status, setStatus] = useState({ kind: "idle" });
  const latest = useRef(value);
  latest.current = value;
  const valueKey = JSON.stringify(value);
  const savedKey = JSON.stringify(saved);
  useEffect(() => {
    if (valueKey === savedKey) {
      setStatus((previous) => (previous.kind === "saving" || previous.kind === "saved" ? previous : { kind: "idle" }));
      return undefined;
    }
    if (checking || !valid) {
      setStatus({ kind: checking ? "dirty" : "invalid" });
      return undefined;
    }
    setStatus({ kind: "dirty" });
    const timer = setTimeout(async () => {
      setStatus({ kind: "saving" });
      try {
        await save(latest.current);
        setStatus({ kind: "saved" });
        setTimeout(() => setStatus((previous) => (previous.kind === "saved" ? { kind: "idle" } : previous)), 1800);
      } catch (error) {
        setStatus({ kind: "error", error: error.message });
      }
    }, delay);
    return () => clearTimeout(timer);
  }, [valueKey, savedKey, valid, checking]);
  return status;
}

/**
 * A local draft seeded from server data. It follows the server while
 * untouched, and becomes untouched again once the server catches up.
 */
export function useDraft(serverValue) {
  const serverKey = JSON.stringify(serverValue);
  const [draft, setDraft] = useState(serverValue);
  const touched = useRef(false);
  const lastServer = useRef(serverKey);
  if (touched.current && JSON.stringify(draft) === serverKey) touched.current = false;
  useEffect(() => {
    if (serverKey === lastServer.current) return;
    lastServer.current = serverKey;
    if (!touched.current) setDraft(serverValue);
  }, [serverKey]);
  const update = useCallback((next) => {
    touched.current = true;
    setDraft(next);
  }, []);
  const reset = useCallback(() => {
    touched.current = false;
    setDraft(JSON.parse(lastServer.current));
  }, []);
  return [draft, update, reset];
}

export function useNow(interval = 1000) {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), interval);
    return () => clearInterval(timer);
  }, [interval]);
  return now;
}

export function useHotkey(key, handler, deps = []) {
  useEffect(() => {
    const listener = (event) => {
      if (event.target.closest?.("input, textarea, select, [contenteditable]")) return;
      if (event.metaKey || event.ctrlKey || event.altKey || event.key !== key) return;
      event.preventDefault();
      handler(event);
    };
    addEventListener("keydown", listener);
    return () => removeEventListener("keydown", listener);
  }, deps);
}

/** A string setting remembered in this browser. */
export function useLocal(key, fallback) {
  const storageKey = `ariatui.${key}`;
  const [value, setValue] = useState(() => {
    try {
      return localStorage.getItem(storageKey) ?? fallback;
    } catch (_) {
      return fallback;
    }
  });
  const update = useCallback((next) => {
    try {
      localStorage.setItem(storageKey, next);
    } catch (_) {}
    setValue(next);
  }, [storageKey]);
  return [value, update];
}

export function copyText(text, label = "Copied") {
  navigator.clipboard?.writeText(text).then(() => toast(label), toastError);
}

/* ---------------- icons (lucide geometry) ---------------- */
const ICONS = {
  download: "M12 15V3m0 12-4-4m4 4 4-4M2 17l.6 2.4A2 2 0 0 0 4.5 21h15a2 2 0 0 0 1.9-1.6L22 17",
  up: "m5 12 7-7 7 7M12 19V5",
  down: "M12 5v14m7-7-7 7-7-7",
  history: "M3 12a9 9 0 1 0 3-6.7L3 8m0-5v5h5m4-1v5l4 2",
  gauge: "m12 14 4-4M3.3 19a10 10 0 1 1 17.4 0",
  folder: "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.7-.9l-.8-1.2A2 2 0 0 0 7.9 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z",
  magnet: "m6 15-4-4 6.8-6.8a5.7 5.7 0 0 1 8 8L10 19l-4-4 6.8-6.8a.1.1 0 0 0-.1-.1L6 15Zm-1.3-2.7 4 4M15 6.3l4 4",
  bell: "M10.3 21a1.9 1.9 0 0 0 3.4 0M3.3 15.3A1 1 0 0 0 4 17h16a1 1 0 0 0 .7-1.7C19.4 14 18 12.5 18 8A6 6 0 0 0 6 8c0 4.5-1.4 6-2.7 7.3",
  shield: "M20 13c0 5-3.5 7.5-7.7 9a1 1 0 0 1-.7 0C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.2-2.7a1.2 1.2 0 0 1 1.6 0C14.5 3.8 17 5 19 5a1 1 0 0 1 1 1z",
  pause: "M14 4h4v16h-4zM6 4h4v16H6z",
  play: "M6 3l14 9-14 9V3z",
  x: "M18 6 6 18M6 6l12 12",
  plus: "M5 12h14M12 5v14",
  minus: "M5 12h14",
  search: "m21 21-4.3-4.3M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16z",
  grip: "M9 5h.01M9 12h.01M9 19h.01M15 5h.01M15 12h.01M15 19h.01",
  chevron: "m6 9 6 6 6-6",
  check: "M20 6 9 17l-5-5",
  copy: "M8 8h12v12H8zM4 16V4h12",
  trash: "M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2",
  undo: "M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11",
  redo: "m15 14 5-5-5-5m5 5H9.5a5.5 5.5 0 0 0 0 11H13",
  file: "M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7zM14 2v4a2 2 0 0 0 2 2h4",
  clock: "M12 6v6l4 2M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z",
  zap: "M4 14a1 1 0 0 1-.8-1.6l9.9-10.2a.5.5 0 0 1 .9.5l-1.9 6a1 1 0 0 0 .9 1.3h7a1 1 0 0 1 .8 1.6l-9.9 10.2a.5.5 0 0 1-.9-.5l1.9-6a1 1 0 0 0-.9-1.3z",
  turtle: "m12 10 2 4v3a1 1 0 0 0 1 1h2a1 1 0 0 0 1-1v-3a8 8 0 1 0-16 0v3a1 1 0 0 0 1 1h2a1 1 0 0 0 1-1v-3l2-4h4ZM4.8 7.6 3.1 6a2 2 0 0 1 2.8-2.8l1.6 1.7M18 14h2a2 2 0 0 0 2-2V9",
  calendar: "M8 2v4M16 2v4M3 10h18M5 4h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z",
  more: "M12 13a1 1 0 1 0 0-2 1 1 0 0 0 0 2zM19 13a1 1 0 1 0 0-2 1 1 0 0 0 0 2zM5 13a1 1 0 1 0 0-2 1 1 0 0 0 0 2z",
  alert: "M12 8v4m0 4h.01M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z",
  ok: "M22 11.1V12a10 10 0 1 1-5.9-9.1M22 4 12 14l-3-3",
  send: "M14.5 21.7a.5.5 0 0 0 .9 0L22 2.7a.5.5 0 0 0-.6-.6L2.3 8.6a.5.5 0 0 0 0 .9l7.9 3.2a2 2 0 0 1 1.1 1.1zM21.9 2.1 11 13",
  layers: "m12.8 2.2 8.6 3.9a1 1 0 0 1 0 1.8l-8.6 3.9a2 2 0 0 1-1.6 0L2.6 7.9a1 1 0 0 1 0-1.8l8.6-3.9a2 2 0 0 1 1.6 0zM2 12l9.2 4.2a2 2 0 0 0 1.6 0L22 12M2 17l9.2 4.2a2 2 0 0 0 1.6 0L22 17",
  film: "M4 3h16a1 1 0 0 1 1 1v16a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1zM7 3v18M17 3v18M3 8h4M3 12h18M3 16h4M17 8h4M17 16h4",
  music: "M9 18V5l12-2v13M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM21 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0z",
  tag: "M12.6 2.6A2 2 0 0 0 11.2 2H4a2 2 0 0 0-2 2v7.2a2 2 0 0 0 .6 1.4l8.7 8.7a2.4 2.4 0 0 0 3.4 0l6.6-6.6a2.4 2.4 0 0 0 0-3.4zM7.5 7.5h.01",
  settings: "M4 21v-7M4 10V3M12 21v-9M12 8V3M20 21v-5M20 12V3M1 14h6M9 8h6M17 16h6",
  disk: "M22 12H2M5.5 5.1 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.5-6.9A2 2 0 0 0 16.8 4H7.2a2 2 0 0 0-1.7 1.1zM6 16h.01M10 16h.01",
  pipette: "m2 22 1-1h3l9-9M3 21v-3l9-9m3-3 3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3l.4.4z",
  brush: "m9.1 11.1 7.7-7.7a2.1 2.1 0 1 1 3 3l-7.7 7.7M5.6 13.6c-1.7 0-3 1.3-3 3 0 1.3-2.4 1.5-2 2 1.1 1.5 3 2 4.5 2 2.2 0 4-1.8 4-4 0-1.7-1.3-3-3-3",
  wifioff: "M12 20h.01M8.5 16.4a5 5 0 0 1 7 0M2 8.8a15 15 0 0 1 4.2-2.8M19 12.9a10 10 0 0 0-2.4-1.7M2 2l20 20",
  sync: "M21 12a9 9 0 0 1-15.5 6.2L3 16m0 5v-5h5M3 12a9 9 0 0 1 15.5-6.2L21 8m0-5v5h-5",
  globe: "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20zM2 12h20M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z",
  phone: "M7 2h10a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2zM12 18h.01",
  monitor: "M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM8 21h8M12 17v4",
  network: "M9 2h6v6H9zM2 16h6v6H2zM16 16h6v6h-6zM5 16v-4h14v4M12 12V8",
  dish: "M4 10a7.3 7.3 0 0 0 10 10ZM9 15l3-3M17 13a6 6 0 0 0-6-6M21 13A10 10 0 0 0 11 3",
  router: "M4 14h16a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2zM6 18h.01M10 18h.01M15 10v4M17.8 7.2a4 4 0 0 0-5.6 0M20.7 4.3a8 8 0 0 0-11.4 0",
  cable: "M17 19a1 1 0 0 1-1-1v-2a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v2a1 1 0 0 1-1 1zM17 21v-2M21 21v-2M19 14V6.5a3.5 3.5 0 0 0-7 0v11a3.5 3.5 0 0 1-7 0V10M3 5V3M7 5V3M4 10a2 2 0 0 1-2-2V6a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2a2 2 0 0 1-2 2z",
  sparkles: "M9.9 15.5A2 2 0 0 0 8.5 14l-6.1-1.6a.5.5 0 0 1 0-1L8.5 10A2 2 0 0 0 9.9 8.5l1.6-6.1a.5.5 0 0 1 1 0L14 8.5a2 2 0 0 0 1.5 1.5l6.1 1.6a.5.5 0 0 1 0 1L15.5 14a2 2 0 0 0-1.5 1.5l-1.6 6.1a.5.5 0 0 1-1 0z",
  eraser: "m7 21-4.3-4.3a1 1 0 0 1 0-1.4l10-10a1 1 0 0 1 1.4 0l5.6 5.6a1 1 0 0 1 0 1.4L11 21M22 21H7M5 11l9 9",
};

export function Icon({ name, size = 14, stroke = 2, class: className = "" }) {
  return html`<svg class=${className} width=${size} height=${size} viewBox="0 0 24 24" fill="none" stroke="currentColor"
    stroke-width=${stroke} stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d=${ICONS[name] || ""} /></svg>`;
}
