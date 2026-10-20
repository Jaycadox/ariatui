// Folders, Torrents, Alerts and Access: every field validates live and saves itself.
import { useEffect, useRef, useState } from "preact/hooks";
import {
  html, Icon, act, appState, useStore, useAction, useAutosave, useDraft, usePreview, toast, toastError,
  formatBytes, formatSpeed, pct, pctLabel, plural, copyText,
} from "./lib.js";
import {
  Button, Badge, Card, CardHead, Dialog, Segmented, SaveState, StatusLine, Switch, Progress, Empty, LiveDot, Spinner, Field,
} from "./components.js";
import { statusOf } from "./downloads.js";

/* ---------------- folders ---------------- */
const SAMPLE_KEY = "ariatui.route.samples";
const DEFAULT_SAMPLES = "ubuntu-24.04-desktop-amd64.iso\nShow.Name.S01E02.1080p.mkv\nreport.pdf";

export function FoldersPage() {
  const routing = useStore(appState).routing;
  const server = { default_download_dir: routing.default_download_dir, rules: routing.rules.filter((rule) => rule.pattern !== "*") };
  const [draft, setDraft, reset] = useDraft(server);
  const [samples, setSamples] = useState(() => localStorage.getItem(SAMPLE_KEY) ?? DEFAULT_SAMPLES);
  const [drag, setDrag] = useState(null);
  const [drop, setDrop] = useState(null);
  const focusNew = useRef(false);
  const lines = samples.split("\n").map((line) => line.trim()).filter(Boolean);
  useEffect(() => localStorage.setItem(SAMPLE_KEY, samples), [samples]);

  const { data, fresh } = usePreview("rules", { ...draft, samples: lines }, { delay: 160 });
  const errors = (fresh && data?.rule_errors) || [];
  const problems = errors.filter(Boolean).length + (fresh && data?.fallback?.error ? 1 : 0);
  const status = useAutosave({ value: draft, saved: server, valid: fresh && problems === 0, save: (value) => act("set_rules", value), delay: 800 });
  const dirty = JSON.stringify(draft) !== JSON.stringify(server);
  const shownStatus = dirty && !fresh ? { kind: "dirty" } : status;
  const matches = {};
  (data?.samples || []).forEach((sample) => { if (sample.index != null) (matches[sample.index] ||= []).push(sample.name); });

  const update = (index, patch) => setDraft({ ...draft, rules: draft.rules.map((rule, i) => (i === index ? { ...rule, ...patch } : rule)) });
  const remove = (index) => setDraft({ ...draft, rules: draft.rules.filter((_, i) => i !== index) });
  const add = () => { focusNew.current = true; setDraft({ ...draft, rules: [...draft.rules, { pattern: "", directory: draft.default_download_dir }] }); };
  function move(from, to, position) {
    const rules = [...draft.rules];
    const [rule] = rules.splice(from, 1);
    let index = to > from ? to - 1 : to;
    if (position === "after") index += 1;
    rules.splice(index, 0, rule);
    setDraft({ ...draft, rules });
  }

  return html`<div class="settings-grid">
    <${Card}>
      <${CardHead} title="Folder rules" desc="Files are routed by name before they start. First match wins — drag to reorder.">
        ${dirty && html`<${Button} size="xs" variant="ghost" onClick=${reset}>Discard</${Button}>`}
        <${SaveState} status=${shownStatus} />
        <${Button} size="sm" variant="primary" icon="plus" onClick=${add}>Rule</${Button}>
      </${CardHead}>
      ${draft.rules.length === 0 && html`<div class="card-body muted" style="font-size:12.5px">No rules yet — everything goes to the fallback folder. Rules use regular expressions, e.g. <code>\\.(mkv|mp4)$</code>.</div>`}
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
          <span class=${`note ${errors[index] ? "error" : ""}`}>${errors[index] || data?.directories?.[index] || " "}</span>
        </div>
        <${Button} size="sm" variant="ghost" class="danger" icon="trash" aria-label=${`Delete rule ${index + 1}`} onClick=${() => remove(index)} />
      </div>`)}
      <div class=${`rule-row ${matches[draft.rules.length] ? "match" : ""}`} style="border-top:1px solid var(--border)">
        <span></span><span class="idx">*</span>
        <div class="col" style="gap:0"><span class="muted" style="line-height:26px">Everything else</span></div>
        <div class="col" style="gap:0">
          <input class=${`input input-sm mono ${data?.fallback?.error ? "invalid" : ""}`} value=${draft.default_download_dir}
            onInput=${(event) => setDraft({ ...draft, default_download_dir: event.target.value })} aria-label="Fallback folder" />
          <span class=${`note ${data?.fallback?.error ? "error" : ""}`}>${data?.fallback?.error || data?.fallback?.text || " "}</span>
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
            ${sample.error ? html`<${Badge} variant="bad">no match</${Badge}>` : html`<${Badge} class="mono" variant=${sample.fallback ? "" : "ok"}>${sample.fallback ? "fallback" : `rule ${sample.index + 1}`}</${Badge}>`}</div>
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

export function TorrentsPage() {
  const torrents = useStore(appState).torrents;
  const server = { mode: torrents.mode, head_size_mib: torrents.head_size_mib, tail_size_mib: torrents.tail_size_mib };
  const [draft, setDraft] = useDraft(server);
  const inRange = (value) => Number.isInteger(value) && value >= 1 && value <= 8192;
  const valid = inRange(draft.head_size_mib) && inRange(draft.tail_size_mib);
  const status = useAutosave({ value: draft, saved: server, valid, save: (value) => act("set_torrents", value) });
  const explain = {
    off: "New torrents download pieces in whatever order is fastest.",
    start_first: `New torrents read files front to back with a ${draft.head_size_mib || "?"} MiB look-ahead, so media can start playing early.`,
    start_and_end_first: `Like sequential, and the last ${draft.tail_size_mib || "?"} MiB arrives early too — many players read it first.`,
  }[draft.mode];
  const number = (key) => (event) => setDraft({ ...draft, [key]: event.target.value === "" ? NaN : Number(event.target.value) });

  return html`<div class="col" style="gap:10px">
    <${Card}>
      <${CardHead} title="Streaming priority" desc=${`Applies to new magnets and .torrent links · engine ${torrents.engine}`}><${SaveState} status=${status} /></${CardHead}>
      <div class="card-body row wrap" style="gap:14px;align-items:flex-start">
        <div class="col">
          <span class="field-label">Mode</span>
          <${Segmented} label="Streaming mode" value=${draft.mode} onChange=${(mode) => setDraft({ ...draft, mode })} options=${MODES} />
          <${StatusLine} icon="sparkles">${explain}</${StatusLine}>
        </div>
        <${Field} label="Look-ahead" hint="MiB">
          <input class=${`input ${inRange(draft.head_size_mib) ? "" : "invalid"}`} style="width:110px" type="number" min="1" max="8192"
            disabled=${draft.mode === "off"} value=${Number.isNaN(draft.head_size_mib) ? "" : draft.head_size_mib} onInput=${number("head_size_mib")} />
        </${Field}>
        <${Field} label="Tail first" hint="MiB">
          <input class=${`input ${inRange(draft.tail_size_mib) ? "" : "invalid"}`} style="width:110px" type="number" min="1" max="8192"
            disabled=${draft.mode !== "start_and_end_first"} value=${Number.isNaN(draft.tail_size_mib) ? "" : draft.tail_size_mib} onInput=${number("tail_size_mib")} />
        </${Field}>
        ${!valid && html`<${StatusLine} tone="error" icon="alert">Sizes must be 1–8192 MiB</${StatusLine}>`}
      </div>
    </${Card}>
    <${Card}>
      <${CardHead} title="Torrents" desc=${plural(torrents.downloads.length, "torrent")} />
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
export function AlertsPage() {
  const webhooks = useStore(appState).webhooks;
  const server = { discord_webhook_url: webhooks.discord_webhook_url, ping_mode: webhooks.ping_mode, ping_id: webhooks.ping_id || "" };
  const [draft, setDraft] = useDraft(server);
  const [busy, run] = useAction();
  const { data: latest, loading, fresh } = usePreview("webhook", draft, { delay: 200 });
  const data = fresh ? latest : null;
  const valid = !!data && !data.url_error && !data.ping_error;
  const status = useAutosave({ value: draft, saved: server, valid, save: (value) => act("set_webhooks", value) });
  const configured = !!draft.discord_webhook_url.trim();
  const mention = draft.ping_mode === "everyone" ? "@everyone" : draft.ping_mode === "specific_id" && draft.ping_id ? `@${draft.ping_id}` : null;

  return html`<div class="settings-grid">
    <${Card}>
      <${CardHead} title="Discord notifications" desc="Completed, failed, removed downloads and aria2 restarts">
        <${SaveState} status=${status} />
      </${CardHead}>
      <div class="card-body col" style="gap:12px">
        <${Field} label="Webhook URL" hint="blank turns alerts off">
          <input class=${`input mono ${data?.url_error ? "invalid" : configured && fresh ? "valid" : ""}`} placeholder="https://discord.com/api/webhooks/…"
            value=${draft.discord_webhook_url} onInput=${(event) => setDraft({ ...draft, discord_webhook_url: event.target.value })} spellcheck="false" />
          ${loading && configured ? html`<${StatusLine} loading>Checking…</${StatusLine}>`
            : data?.url_error ? html`<${StatusLine} tone="error" icon="alert">${data.url_error}</${StatusLine}>`
            : configured ? html`<${StatusLine} tone="ok" icon="check">Looks like a Discord webhook</${StatusLine}>`
            : html`<${StatusLine}>Alerts are off</${StatusLine}>`}
        </${Field}>
        <div class="row wrap" style="gap:12px;align-items:flex-start">
          <div class="col"><span class="field-label">Mention</span>
            <${Segmented} label="Mention" value=${draft.ping_mode} onChange=${(ping_mode) => setDraft({ ...draft, ping_mode })}
              options=${[{ value: "none", label: "Nobody" }, { value: "everyone", label: "@everyone" }, { value: "specific_id", label: "User or role" }]} /></div>
          ${draft.ping_mode === "specific_id" && html`<${Field} label="User or role ID">
            <input class=${`input mono ${data?.ping_error ? "invalid" : ""}`} style="width:220px" inputmode="numeric" placeholder="123456789012345678" autofocus
              value=${draft.ping_id} onInput=${(event) => setDraft({ ...draft, ping_id: event.target.value })} />
            ${data?.ping_error ? html`<${StatusLine} tone="error" icon="alert">${data.ping_error}</${StatusLine}>` : html`<${StatusLine}>Digits only — copy it from Discord's developer mode</${StatusLine}>`}
          </${Field}>`}
        </div>
        <div class="row">
          <${Button} variant="outline" icon="send" disabled=${!configured || status.kind !== "idle"} loading=${busy === "test"}
            onClick=${() => run("test", () => act("test_webhook").then(() => toast("Test alert sent", { desc: "Check your Discord channel" })))}>Send test</${Button}>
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

/* ---------------- access ---------------- */
export function AccessPage() {
  const web = useStore(appState).web_ui;
  const server = { enabled: web.enabled, bind_address: web.bind_address, port: web.port, cookie_days: web.cookie_days };
  const [draft, setDraft, reset] = useDraft(server);
  const [busy, run] = useAction();
  const [pin, setPin] = useState("");
  const [confirmOff, setConfirmOff] = useState(false);
  const [confirmRevoke, setConfirmRevoke] = useState(false);
  const { data: latest, loading, fresh } = usePreview("web_ui", { bind_address: draft.bind_address, port: Number(draft.port) || 0, cookie_days: Number(draft.cookie_days) || 0 }, { delay: 150 });
  const data = fresh ? latest : null;
  const dirty = JSON.stringify(draft) !== JSON.stringify(server);
  const valid = !!data && !data.bind_error && !data.port_error && !data.cookie_error;
  const moving = draft.bind_address !== server.bind_address || Number(draft.port) !== server.port;

  async function approve(value) {
    await run(`pin-${value}`, () => act("approve_pin", { pin: value }).then(() => { toast(`Approved PIN ${value}`, { desc: "That browser is signing in now" }); setPin(""); }));
  }
  useEffect(() => { if (/^\d{4}$/.test(pin)) approve(pin); }, [pin]);
  async function apply() {
    if (!draft.enabled) return setConfirmOff(true);
    await save();
  }
  async function save() {
    await run("save", async () => {
      const payload = { ...draft, port: Number(draft.port), cookie_days: Number(draft.cookie_days) };
      await act("set_web_ui", payload);
      if (moving) toast("Web UI moved", { desc: data.url, duration: 8000, action: { label: "Open", run: () => location.assign(data.url) } });
      else toast("Access settings saved");
    });
  }
  const tone = web.status === "listening" ? "ok" : web.status === "failed" ? "bad" : "warn";

  return html`
    <div class="stat-cards">
      <${Card} class="stat-card"><small>Status</small><strong><${LiveDot} tone=${tone} pulse=${tone === "ok"} />${web.status}</strong></${Card}>
      <${Card} class="stat-card"><small>Address</small><strong class="mono truncate" style="font-size:12.5px">${web.url}
        <${Button} size="xs" variant="ghost" icon="copy" aria-label="Copy address" onClick=${() => copyText(web.url, "Address copied")} /></strong></${Card}>
      <${Card} class="stat-card"><small>Signed-in browsers</small><strong>${web.active_session_count}
        ${web.active_session_count > 0 && html`<${Button} size="xs" variant="ghost" class="danger" onClick=${() => setConfirmRevoke(true)}>Sign out all</${Button}>`}</strong></${Card}>
      <${Card} class="stat-card"><small>Waiting to pair</small><strong>${web.pending_pair_pins.length ? html`<${LiveDot} tone="warn" pulse />` : null}${web.pending_pair_pins.length}</strong></${Card}>
    </div>
    ${web.last_error && html`<div class="error-banner" style="margin-bottom:10px"><${Icon} name="alert" size=${14} />${web.last_error}</div>`}
    <div class="settings-grid">
      <${Card}>
        <${CardHead} title="Listener" desc="Where this interface is reachable">
          ${dirty && html`<${Button} size="xs" variant="ghost" onClick=${reset}>Discard</${Button}>`}
          <${Button} size="sm" variant="primary" disabled=${!dirty || !valid} loading=${busy === "save"} onClick=${apply}>Apply</${Button}>
        </${CardHead}>
        <div class="card-body col" style="gap:12px">
          <label class="row" style="cursor:pointer"><${Switch} label="Web UI enabled" checked=${draft.enabled} onChange=${(enabled) => setDraft({ ...draft, enabled })} />
            <span>Web UI ${draft.enabled ? "enabled" : html`<span style="color:var(--warning)">disabled — this page will stop working</span>`}</span></label>
          <div class="row wrap" style="gap:10px;align-items:flex-start">
            <${Field} label="Bind address"><input class=${`input mono ${data?.bind_error ? "invalid" : ""}`} style="width:180px" value=${draft.bind_address}
              onInput=${(event) => setDraft({ ...draft, bind_address: event.target.value })} />
              ${data?.bind_error && html`<${StatusLine} tone="error">${data.bind_error}</${StatusLine}>`}</${Field}>
            <${Field} label="Port"><input class=${`input mono ${data?.port_error ? "invalid" : ""}`} style="width:100px" type="number" min="1" max="65535" value=${draft.port}
              onInput=${(event) => setDraft({ ...draft, port: event.target.value })} />
              ${data?.port_error && html`<${StatusLine} tone="error">${data.port_error}</${StatusLine}>`}</${Field}>
            <${Field} label="Stay signed in" hint="days"><input class=${`input ${data?.cookie_error ? "invalid" : ""}`} style="width:100px" type="number" min="1" max="365" value=${draft.cookie_days}
              onInput=${(event) => setDraft({ ...draft, cookie_days: event.target.value })} />
              ${data?.cookie_error && html`<${StatusLine} tone="error">${data.cookie_error}</${StatusLine}>`}</${Field}>
          </div>
          ${loading ? html`<${StatusLine} loading>Checking…</${StatusLine}>`
            : valid && html`<div class="dest"><${Icon} name="globe" size=${13} /><span class="mono grow">${data.url}</span>
              ${moving ? html`<${Badge} variant="warn">you'll reconnect here</${Badge}>` : html`<${Badge}>current</${Badge}>`}</div>`}
          ${draft.bind_address.trim() === "0.0.0.0" || draft.bind_address.trim() === "::" ? html`<${StatusLine} icon="globe">Reachable from other devices on your network (pairing still required)</${StatusLine}>`
            : draft.bind_address.trim().startsWith("127.") || draft.bind_address.trim() === "::1" ? html`<${StatusLine} icon="shield">Only reachable from this machine</${StatusLine}>` : null}
        </div>
      </${Card}>
      <${Card}>
        <${CardHead} title="Pair a browser" desc="New browsers show a 4-digit PIN — approve it here or in the TUI" />
        ${web.pending_pair_pins.map((value) => html`<div class="pin-row" key=${value}>
          <${LiveDot} tone="warn" pulse /><span class="pin-digits">${value}</span><span class="muted grow">waiting</span>
          <${Button} size="sm" variant="primary" icon="check" loading=${busy === `pin-${value}`} onClick=${() => approve(value)}>Approve</${Button}>
        </div>`)}
        <div class="card-body col" style="gap:6px">
          <${Field} label="Approve by PIN" hint="approves as soon as 4 digits are typed">
            <input class="input mono" style="width:140px;letter-spacing:.3em" inputmode="numeric" maxLength="4" placeholder="••••" value=${pin}
              onInput=${(event) => setPin(event.target.value.replace(/\D/g, "").slice(0, 4))} />
          </${Field}>
          ${busy?.startsWith("pin-") && html`<${StatusLine} loading>Approving…</${StatusLine}>`}
          ${!web.pending_pair_pins.length && html`<${StatusLine} icon="clock">No browsers are waiting right now — new requests appear here live</${StatusLine}>`}
        </div>
      </${Card}>
    </div>
    <${Dialog} open=${confirmOff} onClose=${() => setConfirmOff(false)} title="Turn off the web UI?" desc="This page stops working right away. Re-enable it from the TUI or with “ariatui web enable”."
      footer=${html`<${Button} variant="ghost" onClick=${() => setConfirmOff(false)}>Cancel</${Button}>
        <${Button} variant="destructive" onClick=${() => { setConfirmOff(false); save(); }}>Turn off</${Button}>`} />
    <${Dialog} open=${confirmRevoke} onClose=${() => setConfirmRevoke(false)} title="Sign out every browser?" desc="Including this one. Each browser will need a new PIN."
      footer=${html`<${Button} variant="ghost" onClick=${() => setConfirmRevoke(false)}>Cancel</${Button}>
        <${Button} variant="destructive" loading=${busy === "revoke"} onClick=${() => run("revoke", () => act("revoke_sessions"))}>Sign out all</${Button}>`} />`;
}
