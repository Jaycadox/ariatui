// The Starlink the remote is connected to: speed, sky, devices, and events.
import { useEffect, useRef, useState } from "./vendor/hooks.js";
import { request } from "./lib/common.js";
import { Icon, LiveDot, Spinner, html } from "./ui/kit.js";

const DOWN = "#199e70";
const UP = "#3987e5";
const WARNING = ["degraded", "booting", "searching", "sleeping", "stowed"];
const toneOf = (star) => (star.state === "online" ? "ok" : WARNING.includes(star.state) ? "warn" : "bad");

function bits(bps) {
  if (bps == null) return "—";
  if (bps >= 1e9) return `${(bps / 1e9).toFixed(2)} Gbps`;
  const mbps = bps / 1e6;
  return mbps >= 0.1 ? `${mbps.toFixed(mbps >= 100 ? 0 : 1)} Mbps` : `${Math.round(bps / 1e3)} kbps`;
}
const share = (value) => `${(value * 100).toFixed(value && value < 0.1 ? 2 : 0)}%`;
const lasted = (seconds) => (seconds == null ? "" : seconds < 60 ? `${seconds < 10 ? seconds.toFixed(1) : Math.round(seconds)} s` : `${Math.round(seconds / 60)} min`);

/** Ask every few seconds while the popup is open. */
function usePoll(remote, method, params, seconds) {
  const [result, setResult] = useState({});
  useEffect(() => {
    let stopped = false;
    let timer;
    const load = async () => {
      try {
        const payload = await request(remote, method, params);
        if (!stopped) setResult({ data: payload.data });
      } catch (error) {
        if (!stopped) setResult((now) => ({ ...now, error: error.message }));
      }
      if (!stopped) timer = setTimeout(load, seconds * 1000);
    };
    load();
    return () => { stopped = true; clearTimeout(timer); };
  }, [remote.id, remote.base_url, method]);
  return result;
}

function Speeds({ history }) {
  const [at, setAt] = useState(null);
  const width = 412;
  const height = 76;
  const { download_bps: down, upload_bps: up } = history;
  const top = Math.max(1e6, ...down, ...up);
  const x = (index) => (index / Math.max(1, down.length - 1)) * width;
  const path = (values) => values.map((value, index) => (value == null ? "" : `${index && values[index - 1] != null ? "L" : "M"}${x(index).toFixed(1)},${(height - 2 - (value / top) * (height - 6)).toFixed(1)}`)).join("");
  const time = at == null ? "" : new Date((history.start + at * history.step) * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
  return html`<div class="star-chart">
    <svg viewBox=${`0 0 ${width} ${height}`} preserveAspectRatio="none" role="img" aria-label="Speed over the last 15 minutes"
      onPointerMove=${(event) => { const box = event.currentTarget.getBoundingClientRect(); setAt(Math.max(0, Math.min(down.length - 1, Math.round(((event.clientX - box.left) / box.width) * (down.length - 1))))); }}
      onPointerLeave=${() => setAt(null)}>
      <path d=${path(down)} fill="none" stroke=${DOWN} stroke-width="1.5" vector-effect="non-scaling-stroke" />
      <path d=${path(up)} fill="none" stroke=${UP} stroke-width="1.5" vector-effect="non-scaling-stroke" />
      ${at != null && html`<path d=${`M${x(at)},0V${height}`} stroke="#525252" vector-effect="non-scaling-stroke" />`}
    </svg>
    <div class="star-legend"><span><i style=${`background:${DOWN}`}></i>Download</span><span><i style=${`background:${UP}`}></i>Upload</span><span class="push"></span>
      <span class="tabular">${at == null ? `last 15 min, up to ${bits(top)}` : `${time}  ↓ ${bits(down[at])}  ↑ ${bits(up[at])}`}</span></div>
  </div>`;
}

function Sky({ remote, star }) {
  const { data: sky } = usePoll(remote, "starlink_sky", undefined, 60);
  const canvas = useRef();
  const aim = star.alignment;
  useEffect(() => {
    if (!sky || !canvas.current) return;
    const { size, cells } = sky;
    canvas.current.width = canvas.current.height = size;
    const context = canvas.current.getContext("2d");
    const image = context.createImageData(size, size);
    [...cells].forEach((cell, place) => {
      if (cell !== ".") image.data.set(cell < "5" ? [240, 82, 82, 255] : [57, 135, 229, 70 + Number(cell) * 14], place * 4);
    });
    context.putImageData(image, 0, 0);
  }, [sky]);
  const turn = sky && !sky.north_up ? aim.azimuth : 0;
  const north = (-turn * Math.PI) / 180;
  const around = Math.round(((aim.desired_azimuth - aim.azimuth + 540) % 360) - 180);
  const tilt = Math.round(aim.elevation - aim.desired_elevation);
  const steps = [Math.abs(around) >= 3 && `turn it ${Math.abs(around)}° ${around > 0 ? "clockwise" : "counterclockwise"}`,
    Math.abs(tilt) >= 3 && `tilt it ${Math.abs(tilt)}° ${tilt > 0 ? "lower" : "higher"}`].filter(Boolean).join(" and ");
  const advice = aim.off_by < 5 || !steps ? "The dish points where it should." : aim.motorized ? "The dish will turn itself." : `For the best view, ${steps}.`;
  return html`<div class="star-sky"><div class="star-dome"><canvas ref=${canvas}></canvas>
      <b style=${`left:${50 + Math.sin(north) * 43}%;top:${50 - Math.cos(north) * 43}%`}>N</b></div>
    <div class="col" style="gap:4px"><strong>${star.obstructed_now ? "Something is in the way" : star.obstructed < 0.001 ? "Clear view" : `Blocked ${share(star.obstructed)} of the time`}</strong>
      <span class="muted small">${advice}</span>
      <div class="star-legend"><span><i style="background:var(--info)"></i>Clear</span><span><i style="background:var(--destructive)"></i>Blocked</span></div></div></div>`;
}

function Devices({ remote }) {
  const { data, error } = usePoll(remote, "starlink_network", undefined, 3);
  if (!data) return html`<div class="star-row muted">${error || html`<${Spinner} />`}</div>`;
  return data.nodes.map((node) => html`
    <div class="star-row node"><${Icon} name="router" size=${13} /><strong class="grow truncate">${node.name}</strong>
      <span class="muted small">${node.online ? `${node.hardware !== node.name ? `${node.hardware}, ` : ""}${node.main ? "" : `${node.link}, `}${node.devices} devices` : "not connected"}</span></div>
    ${data.devices.filter((device) => device.node === node.name).map((device) => html`<div class="star-row device" key=${device.id}>
      <span class="grow truncate" title=${`${device.link}, ${device.ip}${device.signal_dbm ? `, ${Math.round(device.signal_dbm)} dBm` : ""}`}>${device.name}</span>
      ${device.bars != null && device.bars <= 1 && html`<span class="warn-text small">weak signal</span>`}
      <span class="muted small star-speeds tabular">${device.download_bps == null ? "wired" : html`<span>↓ ${bits(device.download_bps)}</span><span>↑ ${bits(device.upload_bps)}</span>`}</span></div>`)}`);
}

function Events({ remote }) {
  const { data, error } = usePoll(remote, "starlink_events", undefined, 30);
  if (!data) return html`<div class="star-row muted">${error || html`<${Spinner} />`}</div>`;
  const events = data.filter((event) => event.outage || event.severity !== "info").slice(0, 12);
  if (!events.length) return html`<div class="star-row muted">Nothing to report</div>`;
  return events.map((event) => html`<div class="star-row"><span class=${event.severity === "critical" ? "error-text" : "warn-text"}><${Icon} name="alert" size=${12} /></span>
    <span class="grow truncate">${event.title}${event.count > 1 ? `, ${event.count} times` : ""}</span><span class="muted small tabular">${lasted(event.seconds)}</span>
    <span class="muted small tabular">${new Date(event.at * 1000).toLocaleString([], { weekday: "short", hour: "2-digit", minute: "2-digit" })}</span></div>`);
}

export function StarlinkPanel({ remote, star }) {
  const { data: history } = usePoll(remote, "starlink_history", { window: "15m" }, 2);
  const stat = (label, value) => html`<div><small>${label}</small><b class="tabular">${value}</b></div>`;
  return html`<div class="mon-list star">
    <div class="star-now"><div class="grow"><div class="row" style="gap:7px"><${LiveDot} tone=${toneOf(star)} pulse=${star.state === "online"} /><strong>${star.summary}</strong></div>
        <span class="muted small">${star.model}</span></div>
      <b class="tabular">↓ ${bits(star.download_bps)}</b><b class="tabular">↑ ${bits(star.upload_bps)}</b></div>
    ${star.alerts.map((alert) => html`<div class=${`star-row ${alert.severity === "critical" ? "error-text" : alert.severity === "warning" ? "warn-text" : "muted"}`}><${Icon} name="alert" size=${12} />${alert.text}</div>`)}
    ${[star.restricted, star.update].filter(Boolean).map((text) => html`<div class="star-row muted"><${Icon} name="alert" size=${12} />${text}</div>`)}
    ${history?.download_bps.length > 1 && html`<${Speeds} history=${history} />`}
    <div class="star-stats">${stat("Ping", star.latency_ms == null ? "—" : `${Math.round(star.latency_ms)} ms`)}${stat("Lost", share(star.loss))}
      ${stat("Outages today", star.outages.count ? `${star.outages.count} (${lasted(star.outages.seconds)})` : "0")}${stat("Power", star.power_watts == null ? "—" : `${Math.round(star.power_watts)} W`)}</div>
    <${Sky} remote=${remote} star=${star} />
    <h3>Network</h3><${Devices} remote=${remote} />
    <h3>Events</h3><${Events} remote=${remote} />
  </div>`;
}
