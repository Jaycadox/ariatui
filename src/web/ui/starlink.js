// Starlink: the dish and router, live from the local network.
import { useEffect, useMemo, useRef, useState } from "preact/hooks";
import {
  html, Icon, appState, createStore, useStore, useLocal, useAction, request, updateSettings, toast, formatBytes, formatEta, plural,
} from "./lib.js";
import { Button, Badge, Card, CardHead, Dialog, Empty, Field, LiveDot, SearchBox, Segmented, Spinner, StatusLine, Switch } from "./components.js";

const DOWN = "#199e70";
const UP = "#3987e5";
const WINDOWS = ["15m", "3h", "24h", "7d", "30d"].map((value) => ({ value, label: value }));

/** Bits per second, the way connections are sold. */
export function formatBits(bps) {
  if (bps == null) return "—";
  if (bps >= 1e9) return `${(bps / 1e9).toFixed(2)} Gbps`;
  const mbps = bps / 1e6;
  if (mbps >= 0.1) return `${mbps >= 100 ? mbps.toFixed(0) : mbps.toFixed(1)} Mbps`;
  return `${Math.round(bps / 1e3)} kbps`;
}
const percent = (share, digits = 1) => (share == null ? "—" : `${(share * 100).toFixed(share === 0 || share === 1 ? 0 : digits)}%`);
const ms = (value) => (value == null ? "—" : `${Math.round(value)} ms`);
const TONES = { online: "ok", degraded: "warn", booting: "warn", searching: "warn", sleeping: "warn", stowed: "warn" };
export const starTone = (star) => TONES[star.state] || "bad";

/** Ask again and again while the page is open and visible. */
function usePoll(method, params, seconds, enabled = true) {
  const [result, setResult] = useState({ data: null, error: null, loading: true });
  const key = JSON.stringify(params ?? null);
  useEffect(() => {
    if (!enabled) return undefined;
    let stopped = false;
    let timer;
    setResult((now) => ({ ...now, loading: true }));
    const load = async () => {
      clearTimeout(timer);
      if (!document.hidden) {
        try {
          const payload = await request(method, params);
          if (!stopped) setResult({ data: payload.data, error: null, loading: false });
        } catch (error) {
          if (!stopped) setResult((now) => ({ ...now, error: error.message, loading: false }));
        }
      }
      if (!stopped) timer = setTimeout(load, seconds * 1000);
    };
    const wake = () => !document.hidden && load();
    document.addEventListener("visibilitychange", wake);
    load();
    return () => { stopped = true; clearTimeout(timer); document.removeEventListener("visibilitychange", wake); };
  }, [method, key, seconds, enabled]);
  return result;
}

/* ---------------- charts ---------------- */
// Where the pointer is, as a time, so that all charts point at the same moment.
const pointed = createStore(null);

function useWidth() {
  const ref = useRef();
  const [width, setWidth] = useState(0);
  useEffect(() => {
    const observer = new ResizeObserver(([entry]) => setWidth(Math.round(entry.contentRect.width)));
    observer.observe(ref.current);
    return () => observer.disconnect();
  }, []);
  return [ref, width];
}

/** A round number at or above `value`. */
function roundUp(value) {
  const power = 10 ** Math.floor(Math.log10(value));
  return [1, 2, 2.5, 5, 10].find((step) => step * power >= value * 0.999) * power;
}

function timeLabel(unix, span) {
  const at = new Date(unix * 1000);
  return span > 2 * 86400
    ? at.toLocaleDateString([], { day: "numeric", month: "short" })
    : at.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/** Lines over time. A `null` is a gap, never a zero. */
function Chart({ history, series, format, floor = 1, ceiling, height = 120, label }) {
  const [ref, width] = useWidth();
  const at = useStore(pointed);
  const count = series[0].values.length;
  const span = count * history.step;
  const left = 58;
  const inner = Math.max(1, width - left - 4);
  const bottom = height - 18;
  const known = series.flatMap((line) => line.values).filter((value) => value != null);
  const top = ceiling ?? roundUp(Math.max(floor, ...known));
  const x = (index) => left + (count > 1 ? (index / (count - 1)) * inner : inner);
  const y = (value) => 6 + (1 - Math.min(value, top) / top) * (bottom - 6);
  const paths = useMemo(() => series.map(({ values }) => {
    let line = "";
    let area = "";
    let start = null;
    values.forEach((value, index) => {
      if (value == null) return;
      const begins = values[index - 1] == null;
      const ends = values[index + 1] == null;
      if (begins) start = index;
      line += `${begins ? "M" : "L"}${x(index).toFixed(1)},${y(value).toFixed(1)}`;
      // A lone point would be invisible.
      if (begins && ends) line += "h1";
      area += begins ? `M${x(index).toFixed(1)},${bottom}L${x(index).toFixed(1)},${y(value).toFixed(1)}` : `L${x(index).toFixed(1)},${y(value).toFixed(1)}`;
      if (ends) area += `L${x(index).toFixed(1)},${bottom}Z`;
    });
    return { line, area };
  }), [history, width, top]);
  const index = at == null ? -1 : Math.round((at - history.start) / history.step);
  const shown = index >= 0 && index < count;
  const move = (event) => {
    const box = event.currentTarget.getBoundingClientRect();
    const place = Math.max(0, Math.min(1, (event.clientX - box.left - left) / inner));
    pointed.set(history.start + Math.round(place * (count - 1)) * history.step);
  };
  const ticks = [0, 0.5, 1].map((share) => share * top);
  const marks = [0, 1, 2, 3].map((step) => Math.round((step / 4) * (count - 1)));
  return html`<div class="chart" ref=${ref} style=${`height:${height}px`} tabindex="0" role="img" aria-label=${label}
    onPointerMove=${move} onPointerLeave=${() => pointed.set(null)}
    onKeyDown=${(event) => {
      const step = { ArrowLeft: -1, ArrowRight: 1 }[event.key];
      if (!step) return;
      event.preventDefault();
      const next = Math.max(0, Math.min(count - 1, (shown ? index : count) + step));
      pointed.set(history.start + next * history.step);
    }} onBlur=${() => pointed.set(null)}>
    ${width > 0 && html`<svg width=${width} height=${height}>
      ${ticks.map((tick) => html`<line x1=${left} x2=${width - 4} y1=${y(tick)} y2=${y(tick)} class="chart-grid" />
        <text x=${left - 8} y=${y(tick) + 3.5} text-anchor="end">${tick ? format(tick) : "0"}</text>`)}
      ${marks.map((mark) => html`<text x=${x(mark)} y=${height - 3} text-anchor=${mark ? "middle" : "start"}>${timeLabel(history.start + mark * history.step, span)}</text>`)}
      <text x=${width - 4} y=${height - 3} text-anchor="end">now</text>
      ${paths.map(({ area }, line) => series.length === 1 && html`<path d=${area} fill=${series[line].color} opacity=".12" />`)}
      ${paths.map(({ line }, place) => html`<path d=${line} fill="none" stroke=${series[place].color} stroke-width="1.75" stroke-linejoin="round" stroke-linecap="round" />`)}
      ${shown && html`<line x1=${x(index)} x2=${x(index)} y1="4" y2=${bottom} class="chart-cross" />
        ${series.map((line) => line.values[index] != null && html`<circle cx=${x(index)} cy=${y(line.values[index])} r="4" fill=${line.color} stroke="#000" stroke-width="2" />`)}`}
    </svg>`}
    ${shown && html`<div class="chart-tip" style=${x(index) > width / 2 ? `right:${width - x(index) + 12}px` : `left:${x(index) + 12}px`}>
      <small>${new Date((history.start + index * history.step) * 1000).toLocaleString([], span > 86400 ? { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" } : { hour: "2-digit", minute: "2-digit", second: span < 3600 ? "2-digit" : undefined })}</small>
      ${series.map((line) => html`<span><i style=${`background:${line.color}`}></i><b class="tabular">${line.values[index] == null ? "no data" : format(line.values[index])}</b>${series.length > 1 && html`<em>${line.name}</em>`}</span>`)}
    </div>`}
  </div>`;
}

function Charts({ star }) {
  const [window, setWindow] = useLocal("star.window", "15m");
  const { data: history, error, loading } = usePoll("starlink_history", { window }, window === "15m" ? 2 : 30);
  const totals = history?.totals;
  const stale = loading && history && history.window !== window;
  const empty = history && !history.download_bps.some((value) => value != null);
  return html`<${Card}>
    <div class="card-head"><div class="grow"><div class="card-title">Connection</div></div>
      <${Segmented} size="sm" label="Time range" value=${window} onChange=${setWindow} options=${WINDOWS} /></div>
    <div class="card-body col" style=${`gap:14px;transition:opacity .15s;opacity:${stale ? 0.5 : 1}`}>
      ${!history ? html`<div class="row muted" style="height:300px;justify-content:center">${error || html`<${Spinner} />Loading…`}</div>`
        : empty ? html`<${Empty} icon="history" title="Nothing recorded yet">AriaTUI writes down a point every minute from now on.</${Empty}>`
        : html`
        <div class="col" style="gap:4px"><div class="chart-head"><b>Speed</b><span class="legend"><span><i style=${`background:${DOWN}`}></i>Download</span><span><i style=${`background:${UP}`}></i>Upload</span></span>
            <span class="grow"></span><span class="muted tabular">${formatBytes(totals.downloaded)} down · ${formatBytes(totals.uploaded)} up</span></div>
          <${Chart} history=${history} height=${170} floor=${1e6} format=${formatBits} label="Download and upload speed over time"
            series=${[{ name: "download", color: DOWN, values: history.download_bps }, { name: "upload", color: UP, values: history.upload_bps }]} /></div>
        <div class="chart-pair">
          <div class="col" style="gap:4px"><div class="chart-head"><b>Ping</b><span class="muted">highest</span><span class="grow"></span><span class="muted tabular">${ms(totals.average_latency_ms)} on average</span></div>
            <${Chart} history=${history} floor=${50} format=${ms} label="Ping over time" series=${[{ color: "#9085e9", values: history.latency_ms }]} /></div>
          <div class="col" style="gap:4px"><div class="chart-head"><b>Lost pings</b><span class="grow"></span><span class="muted tabular">${percent(totals.success, 2)} got through</span></div>
            <${Chart} history=${history} floor=${0.05} format=${(value) => percent(value, value < 0.1 ? 1 : 0)} label="Lost pings over time" series=${[{ color: "#c98500", values: history.loss }]} /></div>
        </div>
        ${totals.energy_wh != null && html`<div class="col" style="gap:4px"><div class="chart-head"><b>Power</b><span class="grow"></span><span class="muted tabular">${totals.energy_wh >= 1000 ? `${(totals.energy_wh / 1000).toFixed(1)} kWh` : `${totals.energy_wh.toFixed(0)} Wh`} used</span></div>
          <${Chart} history=${history} height=${90} floor=${50} format=${(value) => `${Math.round(value)} W`} label="Power use over time" series=${[{ color: "#8f8f8f", values: history.power_watts }]} /></div>`}`}
      ${star.reachable === false && html`<${StatusLine} tone="warn" icon="alert">The dish isn't answering, so nothing new comes in</${StatusLine}>`}
    </div>
  </${Card}>`;
}

/* ---------------- sky ---------------- */
const RED = [240, 82, 82];
const BLUE = [57, 135, 229];

/** Which way to turn a dish that can't do it itself. */
export function aimAdvice(aim) {
  if (aim.off_by < 5) return "It points where it should.";
  if (aim.motorized) return `It is ${Math.round(aim.off_by)}° off and will turn itself.`;
  const turn = Math.round(((aim.desired_azimuth - aim.azimuth + 540) % 360) - 180);
  const tilt = Math.round(aim.elevation - aim.desired_elevation);
  const steps = [
    Math.abs(turn) >= 3 && `turn it ${Math.abs(turn)}° ${turn > 0 ? "clockwise" : "counterclockwise"}`,
    Math.abs(tilt) >= 3 && `tilt it ${Math.abs(tilt)}° ${tilt > 0 ? "lower" : "higher"}`,
  ].filter(Boolean);
  const text = steps.join(" and ") || `it is ${Math.round(aim.off_by)}° off`;
  return `${text[0].toUpperCase()}${text.slice(1)} for the best view.`;
}

function Sky({ star }) {
  const { data: sky, error } = usePoll("starlink_sky", undefined, 60);
  const canvas = useRef();
  useEffect(() => {
    if (!sky || !canvas.current) return;
    const { size, cells } = sky;
    canvas.current.width = canvas.current.height = size;
    const context = canvas.current.getContext("2d");
    const image = context.createImageData(size, size);
    for (let place = 0; place < cells.length; place++) {
      if (cells[place] === ".") continue;
      const blocked = cells[place] < "5";
      image.data.set([...(blocked ? RED : BLUE), blocked ? 255 : 70 + Number(cells[place]) * 14], place * 4);
    }
    context.putImageData(image, 0, 0);
  }, [sky]);
  const aim = star.alignment;
  // Up is north, or where the dish points on maps that turn with it.
  const turn = sky && !sky.north_up ? aim.azimuth : 0;
  const spot = (azimuth, elevation) => {
    const angle = ((azimuth - turn) * Math.PI) / 180;
    const radius = Math.min(1, (90 - elevation) / (sky?.reach || 80)) * 100;
    return [Math.sin(angle) * radius, -Math.cos(angle) * radius];
  };
  const known = aim.elevation > 0;
  const [dishX, dishY] = spot(aim.azimuth, aim.elevation);
  const [goalX, goalY] = spot(aim.desired_azimuth, aim.desired_elevation);
  const verdict = star.obstructed < 0.001 ? "Clear view" : star.obstructed < 0.01 ? "Almost clear" : star.obstructed < 0.04 ? "Partly blocked" : "Badly blocked";
  return html`<${Card}>
    <${CardHead} title="View of the sky" desc=${star.obstructed_now ? "Something is in the way right now" : `Blocked ${percent(star.obstructed, 2)} of the time`}>
      <${Badge} variant=${star.obstructed < 0.01 ? "ok" : star.obstructed < 0.04 ? "warn" : "bad"}>${verdict}</${Badge}></${CardHead}>
    <div class="card-body sky-body">
      <div class="sky" role="img" aria-label=${`Sky map: ${verdict}`}>
        <canvas ref=${canvas}></canvas>
        <svg viewBox="-112 -112 224 224">
          ${[30, 60].map((elevation) => html`<circle r=${((90 - elevation) / (sky?.reach || 80)) * 100} class="sky-ring" />`)}
          <circle r="100" class="sky-edge" /><path d="M-100,0H100M0,-100V100" class="sky-ring" />
          ${[["N", 0], ["E", 90], ["S", 180], ["W", 270]].map(([name, azimuth]) => {
            const angle = ((azimuth - turn) * Math.PI) / 180;
            return html`<text x=${Math.sin(angle) * 106} y=${-Math.cos(angle) * 106 + 3} text-anchor="middle">${name}</text>`;
          })}
          ${known && aim.desired_elevation > 0 && html`<circle cx=${goalX} cy=${goalY} r="7" class="sky-goal"><title>Where it should point</title></circle>`}
          ${known && html`<circle cx=${dishX} cy=${dishY} r="4" class="sky-dish"><title>Where it points</title></circle>`}
        </svg>
        ${!sky && html`<div class="sky-wait">${error || html`<${Spinner} />`}</div>`}
      </div>
      <div class="col" style="gap:8px">
        <div class="legend sky-key"><span><i style="background:var(--info)"></i>Clear</span><span><i style="background:var(--destructive)"></i>Blocked</span><span><i style="background:#1c1c1c"></i>Not seen yet</span>
          ${known && html`<span><i class="dot-dish"></i>Dish points here</span><span><i class="dot-goal"></i>Best direction</span>`}</div>
        ${known && html`<div>${aimAdvice(aim)}</div>`}
        <div class="muted" style="font-size:12px">${star.obstruction_seconds > 0 ? `From watching the sky for ${formatEta(star.obstruction_seconds)}.` : "The dish is still getting to know the sky."}</div>
      </div>
    </div>
  </${Card}>`;
}

/* ---------------- network ---------------- */
function Bars({ level }) {
  if (level == null) return html`<${Icon} name="cable" size=${13} class="subtle" />`;
  return html`<span class=${`bars ${level <= 1 ? "weak" : ""}`} role="img" aria-label=${`${level} of 4 bars`}>${[1, 2, 3, 4].map((bar) => html`<i class=${bar <= level ? "on" : ""}></i>`)}</span>`;
}

function DeviceRow({ device }) {
  const busy = (device.download_bps || 0) + (device.upload_bps || 0) > 100000;
  const details = [device.link && (device.link === "wired" ? "Wired" : device.link), device.ip, device.signal_dbm != null && `${Math.round(device.signal_dbm)} dBm`,
    device.rate_mbps && `link ${device.rate_mbps} Mbps`, device.connected_seconds > 0 && `for ${formatEta(device.connected_seconds)}`].filter(Boolean).join(" · ");
  return html`<div class="device" key=${device.id}>
    <${Bars} level=${device.bars} />
    <div class="grow"><div class="row"><span class="truncate">${device.name}</span>${device.this_machine && html`<${Badge} variant="info">this machine</${Badge}>`}</div>
      <div class="muted truncate" style="font-size:11.5px" title=${details}>${details}</div></div>
    ${device.download_bps == null ? html`<span class="subtle" style="font-size:12px" title="The router doesn't measure wired devices">not measured</span>`
      : html`<div class=${`device-speed ${busy ? "" : "subtle"}`}><span>↓ ${formatBits(device.download_bps)}</span><span>↑ ${formatBits(device.upload_bps)}</span></div>
        <div class="device-total muted" title="Since it joined">${formatBytes(device.downloaded)}<br />${formatBytes(device.uploaded)}</div>`}
  </div>`;
}

function Network({ star }) {
  const { data, error } = usePoll("starlink_network", undefined, 3, star.reachable);
  const [search, setSearch] = useState("");
  const needle = search.trim().toLowerCase();
  const devices = (data?.devices || []).filter((device) => !needle || `${device.name} ${device.ip} ${device.link}`.toLowerCase().includes(needle));
  const temperature = Math.max(0, ...(data?.radios || []).map((radio) => radio.celsius || 0));
  return html`<${Card}>
    <${CardHead} title="Network" desc=${data ? `${plural(data.devices.length, "device")} on ${plural(data.nodes.filter((node) => node.online).length, "node")}` : "Router, mesh, and devices"}>
      ${data?.devices.length > 6 && html`<div style="width:200px"><${SearchBox} value=${search} onInput=${setSearch} placeholder="Find a device…" shown=${devices.length} total=${data.devices.length} /></div>`}</${CardHead}>
    ${!data ? html`<div class="card-body">${error ? html`<${StatusLine} tone="warn" icon="alert">${error[0].toUpperCase() + error.slice(1)}</${StatusLine}>` : html`<div class="row muted"><${Spinner} />Loading…</div>`}</div>`
      : html`<div class="mesh">
        <div class="node root"><span class="access-icon"><${Icon} name="dish" size=${15} /></span><div class="grow"><strong>Dish</strong><div class="muted">${star.model}</div></div>
          <span class="tabular muted">${star.ethernet_mbps > 0 ? `${star.ethernet_mbps} Mbps cable` : ""}</span></div>
        ${data.nodes.map((node) => {
          const own = devices.filter((device) => device.node === node.name);
          if (needle && !own.length) return null;
          return html`<div class=${`node ${node.main ? "" : "hop"} ${node.online ? "" : "off"}`} key=${node.id || node.name}>
            <span class="access-icon"><${Icon} name="router" size=${15} /></span>
            <div class="grow"><strong>${node.name}</strong>
              <div class="muted">${[node.hardware !== node.name && node.hardware, node.online ? !node.main && (node.link === "wired" ? "Wired to the router" : `Over ${node.link || "Wi-Fi"}`) : "Not connected",
                node.signal_dbm != null && node.link !== "wired" && `${Math.round(node.signal_dbm)} dBm`, node.main && temperature > 0 && `${Math.round(temperature)} °C`].filter(Boolean).join(" · ")}</div></div>
            <span class="muted tabular">${node.online ? plural(node.devices, "device") : ""}</span></div>
            <div class=${`devices ${node.main ? "" : "hop"}`}>${own.map((device) => html`<${DeviceRow} device=${device} />`)}</div>`;
        })}
        ${needle && !devices.length && html`<${Empty} icon="search" title="No such device"></${Empty}>`}
      </div>
      ${error && html`<div class="card-body tight"><${StatusLine} tone="warn" icon="alert">${error}</${StatusLine}></div>`}`}
  </${Card}>`;
}

/* ---------------- events ---------------- */
const EVENT_KINDS = [
  { value: "important", label: "Important", test: (event) => event.severity !== "info" || event.outage },
  { value: "outages", label: "Outages", test: (event) => event.outage },
  { value: "all", label: "All", test: () => true },
];

export const lasted = (seconds) => (seconds == null ? "" : seconds < 60 ? `${seconds < 10 ? seconds.toFixed(1) : Math.round(seconds)} s` : formatEta(seconds));

function Events({ star }) {
  const { data, error } = usePoll("starlink_events", undefined, 30);
  const [kind, setKind] = useLocal("star.events", "important");
  const [shown, setShown] = useState(12);
  const events = (data || []).filter((EVENT_KINDS.find((entry) => entry.value === kind) || EVENT_KINDS[0]).test);
  const day = (unix) => new Date(unix * 1000).toLocaleDateString([], { weekday: "long", day: "numeric", month: "long" });
  let last;
  return html`<${Card}>
    <${CardHead} title="Events" desc=${star.outages.count ? `${plural(star.outages.count, "outage")} today, ${lasted(star.outages.seconds)} in total` : "No outages in the last 24 hours"}>
      <${Segmented} size="sm" label="Kind of events" value=${kind} options=${EVENT_KINDS} onChange=${(value) => { setKind(value); setShown(12); }} /></${CardHead}>
    ${!data ? html`<div class="card-body row muted">${error || html`<${Spinner} />Loading…`}</div>`
      : !events.length ? html`<${Empty} icon="ok" title="Nothing to report"></${Empty}>`
      : html`<ul class="events">${events.slice(0, shown).map((event) => {
        const heading = day(event.at);
        const first = heading !== last;
        last = heading;
        return html`${first && html`<li class="day">${heading}</li>`}
          <li><time>${new Date(event.at * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</time>
            <${Icon} name=${event.outage ? "wifioff" : event.severity === "info" ? "clock" : "alert"} size=${13} class=${event.severity} />
            <span class="grow truncate" title=${event.title}>${event.title}${event.count > 1 && html` <span class="muted">${event.count} times</span>`}</span>
            <span class="muted tabular">${event.outage || event.seconds > 1 ? lasted(event.seconds) : ""}</span></li>`;
      })}</ul>
      ${events.length > shown && html`<div class="card-body tight"><${Button} size="sm" variant="ghost" onClick=${() => setShown(shown + 40)}>Show more</${Button}></div>`}`}
  </${Card}>`;
}

/* ---------------- settings ---------------- */
function SettingsForm({ star, onDone }) {
  const [draft, setDraft] = useState(star.settings);
  const [busy, run] = useAction();
  const set = (fields) => setDraft({ ...draft, ...fields });
  const save = () => run("save", async () => {
    await updateSettings({ starlink: draft });
    toast("Starlink settings saved");
    onDone?.();
  });
  const toggle = (key, title, desc) => html`<div class="row"><div class="grow"><strong>${title}</strong><div class="muted" style="font-size:12px">${desc}</div></div>
    <${Switch} label=${title} checked=${draft[key]} onChange=${(value) => set({ [key]: value })} /></div>`;
  return html`<form class="col" style="gap:14px" onSubmit=${(event) => { event.preventDefault(); save(); }}>
    ${toggle("enabled", "Follow Starlink", "Asks the dish over the local network. Nothing is sent to anyone.")}
    ${toggle("alerts", "Outage alerts", "A Discord message once it's back, for outages of 30 seconds and more")}
    <div class="row wrap" style="gap:12px;align-items:flex-start">
      <${Field} label="Dish address" hint="blank finds it"><input class="input mono" style="width:210px" placeholder="192.168.100.1" value=${draft.dish} spellcheck="false" onInput=${(event) => set({ dish: event.target.value })} /></${Field}>
      <${Field} label="Router address" hint="blank finds it"><input class="input mono" style="width:210px" placeholder="192.168.1.1" value=${draft.router} spellcheck="false" onInput=${(event) => set({ router: event.target.value })} /></${Field}>
    </div>
    <div class="row"><span class="grow"></span><${Button} type="submit" variant="primary" loading=${busy === "save"}>Save</${Button}></div>
  </form>`;
}

/* ---------------- page ---------------- */
export function StarlinkPage() {
  const { starlink: star } = useStore(appState);
  const [settings, setSettings] = useState(false);
  if (!star.present) {
    return html`<${Card} class="star-missing"><${Empty} icon="dish" title=${star.settings.enabled ? "No Starlink here" : "Starlink is turned off"}>
        ${star.settings.enabled ? "This machine looks for a dish every minute or so. If yours has another address, type it here." : "Turn it on to see the dish and router this machine is connected to."}</${Empty}>
      <div class="card-body"><${SettingsForm} star=${star} /></div></${Card}>`;
  }
  const tone = starTone(star);
  const stat = (label, value, note, bad) => html`<div class="stat-box"><small>${label}</small><b class=${`tabular ${bad ? "err" : ""}`}>${value}</b><small>${note}</small></div>`;
  return html`<div class="col star" style="gap:10px">
    <${Card}><div class="star-hero">
      <div class="col" style="gap:3px"><div class="row"><${LiveDot} tone=${tone} pulse=${tone === "ok"} /><strong style="font-size:16px">${star.summary}</strong></div>
        <span class="muted">${star.model}${star.uptime_seconds > 0 ? ` · up ${formatEta(star.uptime_seconds)}` : ""}</span></div>
      <div class="star-speed"><small class="muted">Download</small><b>${formatBits(star.download_bps)}</b></div>
      <div class="star-speed"><small class="muted">Upload</small><b>${formatBits(star.upload_bps)}</b></div>
      <${Button} size="sm" variant="ghost" icon="settings" aria-label="Starlink settings" data-tip="Settings" data-tip-pos="left" onClick=${() => setSettings(true)} />
    </div>
    <div class="stat-grid star-stats">
      ${stat("Ping", ms(star.latency_ms), star.router?.latency_ms ? `${ms(star.router.latency_ms)} from the router` : "to Starlink", star.latency_ms > 150)}
      ${stat("Lost pings", percent(star.loss), "in the last minute", star.loss > 0.05)}
      ${stat("Outages", star.outages.count, star.outages.count ? `longest ${lasted(star.outages.longest_seconds)}, today` : "today")}
      ${stat("Sky blocked", percent(star.obstructed, 2), star.obstructed_now ? "blocked right now" : "of the time", star.obstructed > 0.04)}
      ${stat("Power", star.power_watts == null ? "—" : `${Math.round(star.power_watts)} W`, "the dish")}
      ${stat("Devices", star.router ? star.router.devices : "—", star.router ? plural(star.router.mesh_nodes, "mesh node") : "router not found")}
    </div></${Card}>
    ${star.alerts.map((alert) => html`<div key=${alert.key} class=${alert.severity === "critical" ? "error-banner" : `info-banner ${alert.severity === "warning" ? "warn" : ""}`}><${Icon} name=${alert.severity === "info" ? "bell" : "alert"} size=${14} />${alert.text}</div>`)}
    ${star.restricted && html`<div class="info-banner"><${Icon} name="gauge" size=${14} />${star.restricted}</div>`}
    ${star.update && html`<div class="info-banner"><${Icon} name="download" size=${14} />${star.update}</div>`}
    <div class="star-grid">
      <div class="col" style="gap:10px"><${Charts} star=${star} /><${Network} star=${star} /></div>
      <div class="col" style="gap:10px"><${Sky} star=${star} /><${Events} star=${star} />
        <${Card}><${CardHead} title="Hardware" /><div class="card-body"><dl class="kv">
          <dt>Dish</dt><dd>${star.model} <span class="muted">${star.hardware}</span></dd>
          <dt>Dish software</dt><dd class="mono">${star.software || "—"}</dd>
          ${star.router && html`<dt>Router</dt><dd>${star.router.model} <span class="muted">up ${formatEta(star.router.uptime_seconds)}</span></dd>
            <dt>Router software</dt><dd class="mono">${star.router.software || "—"}</dd>`}
          <dt>GPS</dt><dd>${star.gps_valid ? `${plural(star.gps_satellites, "satellite")}` : "no position yet"}</dd>
          ${star.alignment.elevation > 0 && html`<dt>Points</dt><dd>${Math.round(star.alignment.azimuth)}° around, ${Math.round(star.alignment.elevation)}° up</dd>`}
        </dl></div></${Card}></div>
    </div>
    <${Dialog} open=${settings} onClose=${() => setSettings(false)} title="Starlink settings"><${SettingsForm} star=${star} onDone=${() => setSettings(false)} /></${Dialog}>
  </div>`;
}
