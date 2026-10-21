// Small UI kit shared by the dialog and settings page. Mirrors the web UI's
// components (src/web/ui/components.js) so both look and behave alike.
import { h } from "../vendor/preact.js";
import { useEffect, useRef, useState } from "../vendor/hooks.js";
import htm from "../vendor/htm.js";
import { ApiError, pair, requestHostAccess } from "../lib/common.js";

export const html = htm.bind(h);

/* lucide geometry, same set as the web UI */
const ICONS = {
  download: "M12 15V3m0 12-4-4m4 4 4-4M2 17l.6 2.4A2 2 0 0 0 4.5 21h15a2 2 0 0 0 1.9-1.6L22 17",
  folder: "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.7-.9l-.8-1.2A2 2 0 0 0 7.9 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z",
  magnet: "m6 15-4-4 6.8-6.8a5.7 5.7 0 0 1 8 8L10 19l-4-4 6.8-6.8a.1.1 0 0 0-.1-.1L6 15Zm-1.3-2.7 4 4M15 6.3l4 4",
  x: "M18 6 6 18M6 6l12 12",
  plus: "M5 12h14M12 5v14",
  minus: "M5 12h14",
  chevron: "m6 9 6 6 6-6",
  check: "M20 6 9 17l-5-5",
  trash: "M3 6h18M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2",
  undo: "M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11",
  link: "M10 13a5 5 0 0 0 7.5.5l3-3a5 5 0 0 0-7-7l-1.7 1.7M14 11a5 5 0 0 0-7.5-.5l-3 3a5 5 0 0 0 7 7l1.7-1.7",
  file: "M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7zM14 2v4a2 2 0 0 0 2 2h4",
  alert: "M12 8v4m0 4h.01M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20z",
  layers: "m12.8 2.2 8.6 3.9a1 1 0 0 1 0 1.8l-8.6 3.9a2 2 0 0 1-1.6 0L2.6 7.9a1 1 0 0 1 0-1.8l8.6-3.9a2 2 0 0 1 1.6 0zM2 12l9.2 4.2a2 2 0 0 0 1.6 0L22 12M2 17l9.2 4.2a2 2 0 0 0 1.6 0L22 17",
  external: "M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6",
  key: "m15.5 7.5 2.3 2.3a1 1 0 0 0 1.4 0l2.1-2.1a1 1 0 0 0 0-1.4L19 4M21 2l-9.6 9.6M7.5 21a5.5 5.5 0 1 0 0-11 5.5 5.5 0 0 0 0 11z",
  shield: "M20 13c0 5-3.5 7.5-7.7 9a1 1 0 0 1-.7 0C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.2-2.7a1.2 1.2 0 0 1 1.6 0C14.5 3.8 17 5 19 5a1 1 0 0 1 1 1z",
  wifioff: "M12 20h.01M8.5 16.4a5 5 0 0 1 7 0M2 8.8a15 15 0 0 1 4.2-2.8M19 12.9a10 10 0 0 0-2.4-1.7M2 2l20 20",
  settings: "M12.2 2h-.4a2 2 0 0 0-2 2v.2a2 2 0 0 1-1 1.7l-.4.3a2 2 0 0 1-2 0l-.2-.1a2 2 0 0 0-2.7.7l-.2.4a2 2 0 0 0 .7 2.7l.2.1a2 2 0 0 1 1 1.7v.6a2 2 0 0 1-1 1.7l-.2.1a2 2 0 0 0-.7 2.7l.2.4a2 2 0 0 0 2.7.7l.2-.1a2 2 0 0 1 2 0l.4.3a2 2 0 0 1 1 1.7v.2a2 2 0 0 0 2 2h.4a2 2 0 0 0 2-2v-.2a2 2 0 0 1 1-1.7l.4-.3a2 2 0 0 1 2 0l.2.1a2 2 0 0 0 2.7-.7l.2-.4a2 2 0 0 0-.7-2.7l-.2-.1a2 2 0 0 1-1-1.7v-.6a2 2 0 0 1 1-1.7l.2-.1a2 2 0 0 0 .7-2.7l-.2-.4a2 2 0 0 0-2.7-.7l-.2.1a2 2 0 0 1-2 0l-.4-.3a2 2 0 0 1-1-1.7V4a2 2 0 0 0-2-2zM12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z",
  pencil: "M21.2 6.8a1 1 0 0 0-4-4L3.8 16.2a2 2 0 0 0-.5.8l-1.3 4.4a.5.5 0 0 0 .6.6l4.4-1.3a2 2 0 0 0 .8-.5zM15 5l4 4",
  sparkles: "M9.9 15.5A2 2 0 0 0 8.5 14l-6.1-1.6a.5.5 0 0 1 0-1L8.5 10A2 2 0 0 0 9.9 8.5l1.6-6.1a.5.5 0 0 1 1 0L14 8.5a2 2 0 0 0 1.5 1.5l6.1 1.6a.5.5 0 0 1 0 1L15.5 14a2 2 0 0 0-1.5 1.5l-1.6 6.1a.5.5 0 0 1-1 0z",
  route: "M6 19a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM18 9a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM6 15V9a4 4 0 0 1 4-4h6M18 9v6a4 4 0 0 1-4 4H8",
  history: "M3 12a9 9 0 1 0 3-6.7L3 8m0-5v5h5m4-1v5l4 2",
};

export function Icon({ name, size = 14, stroke = 2, class: className = "" }) {
  return html`<svg class=${className} width=${size} height=${size} viewBox="0 0 24 24" fill="none" stroke="currentColor"
    stroke-width=${stroke} stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d=${ICONS[name] || ""} /></svg>`;
}

export const Spinner = ({ lg }) => html`<span class=${`spinner ${lg ? "lg" : ""}`} aria-hidden="true"></span>`;

export const LiveDot = ({ tone = "", pulse = false }) =>
  html`<span class=${`live-dot ${tone} ${pulse ? "pulse" : ""}`} aria-hidden="true"></span>`;

export const Kbd = ({ children }) => html`<kbd class="kbd">${children}</kbd>`;

/** Brand lockup, same mark as the web UI's top bar. */
export const Brand = ({ children }) => html`<div class="brand"><span class="brand-mark" aria-hidden="true">A</span><span>AriaTUI</span>${children}</div>`;

/** A value that follows `value` after it stops changing for `delay` ms. */
export function useDebounced(value, delay) {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const timer = setTimeout(() => setSettled(value), delay);
    return () => clearTimeout(timer);
  }, [value, delay]);
  return settled;
}

export const STATUS_TEXT = {
  ok: "Connected",
  auth: "Not signed in",
  access: "Needs permission",
  unreachable: "Unreachable",
  checking: "Checking…",
};

export const STATUS_TONE = { ok: "ok", auth: "warn", access: "warn", unreachable: "bad", checking: "" };

/**
 * Fixes whatever stands between the extension and a remote: host permission,
 * pairing, or a stopped daemon. Calls `onResolved` once the remote answers.
 */
export function Connect({ remote, kind, message, onResolved, compact = false }) {
  const [pin, setPin] = useState(null);
  const [now, setNow] = useState(Date.now());
  const [error, setError] = useState(null);
  const controller = useRef(null);

  useEffect(() => () => controller.current?.abort(), []);
  useEffect(() => {
    controller.current?.abort();
    controller.current = null;
    setPin(null);
    setError(null);
  }, [remote.id, kind]);
  useEffect(() => {
    if (!pin) return undefined;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [pin]);

  const startPairing = async () => {
    controller.current?.abort();
    const abort = new AbortController();
    controller.current = abort;
    setError(null);
    try {
      await pair(remote, { onPin: setPin, signal: abort.signal });
      setPin(null);
      onResolved();
    } catch (failure) {
      if (abort.signal.aborted) return;
      setPin(null);
      setError(failure instanceof ApiError ? failure.message : String(failure?.message || failure));
    }
  };

  const grant = async () => {
    try {
      if (await requestHostAccess(remote)) onResolved();
    } catch (failure) {
      setError(String(failure?.message || failure));
    }
  };

  const openWebUi = () => browser.tabs.create({ url: `${remote.base_url}/login` });

  if (pin) {
    const left = Math.max(0, Math.round((pin.expiresAt - now) / 1000));
    return html`<div class=${`connect ${compact ? "compact" : ""}`}>
      <div class="connect-title"><${Icon} name="key" /> Pair this browser with ${remote.label}</div>
      <div class="pin" aria-label=${`Pairing PIN ${pin.pin}`}>${[...pin.pin].map((digit) => html`<span>${digit}</span>`)}</div>
      <p class="muted center">Enter the PIN in the terminal UI's <strong>Web UI</strong> tab, or run<br /><code>ariatui web pairing approve ${pin.pin}</code></p>
      <div class="pairing-live"><${LiveDot} tone="warn" pulse /> Waiting for approval <span class="muted tabular">· ${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}</span></div>
      <div class="row center"><button type="button" class="btn btn-ghost btn-sm" onClick=${() => { controller.current?.abort(); setPin(null); }}>Cancel</button></div>
    </div>`;
  }

  const content = {
    access: {
      icon: "shield",
      title: "Allow access",
      body: html`Firefox needs your permission before the extension can talk to <span class="mono">${new URL(remote.base_url).host}</span>.`,
      primary: html`<button type="button" class="btn btn-primary btn-sm" onClick=${grant}><${Icon} name="shield" /> Allow access</button>`,
    },
    auth: {
      icon: "key",
      title: `Sign in to ${remote.label}`,
      body: "Pair the extension once with a PIN, or sign into the web UI in this browser and the extension will use that session.",
      primary: html`<button type="button" class="btn btn-primary btn-sm" onClick=${startPairing}><${Icon} name="key" /> Pair with PIN</button>
        <button type="button" class="btn btn-outline btn-sm" onClick=${openWebUi}><${Icon} name="external" /> Open web UI</button>`,
    },
    unreachable: {
      icon: "wifioff",
      title: `Can't reach ${remote.label}`,
      body: html`Nothing answered at <span class="mono">${remote.base_url}</span>. Check that AriaTUI is running and its web UI is enabled.`,
      primary: html`<button type="button" class="btn btn-secondary btn-sm" onClick=${onResolved}>Retry</button>`,
    },
    server: {
      icon: "alert",
      title: `${remote.label} returned an error`,
      body: message,
      primary: html`<button type="button" class="btn btn-secondary btn-sm" onClick=${onResolved}>Retry</button>`,
    },
  }[kind] || null;
  if (!content) return null;

  return html`<div class=${`connect ${compact ? "compact" : ""} ${kind}`}>
    <div class="connect-title"><${Icon} name=${content.icon} /> ${content.title}</div>
    <p class="muted">${content.body}</p>
    ${error && html`<p class="error-text">${error}</p>`}
    <div class="row wrap">${content.primary}</div>
  </div>`;
}
