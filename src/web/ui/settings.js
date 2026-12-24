// Folders, Torrents, Alerts and Access: every field validates live and saves itself.
import { useRef, useState } from "preact/hooks";
import {
  html, Icon, appState, request, updateSettings, useStore, useAction, useAutosave, useDraft, useLocal, useNow, usePreview,
  toast, formatBytes, formatSpeed, pct, pctLabel, plural, statusOf, timeAgo, copyText,
} from "./lib.js";
import {
  Button, Badge, Card, CardHead, Dialog, Segmented, SaveState, StatusLine, Switch, Progress, Empty, LiveDot, Field,
} from "./components.js";

/* ---------------- folders ---------------- */
const DEFAULT_SAMPLES = "ubuntu-24.04-desktop-amd64.iso\nShow.Name.S01E02.1080p.mkv\nreport.pdf";

export function FoldersPage() {
  const { routing } = useStore(appState);
  const server = { default_download_dir: routing.default_download_dir, rules: routing.rules };
  const [draft, setDraft, reset] = useDraft(server);
  const [samples, setSamples] = useLocal("route.samples", DEFAULT_SAMPLES);
  const [drag, setDrag] = useState(null);
  const [drop, setDrop] = useState(null);
  const focusNew = useRef(false);
  const lines = samples.split("\n").map((line) => line.trim()).filter(Boolean);

  const { data, fresh } = usePreview("rules", { ...draft, samples: lines }, { delay: 160 });
  const errors = (fresh && data?.rule_errors) || [];
  const fallbackError = fresh && data?.fallback?.error;
  const status = useAutosave({
    value: draft,
    saved: server,
    checking: !fresh,
    valid: !errors.some(Boolean) && !fallbackError,
    save: (value) => updateSettings({ routing: value }),
    delay: 800,
  });
  const dirty = JSON.stringify(draft) !== JSON.stringify(server);
  // Sample names per rule index, or "default" for the default folder.
  const matches = {};
  for (const sample of data?.samples || []) {
    if (!sample.error) (matches[sample.rule ?? "default"] ||= []).push(sample.name);
  }

  const update = (index, patch) => setDraft({ ...draft, rules: draft.rules.map((rule, i) => (i === index ? { ...rule, ...patch } : rule)) });
  const remove = (index) => setDraft({ ...draft, rules: draft.rules.filter((_, i) => i !== index) });
  const add = () => { focusNew.current = true; setDraft({ ...draft, rules: [...draft.rules, { pattern: "", directory: draft.default_download_dir }] }); };
  function move(from, to, position) {
    const rules = [...draft.rules];
    const [rule] = rules.splice(from, 1);
    rules.splice((to > from ? to - 1 : to) + (position === "after" ? 1 : 0), 0, rule);
    setDraft({ ...draft, rules });
  }

  return html`<div class="settings-grid">
    <${Card}>
      <${CardHead} title="Folder rules" desc="Files are routed by name before they start. First match wins — drag to reorder.">
        ${dirty && html`<${Button} size="xs" variant="ghost" onClick=${reset}>Discard</${Button}>`}
        <${SaveState} status=${status} />
        <${Button} size="sm" variant="primary" icon="plus" onClick=${add}>Rule</${Button}>
      </${CardHead}>
      ${draft.rules.length === 0 && html`<div class="card-body muted" style="font-size:12.5px">No rules yet — everything goes to the default folder. Rules use regular expressions, e.g. <code>\\.(mkv|mp4)$</code>.</div>`}
      ${draft.rules.map((rule, index) => html`<div key=${index}
        class=${`rule-row ${matches[index] ? "match" : ""} ${drag === index ? "dragging" : ""} ${drop?.index === index ? `drop-${drop.position}` : ""}`}
        draggable=${drag === index}
        onDragOver=${(event) => { if (drag == null || drag === index) return; event.preventDefault(); const box = event.currentTarget.getBoundingClientRect(); setDrop({ index, position: event.clientY < box.top + box.height / 2 ? "before" : "after" }); }}
        onDrop=${(event) => { event.preventDefault(); if (drop) move(drag, drop.index, drop.position); setDrag(null); setDrop(null); }}
        onDragEnd=${() => { setDrag(null); setDrop(null); }}>
        <span class="grip" style="height:26px" onPointerDown=${() => setDrag(index)} onPointerUp=${() => setDrag(null)} data-tip="Drag to reorder"><${Icon} name="grip" size=${14} /></span>
        <span class="idx" data-tip=${matches[index] ? `Matches ${matches[index].join(", ")}` : undefined}>${index + 1}</span>
        <div class="col" style="gap:0">
          <input class=${`input input-sm mono ${errors[index] && /pattern|regex/i.test(errors[index]) ? "invalid" : ""}`} placeholder="regex, e.g. \\.iso$" value=${rule.pattern}
            ref=${(node) => { if (node && focusNew.current && index === draft.rules.length - 1) { node.focus(); focusNew.current = false; } }}
            onInput=${(event) => update(index, { pattern: event.target.value })} aria-label=${`Rule ${index + 1} pattern`} />
          ${matches[index] && html`<span class="note" style="color:var(--success)">matches ${plural(matches[index].length, "sample")}</span>`}
        </div>
        <div class="col" style="gap:0">
          <input class="input input-sm mono" value=${rule.directory} onInput=${(event) => update(index, { directory: event.target.value })} aria-label=${`Rule ${index + 1} folder`} />
          <span class=${`note ${errors[index] ? "error" : ""}`}>${errors[index] || data?.directories?.[index] || " "}</span>
        </div>
        <${Button} size="sm" variant="ghost" class="danger" icon="trash" aria-label=${`Delete rule ${index + 1}`} onClick=${() => remove(index)} />
      </div>`)}
      <div class=${`rule-row ${matches.default ? "match" : ""}`} style="border-top:1px solid var(--border)">
        <span></span><span class="idx">*</span>
        <div class="col" style="gap:0"><span class="muted" style="line-height:26px">Everything else</span></div>
        <div class="col" style="gap:0">
          <input class=${`input input-sm mono ${fallbackError ? "invalid" : ""}`} value=${draft.default_download_dir}
            onInput=${(event) => setDraft({ ...draft, default_download_dir: event.target.value })} aria-label="Default folder" />
          <span class=${`note ${fallbackError ? "error" : ""}`}>${data?.fallback?.error || data?.fallback?.text || " "}</span>
        </div>
        <span></span>
      </div>
    </${Card}>
    <${Card}>
      <${CardHead} title="Try filenames" desc="One per line — results follow your edits, before they're saved." />
      <div class="card-body col" style="gap:8px">
        <textarea class="input mono" rows="4" value=${samples} onInput=${(event) => setSamples(event.target.value)} spellcheck="false" aria-label="Sample filenames"></textarea>
        ${(data?.samples || []).map((sample) => html`<div class="sample">
          <div class="row"><${Icon} name="file" size=${13} /><span class="truncate grow mono">${sample.name}</span>
            ${sample.error ? html`<${Badge} variant="bad">error</${Badge}>`
              : html`<${Badge} class="mono" variant=${sample.rule == null ? "" : "ok"}>${sample.rule == null ? "default" : `rule ${sample.rule + 1}`}</${Badge}>`}</div>
          <div class="row muted"><${Icon} name="folder" size=${12} /><span class="truncate mono" title=${sample.destination}>${sample.error || sample.destination}</span></div>
        </div>`)}
      </div>
    </${Card}>
  </div>`;
}

/* ---------------- torrents ---------------- */
const MODES = [
  { value: "off", label: "Off" },
  { value: "start_first", label: "Sequential" },
  { value: "start_and_end_first", label: "Sequential + tail" },
];
const inMibRange = (value) => Number.isInteger(value) && value >= 1 && value <= 8192;

function MibInput({ value, disabled, onChange }) {
  return html`<input class=${`input ${inMibRange(value) ? "" : "invalid"}`} style="width:110px" type="number" min="1" max="8192"
    disabled=${disabled} value=${Number.isNaN(value) ? "" : value}
    onInput=${(event) => onChange(event.target.value === "" ? NaN : Number(event.target.value))} />`;
}

/** Torrents AriaTUI downloads itself, without qBittorrent. */
export function BuiltInTorrents() {
  const { torrents } = useStore(appState);
  const server = { mode: torrents.mode, head_size_mib: torrents.head_size_mib, tail_size_mib: torrents.tail_size_mib };
  const [draft, setDraft] = useDraft(server);
  const valid = inMibRange(draft.head_size_mib) && inMibRange(draft.tail_size_mib);
  const status = useAutosave({ value: draft, saved: server, valid, save: (value) => updateSettings({ torrent_streaming: value }) });
  const explain = {
    off: "New torrents download pieces in whatever order is fastest.",
    start_first: `New torrents read files front to back with a ${draft.head_size_mib || "?"} MiB look-ahead, so media can start playing early.`,
    start_and_end_first: `Like sequential, and the last ${draft.tail_size_mib || "?"} MiB arrives early too — many players read it first.`,
  }[draft.mode];

  return html`<div class="col" style="gap:10px">
    <${Card}>
      <${CardHead} title="Built-in engine" desc="How torrents download when they don't go to qBittorrent"><${SaveState} status=${status} /></${CardHead}>
      <div class="card-body row wrap" style="gap:14px;align-items:flex-start">
        <div class="col">
          <span class="field-label">Mode</span>
          <${Segmented} label="Streaming mode" value=${draft.mode} onChange=${(mode) => setDraft({ ...draft, mode })} options=${MODES} />
          <${StatusLine} icon="sparkles">${explain}</${StatusLine}>
        </div>
        <${Field} label="Look-ahead" hint="MiB">
          <${MibInput} value=${draft.head_size_mib} disabled=${draft.mode === "off"} onChange=${(head_size_mib) => setDraft({ ...draft, head_size_mib })} />
        </${Field}>
        <${Field} label="Tail first" hint="MiB">
          <${MibInput} value=${draft.tail_size_mib} disabled=${draft.mode !== "start_and_end_first"} onChange=${(tail_size_mib) => setDraft({ ...draft, tail_size_mib })} />
        </${Field}>
        ${!valid && html`<${StatusLine} tone="error" icon="alert">Sizes must be 1–8192 MiB</${StatusLine}>`}
      </div>
    </${Card}>
    <${Card}>
      <${CardHead} title="Built-in torrents" desc=${plural(torrents.downloads.length, "torrent")} />
      ${torrents.downloads.length === 0 ? html`<${Empty} icon="magnet" title="No torrents">Add a magnet link from Downloads.</${Empty}>`
        : html`<div style="overflow-x:auto"><table class="table">
          <thead><tr><th>Name</th><th>Status</th><th style="width:160px">Progress</th><th class="r">Speed</th><th class="r">Peers</th><th>Pieces</th></tr></thead>
          <tbody>${torrents.downloads.map((item) => html`<tr key=${item.gid}>
            <td class="truncate" style="max-width:340px" title=${item.name}>${item.name}${item.sequential_download && html` <${Badge} variant="info">seq</${Badge}>`}</td>
            <td><${Badge} variant=${statusOf(item)}>${item.status}</${Badge}></td>
            <td><div class="col" style="gap:3px"><${Progress} value=${pct(item)} tone=${item.status} />
              <span class="muted tabular" style="font-size:11.5px">${pctLabel(pct(item))} · ${formatBytes(item.completed_bytes)} / ${formatBytes(item.total_bytes)}</span></div></td>
            <td class="r tabular">${formatSpeed(item.download_speed_bps)}</td>
            <td class="r tabular" data-tip=${item.peer_ips.slice(0, 4).join(", ") || "No peers yet"}>${item.live_peers}<span class="muted"> / ${item.seen_peers}</span></td>
            <td><div class="piece-map" title=${item.piece_map}>${item.piece_map || "—"}</div></td>
          </tr>`)}</tbody></table></div>`}
    </${Card}>
  </div>`;
}

/* ---------------- alerts ---------------- */
const MENTIONS = [{ value: "none", label: "Nobody" }, { value: "everyone", label: "@everyone" }, { value: "specific_id", label: "User or role" }];

export function AlertsPage() {
  const { webhooks } = useStore(appState);
  const server = { discord_webhook_url: webhooks.discord_webhook_url, ping_mode: webhooks.ping_mode, ping_id: webhooks.ping_id || "" };
  const [draft, setDraft] = useDraft(server);
  const [busy, run] = useAction();
  const check = usePreview("webhook", draft, { delay: 200 });
  const data = check.fresh ? check.data : null;
  const status = useAutosave({
    value: draft,
    saved: server,
    checking: !check.fresh,
    valid: !data?.url_error && !data?.ping_error,
    save: (value) => updateSettings({ webhook: { ...value, ping_id: value.ping_id.trim() || null } }),
  });
  const configured = !!draft.discord_webhook_url.trim();
  const mention = draft.ping_mode === "everyone" ? "@everyone" : draft.ping_mode === "specific_id" && draft.ping_id ? `@${draft.ping_id}` : null;
  const sendTest = () => run("test", async () => {
    await request("test_webhook");
    toast("Test alert sent", { desc: "Check your Discord channel" });
  });

  return html`<div class="settings-grid">
    <${Card}>
      <${CardHead} title="Discord notifications" desc="Completed, failed, removed downloads and aria2 restarts">
        <${SaveState} status=${status} />
      </${CardHead}>
      <div class="card-body col" style="gap:12px">
        <${Field} label="Webhook URL" hint="blank turns alerts off">
          <input class=${`input mono ${data?.url_error ? "invalid" : configured && data ? "valid" : ""}`} placeholder="https://discord.com/api/webhooks/…"
            value=${draft.discord_webhook_url} onInput=${(event) => setDraft({ ...draft, discord_webhook_url: event.target.value })} spellcheck="false" />
          ${!configured ? html`<${StatusLine}>Alerts are off</${StatusLine}>`
            : !data ? html`<${StatusLine} loading>Checking…</${StatusLine}>`
            : data.url_error ? html`<${StatusLine} tone="error" icon="alert">${data.url_error}</${StatusLine}>`
            : html`<${StatusLine} tone="ok" icon="check">Looks like a Discord webhook</${StatusLine}>`}
        </${Field}>
        <div class="row wrap" style="gap:12px;align-items:flex-start">
          <div class="col"><span class="field-label">Mention</span>
            <${Segmented} label="Mention" value=${draft.ping_mode} onChange=${(ping_mode) => setDraft({ ...draft, ping_mode })} options=${MENTIONS} /></div>
          ${draft.ping_mode === "specific_id" && html`<${Field} label="User or role ID">
            <input class=${`input mono ${data?.ping_error ? "invalid" : ""}`} style="width:220px" inputmode="numeric" placeholder="123456789012345678" autofocus
              value=${draft.ping_id} onInput=${(event) => setDraft({ ...draft, ping_id: event.target.value })} />
            ${data?.ping_error ? html`<${StatusLine} tone="error" icon="alert">${data.ping_error}</${StatusLine}>` : html`<${StatusLine}>Digits only — copy it from Discord's developer mode</${StatusLine}>`}
          </${Field}>`}
        </div>
        <div class="row">
          <${Button} variant="outline" icon="send" disabled=${!configured || status.kind !== "idle"} loading=${busy === "test"} onClick=${sendTest}>Send test</${Button}>
          ${status.kind !== "idle" && configured && html`<span class="muted" style="font-size:12px">Available once saved</span>`}
        </div>
      </div>
    </${Card}>
    <${Card}>
      <${CardHead} title="Preview" desc="What a completed download looks like" />
      <div class="card-body">
        <div class="discord-mock" style=${configured ? "" : "opacity:.45"}>
          <span class="avatar">A</span>
          <div class="col" style="gap:2px">
            <span><strong>AriaTUI</strong> <span class="badge" style="height:15px;font-size:9.5px;text-transform:uppercase">bot</span> <span class="subtle" style="font-size:11px">Today at ${new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</span></span>
            <span>${mention && html`<span class="mention">${mention}</span> `}Download complete: <strong>ubuntu-24.04-desktop-amd64.iso</strong></span>
          </div>
        </div>
      </div>
    </${Card}>
  </div>`;
}

/* ---------------- pairing ---------------- */
const VIA_HINTS = {
  lan: "Works while the phone is on this network. The connection isn't encrypted.",
  tailscale: "Works anywhere the phone has Tailscale on. Tailscale encrypts it.",
  https: "Like the Tailscale address, with a certificate on top.",
};

/** A QR code that adds this machine to the phone app, one per way to connect. */
export function PairDialog({ open, onClose }) {
  const { web_ui } = useStore(appState);
  const [picked, setPicked] = useState(null);
  const [busy, run] = useAction();
  // Settings and addresses decide the codes; recent visitors don't.
  const { recent_clients: _, ...relevant } = web_ui;
  const { data } = usePreview("pairing", { key: JSON.stringify(relevant) }, { delay: 0, enabled: open });
  const routes = data?.routes || [];
  const route = routes.find((entry) => entry.via === picked) || routes.find((entry) => entry.link) || routes[0];
  const applyFix = () => run("fix", async () => {
    setPicked(route.via);
    await request(route.fix.request.method, route.fix.request.params);
  });
  return html`<${Dialog} open=${open} onClose=${onClose} title="Pair a phone" desc="Scan with the phone's camera or the AriaTUI app.">
    ${!route ? html`<${StatusLine} loading>Looking up addresses…</${StatusLine}>` : html`<div class="pair">
      <${Segmented} label="How the phone connects" value=${route.via} onChange=${setPicked}
        options=${routes.map((entry) => ({ value: entry.via, label: entry.label }))} />
      ${route.qr
        ? html`<svg class="pair-qr" viewBox=${`-3 -3 ${route.qr.size + 6} ${route.qr.size + 6}`} shape-rendering="crispEdges" role="img"
            aria-label=${`Pairing code for ${route.url}`}><path d=${route.qr.path} /></svg>
          <div class="dest"><span class="mono truncate">${route.url}</span>
            <${Button} size="xs" variant="ghost" icon="copy" aria-label="Copy pairing link" data-tip="Copy pairing link"
              onClick=${() => copyText(route.link, "Pairing link copied")} /></div>
          <span class="muted" style="font-size:12px">${VIA_HINTS[route.via]}</span>`
        : html`<div class="pair-problem"><${Icon} name="alert" size=${18} /><span>${route.problem}</span>
          ${route.fix && html`<${Button} size="sm" variant="primary" loading=${busy === "fix"} onClick=${applyFix}>${route.fix.label}</${Button}>`}</div>`}
    </div>`}
  </${Dialog}>`;
}

/* ---------------- access ---------------- */
const LOOPBACK = /^(127\.|::1$|localhost$)/i;
const KIND = {
  local: { label: "this machine", icon: "monitor" },
  tailnet: { label: "tailnet", icon: "network" },
  trusted: { label: "trusted network", icon: "globe" },
};

const cleanList = (rows) => rows.map((row) => row.trim()).filter(Boolean);

/** The preview validates only non-blank rows; spread its errors back over every row. */
function alignErrors(rows, errors = []) {
  let next = 0;
  return rows.map((row) => (row.trim() ? errors[next++] ?? null : null));
}

/** Editable list of short strings with an error under each row. */
function ListEditor({ values, errors, onChange, placeholder, label, addLabel }) {
  const focusNew = useRef(false);
  const set = (index, value) => onChange(values.map((entry, i) => (i === index ? value : entry)));
  return html`<div class="col" style="gap:6px">
    ${values.map((value, index) => html`<div class="row" key=${index} style="align-items:flex-start">
      <div class="col grow" style="gap:2px">
        <input class=${`input input-sm mono ${errors[index] ? "invalid" : ""}`} value=${value} placeholder=${placeholder} spellcheck="false"
          aria-label=${`${label} ${index + 1}`} onInput=${(event) => set(index, event.target.value)}
          ref=${(node) => { if (node && focusNew.current && index === values.length - 1) { node.focus(); focusNew.current = false; } }} />
        ${errors[index] && html`<span class="status-line error">${errors[index]}</span>`}
      </div>
      <${Button} size="sm" variant="ghost" class="danger" icon="trash" aria-label=${`Remove ${label} ${index + 1}`}
        onClick=${() => onChange(values.filter((_, i) => i !== index))} />
    </div>`)}
    <div><${Button} size="xs" variant="outline" icon="plus" onClick=${() => { focusNew.current = true; onChange([...values, ""]); }}>${addLabel}</${Button}></div>
  </div>`;
}

function AccessRow({ icon, title, desc, children }) {
  return html`<div class="access-row">
    <span class="access-icon"><${Icon} name=${icon} size=${15} /></span>
    <div class="col grow" style="gap:1px"><strong>${title}</strong>${desc && html`<span class="muted" style="font-size:12px">${desc}</span>`}</div>
    ${children}
  </div>`;
}

export function AccessPage() {
  const state = useStore(appState);
  const web = state.web_ui;
  const listenerServer = { enabled: web.enabled, bind_address: web.bind_address, port: web.port };
  const accessServer = { allow_tailnet: web.allow_tailnet, trusted_networks: web.trusted_networks, allowed_hosts: web.allowed_hosts };
  const [listener, setListener, resetListener] = useDraft(listenerServer);
  const [access, setAccess] = useDraft(accessServer);
  const [busy, run] = useAction();
  const [confirmOff, setConfirmOff] = useState(false);
  const [pairing, setPairing] = useState(false);

  const accessValue = {
    allow_tailnet: access.allow_tailnet,
    trusted_networks: cleanList(access.trusted_networks),
    allowed_hosts: cleanList(access.allowed_hosts),
  };
  const check = usePreview("web_ui", {
    bind_address: listener.bind_address,
    port: Number(listener.port) || 0,
    trusted_networks: accessValue.trusted_networks,
    allowed_hosts: accessValue.allowed_hosts,
  }, { delay: 150 });
  const data = check.fresh ? check.data : null;
  const networkErrors = alignErrors(access.trusted_networks, data?.network_errors);
  const hostErrors = alignErrors(access.allowed_hosts, data?.host_errors);
  const accessStatus = useAutosave({
    value: accessValue,
    saved: accessServer,
    checking: !check.fresh,
    valid: !networkErrors.some(Boolean) && !hostErrors.some(Boolean),
    save: (value) => updateSettings({ web_ui: value }),
  });

  const listenerDirty = JSON.stringify(listener) !== JSON.stringify(listenerServer);
  const listenerValid = !!data && !data.bind_error && !data.port_error;
  const moving = listener.bind_address !== web.bind_address || listener.port !== web.port;
  const saveListener = () => run("listener", async () => {
    await updateSettings({ web_ui: listener });
    if (moving) toast("Web UI moved", { desc: data.url, duration: 8000, action: { label: "Open", run: () => location.assign(data.url) } });
    else toast("Listener saved");
  });

  const tone = web.status === "listening" ? "ok" : web.status === "failed" ? "bad" : "warn";
  const tailscale = web.tailscale;
  const onlyLocal = !accessValue.allow_tailnet && accessValue.trusted_networks.length === 0;
  const loopbackBind = LOOPBACK.test(web.bind_address.trim());

  return html`
    ${web.last_error && html`<div class="error-banner" style="margin-bottom:10px"><${Icon} name="alert" size=${14} />${web.last_error}</div>`}
    <div class="settings-grid">
      <div class="col" style="gap:10px">
        <${Card}>
          <${CardHead} title="Listener" desc="The address and port this interface listens on">
            <span class="row muted" style="font-size:12px"><${LiveDot} tone=${tone} pulse=${tone === "ok"} />${web.status}</span>
            ${listenerDirty && html`<${Button} size="xs" variant="ghost" onClick=${resetListener}>Discard</${Button}>`}
            <${Button} size="sm" variant="primary" disabled=${!listenerDirty || !listenerValid} loading=${busy === "listener"}
              onClick=${() => (listener.enabled ? saveListener() : setConfirmOff(true))}>Apply</${Button}>
          </${CardHead}>
          <div class="card-body col" style="gap:12px">
            <label class="row" style="cursor:pointer"><${Switch} label="Web UI enabled" checked=${listener.enabled} onChange=${(enabled) => setListener({ ...listener, enabled })} />
              <span>Web UI ${listener.enabled ? "enabled" : html`<span style="color:var(--warning)">disabled — this page will stop working</span>`}</span></label>
            <div class="row wrap" style="gap:10px;align-items:flex-start">
              <${Field} label="Bind address"><input class=${`input mono ${data?.bind_error ? "invalid" : ""}`} style="width:180px" value=${listener.bind_address}
                spellcheck="false" onInput=${(event) => setListener({ ...listener, bind_address: event.target.value })} />
                ${data?.bind_error && html`<${StatusLine} tone="error">${data.bind_error}</${StatusLine}>`}</${Field}>
              <${Field} label="Port"><input class=${`input mono ${data?.port_error ? "invalid" : ""}`} style="width:100px" type="number" min="1" max="65535" value=${listener.port}
                onInput=${(event) => setListener({ ...listener, port: event.target.value === "" ? "" : Number(event.target.value) })} />
                ${data?.port_error && html`<${StatusLine} tone="error">${data.port_error}</${StatusLine}>`}</${Field}>
            </div>
            ${check.loading ? html`<${StatusLine} loading>Checking…</${StatusLine}>`
              : listenerValid && html`<div class="dest"><${Icon} name="globe" size=${13} /><span class="mono grow truncate">${data.url}</span>
                ${moving ? html`<${Badge} variant="warn">you'll reconnect here</${Badge}>`
                  : html`<${Button} size="xs" variant="ghost" icon="copy" aria-label="Copy address" onClick=${() => copyText(data.url, "Address copied")} />`}</div>`}
            ${LOOPBACK.test(listener.bind_address.trim())
              ? html`<${StatusLine} icon="shield">Only this machine can reach a loopback address — use 0.0.0.0 for tailnet devices and trusted networks</${StatusLine}>`
              : html`<${StatusLine} icon="globe">Reachable over the network; only the devices allowed below get in</${StatusLine}>`}
          </div>
        </${Card}>

        <${Card}>
          <${CardHead} title="Who can connect" desc="Everyone else gets a “not allowed” page"><${SaveState} status=${accessStatus} />
            <${Button} size="sm" variant="outline" icon="phone" onClick=${() => setPairing(true)}>Pair a phone</${Button}></${CardHead}>
          <${AccessRow} icon="monitor" title="This machine" desc="Browsers and tools on this computer"><${Badge}>always</${Badge}></${AccessRow}>
          <${AccessRow} icon="network" title="Devices on your tailnet"
            desc=${tailscale.running ? `Tailscale ${tailscale.state.toLowerCase()}${tailscale.dns_name ? ` · ${tailscale.dns_name}` : ""}` : `Tailscale not available here${tailscale.state ? ` (${tailscale.state})` : ""}`}>
            <${Switch} label="Allow devices on your tailnet" checked=${access.allow_tailnet} onChange=${(allow_tailnet) => setAccess({ ...access, allow_tailnet })} />
          </${AccessRow}>
          ${access.allow_tailnet && html`<div class="card-body tight col" style="gap:6px;border-bottom:1px solid var(--border)">
            ${tailscale.url
              ? html`<div class="dest"><${Icon} name="network" size=${13} /><span class="mono grow truncate" title=${tailscale.url}>${tailscale.url}</span>
                  <${Button} size="xs" variant="ghost" icon="copy" aria-label="Copy tailnet address" onClick=${() => copyText(tailscale.url, "Tailnet address copied")} /></div>
                <${StatusLine}>Open this address on your other devices</${StatusLine}>`
              : html`<${StatusLine} tone="warn" icon="alert">${tailscale.running ? "No tailnet address yet" : "Start Tailscale on this machine to let tailnet devices in"}</${StatusLine}>`}
          </div>`}
          <div class="card-body col" style="gap:8px">
            <div class="col" style="gap:2px"><strong>Trusted networks</strong>
              <span class="muted" style="font-size:12px">Any device in these ranges can connect, e.g. <code>192.168.1.0/24</code>. Only add networks you control.</span></div>
            <${ListEditor} values=${access.trusted_networks} errors=${networkErrors} placeholder="192.168.1.0/24" label="Network" addLabel="Add network"
              onChange=${(trusted_networks) => setAccess({ ...access, trusted_networks })} />
            <details class="advanced" open=${access.allowed_hosts.length > 0}>
              <summary>Allowed host names</summary>
              <div class="col" style="gap:8px;margin-top:8px">
                <span class="muted" style="font-size:12px">Extra names this server answers to, for a reverse proxy or custom DNS. Its own addresses and tailnet name always work.</span>
                <${ListEditor} values=${access.allowed_hosts} errors=${hostErrors} placeholder="aria.example.home" label="Host" addLabel="Add host"
                  onChange=${(allowed_hosts) => setAccess({ ...access, allowed_hosts })} />
              </div>
            </details>
            ${onlyLocal && html`<${StatusLine} tone="warn" icon="alert">Only this machine can connect right now</${StatusLine}>`}
            ${!onlyLocal && loopbackBind && html`<${StatusLine} tone="warn" icon="alert">The listener is on ${web.bind_address}, so other devices can't reach it yet</${StatusLine}>`}
          </div>
        </${Card}>
      </div>
      <${RecentDevices} clients=${web.recent_clients} viewer=${state.client} />
    </div>
    <${PairDialog} open=${pairing} onClose=${() => setPairing(false)} />
    <${Dialog} open=${confirmOff} onClose=${() => setConfirmOff(false)} title="Turn off the web UI?" desc="This page stops working right away. Re-enable it from the TUI or with “ariatui web enable”."
      footer=${html`<${Button} variant="ghost" onClick=${() => setConfirmOff(false)}>Cancel</${Button}>
        <${Button} variant="destructive" onClick=${() => { setConfirmOff(false); saveListener(); }}>Turn off</${Button}>`} />`;
}

function RecentDevices({ clients, viewer }) {
  const now = useNow(30000);
  const isViewer = (client) => viewer && client.ip === viewer.ip;
  return html`<${Card}>
    <${CardHead} title="Recent devices"
      desc=${viewer ? `You're on ${viewer.device || viewer.ip} · ${KIND[viewer.kind]?.label || viewer.kind}` : "Devices that used the web UI lately"} />
    ${clients.length === 0
      ? html`<${Empty} icon="monitor" title="No devices yet">Devices show up here once they open the web UI.</${Empty}>`
      : clients.map((client) => {
          const kind = KIND[client.kind] || { label: client.kind, icon: "globe" };
          const details = [client.user, client.device && client.ip, kind.label].filter(Boolean).join(" · ");
          return html`<div class=${`access-row ${isViewer(client) ? "you" : ""}`} key=${`${client.ip}-${client.kind}`}>
            <span class="access-icon"><${Icon} name=${kind.icon} size=${15} /></span>
            <div class="col grow" style="gap:1px">
              <span class="row"><strong class="truncate">${client.device || client.ip}</strong>${isViewer(client) && html`<${Badge} variant="ok">you</${Badge}>`}</span>
              <span class="muted truncate" style="font-size:12px">${details}</span>
            </div>
            <span class="muted tabular" style="font-size:12px;white-space:nowrap">${timeAgo(client.last_seen_unix, now)}</span>
          </div>`;
        })}
  </${Card}>`;
}
