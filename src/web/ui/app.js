// App shell: top bar, live throughput, speed quick-control, routing.
import { render } from "preact";
import { useEffect, useState } from "preact/hooks";
import {
  html, Icon, act, appState, connection, samples, route, navigate, useStore, startStream, toast, toastError,
  formatSpeed, formatCap, parseLimit, formatLimit, useAction, DAYS, useHotkey,
} from "./lib.js";
import { Button, Popover, MenuItem, Sparkline, Toaster, LiveDot, Spinner, SpeedInput, Kbd } from "./components.js";
import { DownloadsPage } from "./downloads.js";
import { ActivityPage } from "./activity.js";
import { SpeedPage } from "./speed.js";
import { FoldersPage, TorrentsPage, AlertsPage, AccessPage } from "./settings.js";

const PAGES = [
  { path: "/current", label: "Downloads", icon: "download", key: "1", page: DownloadsPage },
  { path: "/history", label: "Activity", icon: "history", key: "2", page: ActivityPage },
  { path: "/scheduler", label: "Speed", icon: "gauge", key: "3", page: SpeedPage },
  { path: "/routing", label: "Folders", icon: "folder", key: "4", page: FoldersPage },
  { path: "/torrents", label: "Torrents", icon: "magnet", key: "5", page: TorrentsPage },
  { path: "/webhooks", label: "Alerts", icon: "bell", key: "6", page: AlertsPage },
  { path: "/web-ui", label: "Access", icon: "shield", key: "7", page: AccessPage },
];

function Throughput() {
  const state = useStore(appState);
  const { global } = useStore(samples);
  const down = global.map((sample) => sample.down);
  return html`<div class="throughput" aria-label="Live throughput">
    <span class="stat" data-tip="Download speed" data-tip-pos="bottom"><${Icon} name="down" size=${12} />${formatSpeed(state.global.download_speed_bps)}</span>
    <${Sparkline} values=${down} width=${72} height=${18} />
    <span class="stat up" data-tip="Upload speed" data-tip-pos="bottom"><${Icon} name="up" size=${12} />${formatSpeed(state.global.upload_speed_bps)}</span>
  </div>`;
}

const SLOW = 256 * 1024;

/** Header control: current cap at a glance, switch modes in one click. */
function SpeedControl() {
  const state = useStore(appState);
  const scheduler = state.scheduler;
  const [busy, run] = useAction();
  const [manual, setManual] = useState(formatLimit(scheduler.manual_limit_bps));
  const manualParsed = parseLimit(manual);
  const isScheduled = scheduler.mode === "scheduled";
  const isUnlimited = !isScheduled && scheduler.manual_limit_bps == null;
  const isSlow = !isScheduled && scheduler.manual_limit_bps === SLOW;
  const isManual = !isScheduled && !isUnlimited && !isSlow;
  const modeLabel = isScheduled ? "Schedule" : isUnlimited ? "Unlimited" : isSlow ? "Slow" : "Manual";
  const mode = (next) => run(next, () => act("set_mode", { mode: next }));
  const manualLimit = (value, key) => run(key, () => act("set_manual", { value, activate: true }));
  const nextChange = scheduler.next_change_at_local === "none" ? "no changes ahead" : `changes ${scheduler.next_change_at_local}`;

  return html`<${Popover} align="right" class="speed-pop" onOpenChange=${undefined} trigger=${({ toggle, open }) => html`
    <button type="button" class=${`btn btn-outline ${open ? "on" : ""}`} onClick=${() => { setManual(formatLimit(scheduler.manual_limit_bps)); toggle(); }}
      aria-label="Download speed mode">
      <${Icon} name=${isScheduled ? "calendar" : isUnlimited ? "zap" : isSlow ? "turtle" : "gauge"} size=${13} />
      ${isUnlimited ? html`<span>Unlimited</span>` : html`<span class="muted mode-label">${modeLabel}</span>
        <span class="tabular">${formatCap(scheduler.effective_limit_bps)}</span>`}
      ${busy ? html`<${Spinner} />` : html`<${Icon} name="chevron" size=${12} />`}
    </button>`}>
    ${({ close }) => html`<div style="width:300px">
      <div class="menu-label">Download speed · ${formatCap(scheduler.effective_limit_bps)} now</div>
      <${MenuItem} icon="calendar" on=${isScheduled} desc=${`${DAYS[scheduler.current_weekday]} ${String(scheduler.current_hour).padStart(2, "0")}:00 → ${nextChange}`}
        onClick=${() => mode("scheduled").then(close)}>Follow schedule</${MenuItem}>
      <${MenuItem} icon="zap" on=${isUnlimited} desc="Schedule stays saved" onClick=${() => manualLimit("unlimited", "unlimited").then(close)}>Unlimited for now</${MenuItem}>
      <${MenuItem} icon="turtle" on=${isSlow} desc="Free up bandwidth quickly" onClick=${() => manualLimit("256K", "slow").then(close)}>Slow · 256 KiB/s</${MenuItem}>
      <div class="menu-sep"></div>
      <div class="menu-label row">Manual limit ${isManual && html`<${Icon} name="check" size=${12} />`}</div>
      <div class="row" style="padding:0 6px 6px">
        <div class="grow"><${SpeedInput} size="sm" value=${manual} onInput=${setManual} onEnter=${() => manualLimit(manual, "manual").then(close)} /></div>
        <${Button} size="sm" variant="primary" disabled=${!manualParsed.ok} loading=${busy === "manual"}
          onClick=${() => manualLimit(manual, "manual").then(close)}>Apply</${Button}>
      </div>
      <div class="menu-sep"></div>
      <${MenuItem} icon="calendar" onClick=${() => { close(); navigate("/scheduler"); }}>Edit weekly schedule</${MenuItem}>
    </div>`}
  </${Popover}>`;
}

function ConnectionDot() {
  const conn = useStore(connection);
  const state = useStore(appState);
  const aria = state.aria2_status.lifecycle;
  const live = conn.status === "live";
  const tone = !live ? "bad" : aria === "ready" ? "ok" : "warn";
  const text = !live
    ? conn.status === "offline" ? "Offline — showing last known state" : "Reconnecting…"
    : aria === "ready" ? "Live · aria2 ready" : `Live · aria2 ${aria}`;
  return html`<span class="row" data-tip=${text} data-tip-pos="left" aria-label=${text} style="padding:0 4px">
    <${LiveDot} tone=${tone} pulse=${live && aria === "ready"} />
    ${!live && html`<span class="muted" style="font-size:12px">${conn.status === "offline" ? "Offline" : "Reconnecting"}</span>`}
  </span>`;
}

async function logout() {
  try {
    await fetch("/logout", { method: "POST", credentials: "same-origin" });
  } finally {
    location.replace("/login");
  }
}

function Nav({ path }) {
  const state = useStore(appState);
  const counts = {
    "/current": state.current_downloads.length,
    "/web-ui": state.web_ui.pending_pair_pins.length,
  };
  return html`<nav class="nav" aria-label="Main">
    ${PAGES.map((page) => html`<a href=${page.path} class=${path === page.path ? "active" : ""} aria-current=${path === page.path ? "page" : undefined}
      onClick=${(event) => { if (event.metaKey || event.ctrlKey || event.button) return; event.preventDefault(); navigate(page.path); }}>
      <${Icon} name=${page.icon} size=${14} /><span class="label">${page.label}</span>
      ${counts[page.path] ? html`<span class=${`count ${page.path === "/web-ui" ? "alert" : ""}`}>${counts[page.path]}</span>` : null}
    </a>`)}
  </nav>`;
}

function useLiveTitle(page) {
  const state = useStore(appState);
  useEffect(() => {
    const speed = state?.global.download_speed_bps;
    document.title = speed ? `↓ ${formatSpeed(speed)} · ${page.label} · AriaTUI` : `${page.label} · AriaTUI`;
  }, [state?.global.download_speed_bps, page.label]);
}

function App() {
  const state = useStore(appState);
  const conn = useStore(connection);
  const path = useStore(route);
  const page = PAGES.find((entry) => entry.path === path) || PAGES[0];
  useLiveTitle(page);
  for (const entry of PAGES) useHotkey(entry.key, () => navigate(entry.path), []);
  useEffect(() => {
    if (!PAGES.some((entry) => entry.path === path)) {
      history.replaceState({}, "", "/current");
      route.set("/current");
    }
  }, [path]);

  if (!state) {
    return html`<div class="boot">${conn.status === "connecting" ? html`<${Spinner} large />` : html`<${Icon} name="wifioff" size=${20} />`}
      <span>${conn.status === "connecting" ? "Connecting to AriaTUI…" : "Waiting for the daemon…"}</span></div>`;
  }
  const Page = page.page;
  return html`
    <header class="topbar">
      <a class="brand" href="/current" onClick=${(event) => { event.preventDefault(); navigate("/current"); }}><span class="brand-mark">A</span><span>AriaTUI</span></a>
      <${Nav} path=${page.path} />
      <div class="topbar-right">
        <${Throughput} />
        <${SpeedControl} />
        <${ConnectionDot} />
        <${Button} variant="ghost" size="sm" icon="logout" aria-label="Log out" data-tip="Log out" data-tip-pos="left" onClick=${logout} />
      </div>
    </header>
    <main class="page"><${Page} key=${page.path} /></main>
    <${Toaster} />`;
}

startStream();
render(html`<${App} />`, document.getElementById("app"));

// Surface unexpected failures instead of failing silently.
addEventListener("unhandledrejection", (event) => toastError(event.reason));

