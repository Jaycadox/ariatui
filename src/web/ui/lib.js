// Shared runtime: rendering, the live state store, API calls, formatting,
// and hooks for live previews and autosave. No build step: plain ES modules.
import { h } from "preact";
import { useEffect, useReducer, useRef, useState, useCallback } from "preact/hooks";
import htm from "htm";

export const html = htm.bind(h);

/* ---------------- tiny observable store ---------------- */
function createStore(initial) {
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
/** Stream health: connecting | live | reconnecting | offline. */
export const connection = createStore({ status: "connecting", at: 0 });
/** Rolling throughput samples for sparklines. */
export const samples = createStore({ global: [], items: {} });

const SAMPLE_LIMIT = 90;

function recordSamples(state) {
  const at = Date.now();
  samples.set((previous) => {
    const global = [...previous.global, { at, down: state.global.download_speed_bps, up: state.global.upload_speed_bps }];
    while (global.length > SAMPLE_LIMIT) global.shift();
    const items = {};
    for (const item of state.current_downloads) {
      const series = [...(previous.items[item.gid] || []), item.download_speed_bps];
      while (series.length > 60) series.shift();
      items[item.gid] = series;
    }
    return { global, items };
  });
}

export function applyState(state) {
  if (!state) return;
  appState.set(state);
  connection.set({ status: "live", at: Date.now() });
  recordSamples(state);
}

function toLogin() {
  const next = location.pathname + location.search;
  location.replace(`/login?next=${encodeURIComponent(next)}`);
}

let source;
export function startStream() {
  if (source) source.close();
  source = new EventSource("/api/ui/events");
  source.onmessage = (event) => applyState(JSON.parse(event.data));
  source.addEventListener("unauthorized", toLogin);
  source.onerror = async () => {
    connection.set({ ...connection.get(), status: navigator.onLine ? "reconnecting" : "offline" });
    try {
      const response = await fetch("/api/ui/state", { credentials: "same-origin" });
      if (response.status === 401) toLogin();
    } catch (_) {
      /* the stream reconnects on its own */
    }
  };
}
addEventListener("offline", () => connection.set({ ...connection.get(), status: "offline" }));
addEventListener("online", () => startStream());

/* ---------------- API ---------------- */
async function post(url, body) {
  const response = await fetch(url, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (response.status === 401) {
    toLogin();
    throw new Error("Signed out");
  }
  const data = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(data.error || `Request failed (${response.status})`);
  return data;
}

/** Runs a mutation and applies the fresh state it returns. */
export async function act(type, payload = {}) {
  const data = await post("/api/ui/action", { type, ...payload });
  applyState(data.state);
  return data.result;
}

/** Side-effect-free server validation / preview. */
export function preview(type, payload = {}, signal) {
  return fetch("/api/ui/preview", {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ type, ...payload }),
    signal,
  }).then((response) => {
    if (response.status === 401) toLogin();
    return response.json();
  });
}

export async function getJson(url, signal) {
  const response = await fetch(url, { credentials: "same-origin", signal });
  if (response.status === 401) toLogin();
  return response.json();
}

/* ---------------- toasts ---------------- */
export const toasts = createStore([]);
let toastId = 0;
export function toast(title, options = {}) {
  const id = ++toastId;
  toasts.set((list) => [...list.slice(-3), { id, title, ...options }]);
  setTimeout(() => toasts.set((list) => list.filter((entry) => entry.id !== id)), options.duration || 3200);
}
export const toastError = (error) => toast(error?.message || String(error), { kind: "error", duration: 5000 });

/** Wraps an action so callers get a busy flag and errors become toasts. */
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

export function formatLimit(bps) {
  if (bps == null) return "unlimited";
  const G = 1024 ** 3;
  const M = 1024 ** 2;
  if (bps >= G && bps % G === 0) return `${bps / G}G`;
  if (bps >= M && bps % M === 0) return `${bps / M}M`;
  if (bps >= 1024 && bps % 1024 === 0) return `${bps / 1024}K`;
  return String(bps);
}

/** Compact label for chart cells and chips, e.g. `1.5M`, `256K`, `∞`. */
export function shortLimit(bps) {
  if (bps == null) return "∞";
  const steps = [["G", 1024 ** 3], ["M", 1024 ** 2], ["K", 1024]];
  for (const [suffix, size] of steps) {
    if (bps >= size) {
      const value = bps / size;
      return `${value >= 10 || Number.isInteger(value) ? Math.round(value) : value.toFixed(1)}${suffix}`;
    }
  }
  return `${bps}B`;
}

const MULTIPLIERS = {
  "": 1, B: 1, BYTE: 1, BYTES: 1,
  K: 1024, KB: 1024, KIB: 1024, KBYTE: 1024, KBYTES: 1024, KBPS: 1024, KIBPS: 1024,
  M: 1024 ** 2, MB: 1024 ** 2, MIB: 1024 ** 2, MBPS: 1024 ** 2, MIBPS: 1024 ** 2, MPBS: 1024 ** 2,
  G: 1024 ** 3, GB: 1024 ** 3, GIB: 1024 ** 3, GBPS: 1024 ** 3, GIBPS: 1024 ** 3,
};

/** Parses a typed speed the same way the daemon does. */
export function parseLimit(input) {
  const value = String(input ?? "").trim();
  if (value.toLowerCase() === "unlimited" || value === "∞") return { ok: true, bps: null, label: "Unlimited" };
  if (!value) return { ok: false, empty: true, error: "Type a speed like 500K, 10M or unlimited" };
  const match = value.match(/^([\d.]*)(.*)$/);
  if (!match[1]) return { ok: false, error: "Start with a number, or type “unlimited”" };
  const base = Number(match[1]);
  if (!Number.isFinite(base) || base < 0) return { ok: false, error: "That number doesn’t look right" };
  const suffix = match[2].trim().toUpperCase().replace(/[ \-_.]/g, "").replaceAll("/S", "").replaceAll("PS", "");
  if (!(suffix in MULTIPLIERS)) return { ok: false, error: `Unknown unit “${match[2].trim()}” — try K, M, G or MB/s` };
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

export const pct = (item) => (item.total_bytes ? Math.min(100, (item.completed_bytes / item.total_bytes) * 100) : 0);
export const pctLabel = (value) => `${value >= 99.95 || value === 0 ? value.toFixed(0) : value.toFixed(1)}%`;
export const batchLabel = (batch) => (batch == null ? "unassigned" : String(batch));
export const DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
export const DAYS_LONG = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
export const hh = (hour) => `${String(hour).padStart(2, "0")}:00`;
export const plural = (count, word, many = `${word}s`) => `${count} ${count === 1 ? word : many}`;

/* ---------------- hooks ---------------- */
export function useDebounced(value, delay) {
  const [debounced, setDebounced] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setDebounced(value), delay);
    return () => clearTimeout(timer);
  }, [JSON.stringify(value), delay]);
  return debounced;
}

/**
 * Live server preview that follows the user's typing. Returns
 * `{ data, loading }`; stale requests are aborted.
 */
export function usePreview(type, payload, { delay = 220, enabled = true } = {}) {
  const key = JSON.stringify(payload);
  const debounced = useDebounced(key, delay);
  const [state, setState] = useState({ data: null, loading: false, key: null });
  useEffect(() => {
    if (!enabled) {
      setState({ data: null, loading: false, key: null });
      return undefined;
    }
    const controller = new AbortController();
    setState((previous) => ({ ...previous, loading: true }));
    preview(type, JSON.parse(debounced), controller.signal)
      .then((data) => setState({ data, loading: false, key: debounced }))
      .catch((error) => {
        if (error.name !== "AbortError") setState({ data: null, loading: false, key: debounced });
      });
    return () => controller.abort();
  }, [type, debounced, enabled]);
  return { data: state.data, loading: state.loading || key !== debounced, fresh: state.key === key };
}

/**
 * Saves `value` a moment after the user stops changing it, as long as it is
 * valid and differs from what the daemon has. Reports a live status:
 * idle | dirty | invalid | saving | saved | error.
 */
export function useAutosave({ value, saved, valid = true, save, delay = 650 }) {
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
    if (!valid) {
      setStatus({ kind: "invalid" });
      return undefined;
    }
    setStatus({ kind: "dirty" });
    const timer = setTimeout(async () => {
      setStatus({ kind: "saving" });
      try {
        await save(latest.current);
        setStatus({ kind: "saved", at: Date.now() });
        setTimeout(() => setStatus((previous) => (previous.kind === "saved" ? { kind: "idle" } : previous)), 1800);
      } catch (error) {
        setStatus({ kind: "error", error: error.message });
      }
    }, delay);
    return () => clearTimeout(timer);
  }, [valueKey, savedKey, valid]);
  return status;
}

/** A local draft seeded from server data that re-syncs while untouched. */
export function useDraft(serverValue) {
  const serverKey = JSON.stringify(serverValue);
  const [draft, setDraft] = useState(serverValue);
  const touched = useRef(false);
  const lastServer = useRef(serverKey);
  useEffect(() => {
    if (serverKey !== lastServer.current) {
      lastServer.current = serverKey;
      if (!touched.current || JSON.stringify(draft) === serverKey) {
        setDraft(serverValue);
        touched.current = false;
      }
    }
  }, [serverKey]);
  const update = useCallback((next) => {
    touched.current = true;
    setDraft(next);
  }, []);
  const reset = useCallback(() => {
    touched.current = false;
    setDraft(JSON.parse(lastServer.current));
  }, []);
  // Once saved, the server value catches up; treat the draft as clean again.
  if (touched.current && JSON.stringify(draft) === serverKey) touched.current = false;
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
      const target = event.target;
      if (target.closest?.("input, textarea, select, [contenteditable]")) return;
      if (event.metaKey || event.ctrlKey || event.altKey) return;
      if (event.key === key) {
        event.preventDefault();
        handler(event);
      }
    };
    addEventListener("keydown", listener);
    return () => removeEventListener("keydown", listener);
  }, deps);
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
  logout: "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4m7 14 5-5-5-5m5 5H9",
  link: "M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7",
  file: "M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7zM14 2v4a2 2 0 0 0 2 2h4",
  clock: "M12 6v6l4 2M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z",
  zap: "M4 14a1 1 0 0 1-.8-1.6l9.9-10.2a.5.5 0 0 1 .9.5l-1.9 6a1 1 0 0 0 .9 1.3h7a1 1 0 0 1 .8 1.6l-9.9 10.2a.5.5 0 0 1-.9-.5l1.9-6a1 1 0 0 0-.9-1.3z",
  turtle: "m12 10 2 4v3a1 1 0 0 0 1 1h2a1 1 0 0 0 1-1v-3a8 8 0 1 0-16 0v3a1 1 0 0 0 1 1h2a1 1 0 0 0 1-1v-3l2-4h4ZM4.8 7.6 3.1 6a2 2 0 0 1 2.8-2.8l1.6 1.7M18 14h2a2 2 0 0 0 2-2V9",
  calendar: "M8 2v4M16 2v4M3 10h18M5 4h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z",
  infinity: "M12 12c-2-2.7-4-4-6-4a4 4 0 0 0 0 8c2 0 4-1.3 6-4Zm0 0c2 2.7 4 4 6 4a4 4 0 0 0 0-8c-2 0-4 1.3-6 4Z",
  more: "M12 13a1 1 0 1 0 0-2 1 1 0 0 0 0 2zM19 13a1 1 0 1 0 0-2 1 1 0 0 0 0 2zM5 13a1 1 0 1 0 0-2 1 1 0 0 0 0 2z",
  alert: "M12 8v4m0 4h.01M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z",
  ok: "M22 11.1V12a10 10 0 1 1-5.9-9.1M22 4 12 14l-3-3",
  send: "M14.5 21.7a.5.5 0 0 0 .9 0L22 2.7a.5.5 0 0 0-.6-.6L2.3 8.6a.5.5 0 0 0 0 .9l7.9 3.2a2 2 0 0 1 1.1 1.1zM21.9 2.1 11 13",
  layers: "m12.8 2.2 8.6 3.9a1 1 0 0 1 0 1.8l-8.6 3.9a2 2 0 0 1-1.6 0L2.6 7.9a1 1 0 0 1 0-1.8l8.6-3.9a2 2 0 0 1 1.6 0zM2 12l9.2 4.2a2 2 0 0 0 1.6 0L22 12M2 17l9.2 4.2a2 2 0 0 0 1.6 0L22 17",
  external: "M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6",
  pipette: "m2 22 1-1h3l9-9M3 21v-3l9-9m3-3 3.4-3.4a2.1 2.1 0 1 1 3 3L18 9l.4.4a2.1 2.1 0 1 1-3 3l-3.8-3.8a2.1 2.1 0 1 1 3-3l.4.4z",
  brush: "m9.1 11.1 7.7-7.7a2.1 2.1 0 1 1 3 3l-7.7 7.7M5.6 13.6c-1.7 0-3 1.3-3 3 0 1.3-2.4 1.5-2 2 1.1 1.5 3 2 4.5 2 2.2 0 4-1.8 4-4 0-1.7-1.3-3-3-3",
  wifi: "M12 20h.01M2 8.8a15 15 0 0 1 20 0M5 12.9a10 10 0 0 1 14 0M8.5 16.4a5 5 0 0 1 7 0",
  wifioff: "M12 20h.01M8.5 16.4a5 5 0 0 1 7 0M2 8.8a15 15 0 0 1 4.2-2.8M19 12.9a10 10 0 0 0-2.4-1.7M2 2l20 20",
  key: "m15.5 7.5 2.3 2.3a1 1 0 0 0 1.4 0l2.1-2.1a1 1 0 0 0 0-1.4L19 4M21 2l-9.6 9.6M7.5 21a5.5 5.5 0 1 0 0-11 5.5 5.5 0 0 0 0 11z",
  globe: "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20zM2 12h20M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z",
  sparkles: "M9.9 15.5A2 2 0 0 0 8.5 14l-6.1-1.6a.5.5 0 0 1 0-1L8.5 10A2 2 0 0 0 9.9 8.5l1.6-6.1a.5.5 0 0 1 1 0L14 8.5a2 2 0 0 0 1.5 1.5l6.1 1.6a.5.5 0 0 1 0 1L15.5 14a2 2 0 0 0-1.5 1.5l-1.6 6.1a.5.5 0 0 1-1 0z",
  eraser: "m7 21-4.3-4.3a1 1 0 0 1 0-1.4l10-10a1 1 0 0 1 1.4 0l5.6 5.6a1 1 0 0 1 0 1.4L11 21M22 21H7M5 11l9 9",
};

export function Icon({ name, size = 14, stroke = 2, class: className = "" }) {
  return html`<svg class=${className} width=${size} height=${size} viewBox="0 0 24 24" fill="none" stroke="currentColor"
    stroke-width=${stroke} stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d=${ICONS[name] || ""} /></svg>`;
}
