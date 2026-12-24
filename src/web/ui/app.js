// App shell: top bar, live throughput, speed quick-control, routing.
import { render } from "preact";
import { useEffect, useState } from "preact/hooks";
import {
  html, Icon, appState, connection, samples, route, navigate, useStore, startStream, toastError, updateSettings,
  formatSpeed, formatCap, parseLimit, formatLimit, useAction, DAYS, hh, useHotkey, totalDown, totalUp,
} from "./lib.js";
import { Button, Popover, MenuItem, Sparkline, Toaster, LiveDot, Spinner, SpeedInput } from "./components.js";
import { DownloadsPage } from "./downloads.js";
import { ActivityPage } from "./activity.js";
import { SpeedPage } from "./speed.js";
import { TorrentsPage, isDownloading } from "./torrents.js";
import { StarlinkPage } from "./starlink.js";
import { AddDialog, DropZone } from "./add.js";
import { FoldersPage, AlertsPage, AccessPage, PairDialog } from "./settings.js";

const PAGES = [
  { path: "/current", label: "Downloads", icon: "download", key: "1", page: DownloadsPage },
  { path: "/torrents", label: "Torrents", icon: "magnet", key: "2", page: TorrentsPage },
  { path: "/history", label: "Activity", icon: "history", key: "3", page: ActivityPage },
  { path: "/scheduler", label: "Speed", icon: "gauge", key: "4", page: SpeedPage },
  { path: "/routing", label: "Folders", icon: "folder", key: "5", page: FoldersPage },
  { path: "/webhooks", label: "Alerts", icon: "bell", key: "6", page: AlertsPage },
  { path: "/web-ui", label: "Access", icon: "shield", key: "7", page: AccessPage },
  { path: "/starlink", label: "Starlink", icon: "dish", key: "8", page: StarlinkPage, shown: (state) => state.starlink.present },
];

function Throughput() {
  const state = useStore(appState);
  const { global } = useStore(samples);
  return html`<div class="throughput" aria-label="Live throughput">
    <span class="stat" data-tip="Download speed" data-tip-pos="bottom"><${Icon} name="down" size=${12} />${formatSpeed(totalDown(state))}</span>
    <${Sparkline} values=${global.map((sample) => sample.down)} width=${72} height=${18} />
    <span class="stat up" data-tip="Upload speed" data-tip-pos="bottom"><${Icon} name="up" size=${12} />${formatSpeed(totalUp(state))}</span>
  </div>`;
}

const SLOW = 256 * 1024;

/** Header control: current cap at a glance, switch modes in one click. */
function SpeedControl() {
  const { scheduler } = useStore(appState);
  const [busy, run] = useAction();
  const [manual, setManual] = useState("");
  const manualParsed = parseLimit(manual);
  const isScheduled = scheduler.mode === "scheduled";
  const isUnlimited = !isScheduled && scheduler.manual_limit_bps == null;
  const isSlow = !isScheduled && scheduler.manual_limit_bps === SLOW;
  const isManual = !isScheduled && !isUnlimited && !isSlow;
  const modeLabel = isScheduled ? "Schedule" : isSlow ? "Slow" : "Manual";
  const follow = () => run("scheduled", () => updateSettings({ mode: "scheduled" }));
  const limit = (bps, key) => run(key, () => updateSettings({ manual_limit: bps, mode: "manual" }));
  const nextChange = scheduler.next_change_at_local === "none" ? "no changes ahead" : `changes ${scheduler.next_change_at_local}`;

  return html`<${Popover} align="right" class="speed-pop" trigger=${({ toggle, open }) => html`
    <button type="button" class=${`btn btn-outline ${open ? "on" : ""}`} onClick=${() => { setManual(formatLimit(scheduler.manual_limit_bps)); toggle(); }}
      aria-label="Download speed mode">
      <${Icon} name=${isScheduled ? "calendar" : isUnlimited ? "zap" : isSlow ? "turtle" : "gauge"} size=${13} />
      ${isUnlimited ? html`<span>Unlimited</span>` : html`<span class="muted mode-label">${modeLabel}</span>
        <span class="tabular">${formatCap(scheduler.effective_limit_bps)}</span>`}
      ${busy ? html`<${Spinner} />` : html`<${Icon} name="chevron" size=${12} />`}
    </button>`}>
    ${({ close }) => html`<div style="width:300px">
      <div class="menu-label">Download speed · ${formatCap(scheduler.effective_limit_bps)} now</div>
      <${MenuItem} icon="calendar" on=${isScheduled} desc=${`${DAYS[scheduler.current_weekday]} ${hh(scheduler.current_hour)} → ${nextChange}`}
        onClick=${() => follow().then(close)}>Follow schedule</${MenuItem}>
      <${MenuItem} icon="zap" on=${isUnlimited} desc="Schedule stays saved" onClick=${() => limit(null, "unlimited").then(close)}>Unlimited for now</${MenuItem}>
      <${MenuItem} icon="turtle" on=${isSlow} desc="Free up bandwidth quickly" onClick=${() => limit(SLOW, "slow").then(close)}>Slow · 256 KiB/s</${MenuItem}>
      <div class="menu-sep"></div>
      <div class="menu-label row">Manual limit ${isManual && html`<${Icon} name="check" size=${12} />`}</div>
      <div class="row" style="padding:0 6px 6px">
        <div class="grow"><${SpeedInput} size="sm" value=${manual} onInput=${setManual} onEnter=${(parsed) => limit(parsed.bps, "manual").then(close)} /></div>
        <${Button} size="sm" variant="primary" disabled=${!manualParsed.ok} loading=${busy === "manual"}
          onClick=${() => limit(manualParsed.bps, "manual").then(close)}>Apply</${Button}>
      </div>
      <div class="menu-sep"></div>
      <${MenuItem} icon="calendar" onClick=${() => { close(); navigate("/scheduler"); }}>Edit weekly schedule</${MenuItem}>
    </div>`}
  </${Popover}>`;
}

function ConnectionDot() {
  const conn = useStore(connection);
  const lifecycle = useStore(appState).aria2.lifecycle;
  const live = conn.status === "live";
  const ready = lifecycle === "ready";
  const text = !live
    ? conn.status === "offline" ? "Offline — showing last known state" : "Reconnecting…"
    : ready ? "Live · aria2 ready" : `Live · aria2 ${lifecycle}`;
  return html`<span class="row" data-tip=${text} data-tip-pos="left" aria-label=${text} style="padding:0 4px">
    <${LiveDot} tone=${!live ? "bad" : ready ? "ok" : "warn"} pulse=${live && ready} />
    ${!live && html`<span class="muted" style="font-size:12px">${conn.status === "offline" ? "Offline" : "Reconnecting"}</span>`}
  </span>`;
}

function Nav({ path }) {
  const state = useStore(appState);
  const downloads = state.current_downloads.length;
  const torrents = state.qbt_torrents.filter(isDownloading).length;
  return html`<nav class="nav" aria-label="Main">
    ${PAGES.filter((page) => page.path === path || !page.shown || page.shown(state)).map((page) => html`<a href=${page.path} class=${path === page.path ? "active" : ""} aria-current=${path === page.path ? "page" : undefined}
      onClick=${(event) => { if (event.metaKey || event.ctrlKey || event.button) return; event.preventDefault(); navigate(page.path); }}>
      <${Icon} name=${page.icon} size=${14} /><span class="label">${page.label}</span>
      ${page.path === "/current" && downloads > 0 && html`<span class="count">${downloads}</span>`}
      ${page.path === "/torrents" && torrents > 0 && html`<span class="count">${torrents}</span>`}
      ${page.path === "/starlink" && state.starlink.present && state.starlink.state !== "online" && html`<${LiveDot} tone=${["degraded", "booting", "searching"].includes(state.starlink.state) ? "warn" : "bad"} />`}
    </a>`)}
  </nav>`;
}

function useLiveTitle(label) {
  const state = useStore(appState);
  const speed = state && totalDown(state);
  useEffect(() => {
    document.title = speed ? `↓ ${formatSpeed(speed)} · ${label} · AriaTUI` : `${label} · AriaTUI`;
  }, [speed, label]);
}

/** Full-screen notice shown before the first state arrives, or when access is denied. */
function Boot({ conn }) {
  if (conn.status === "forbidden") {
    return html`<div class="boot"><${Icon} name="shield" size=${20} />
      <strong style="color:var(--foreground)">This device isn't allowed</strong>
      <span style="max-width:440px;text-align:center">${conn.message}</span>
      <span class="subtle" style="max-width:440px;text-align:center;font-size:12px">Connect over Tailscale, or add this device's network
        under Access → Trusted networks from a machine that's already allowed.</span></div>`;
  }
  const connecting = conn.status === "connecting";
  return html`<div class="boot">${connecting ? html`<${Spinner} large />` : html`<${Icon} name="wifioff" size=${20} />`}
    <span>${connecting ? "Connecting to AriaTUI…" : "Waiting for the daemon…"}</span></div>`;
}

function App() {
  const state = useStore(appState);
  const conn = useStore(connection);
  const path = useStore(route);
  const page = PAGES.find((entry) => entry.path === path) || PAGES[0];
  const [pairing, setPairing] = useState(false);
  useLiveTitle(page.label);
  for (const entry of PAGES) useHotkey(entry.key, () => navigate(entry.path), []);
  useEffect(() => {
    if (page.path !== path) {
      history.replaceState({}, "", page.path);
      route.set(page.path);
    }
  }, [path]);

  if (!state || conn.status === "forbidden") return html`<${Boot} conn=${conn} />`;
  const Page = page.page;
  return html`
    <header class="topbar">
      <a class="brand" href="/current" onClick=${(event) => { event.preventDefault(); navigate("/current"); }}><span class="brand-mark">A</span><span>AriaTUI</span>
        ${state.web_ui.host_name && html`<span class="muted" style="font-weight:400">${state.web_ui.host_name}</span>`}</a>
      <${Nav} path=${page.path} />
      <div class="topbar-right">
        <${Throughput} />
        <${SpeedControl} />
        <${Button} variant="ghost" icon="phone" aria-label="Pair a phone" data-tip="Pair a phone" data-tip-pos="left" onClick=${() => setPairing(true)} />
        <${ConnectionDot} />
      </div>
    </header>
    <main class="page"><${Page} key=${page.path} /></main>
    <${PairDialog} open=${pairing} onClose=${() => setPairing(false)} />
    <${AddDialog} />
    <${DropZone} />
    <${Toaster} />`;
}

startStream();
render(html`<${App} />`, document.getElementById("app"));

// Surface unexpected failures instead of failing silently.
addEventListener("unhandledrejection", (event) => toastError(event.reason));
