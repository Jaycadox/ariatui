// Extension settings: remotes, how they connect, and dialog behaviour.
import { render } from "./vendor/preact.js";
import { useEffect, useState } from "./vendor/hooks.js";
import {
  DEFAULT_BASE_URL, checkRemote, deleteRemote, describeClient, getPrefs, getRemotes, normalizeBaseUrl, normalizeBatch,
  request, requestHostAccess, saveRemote, scheduleSync, setPrefs, settle,
} from "./lib/common.js";
import { Brand, Connect, Icon, LiveDot, STATUS_TEXT, STATUS_TONE, Spinner, html } from "./ui/kit.js";

function RemoteForm({ initial, onDone }) {
  const [label, setLabel] = useState(initial?.label ?? "");
  const [address, setAddress] = useState(initial?.base_url ?? (initial ? "" : DEFAULT_BASE_URL));
  const [batch, setBatch] = useState(initial?.default_batch ?? "");
  const [error, setError] = useState(null);

  let addressError = null;
  try {
    normalizeBaseUrl(address);
  } catch (failure) {
    addressError = address.trim() ? failure.message : null;
  }
  let batchError = null;
  try {
    normalizeBatch(batch);
  } catch (failure) {
    batchError = failure.message;
  }

  const save = async (event) => {
    event.preventDefault();
    setError(null);
    try {
      const base_url = normalizeBaseUrl(address);
      // Firefox only shows the permission prompt straight from a click, so ask
      // before anything else is awaited.
      const granted = requestHostAccess({ base_url }).catch(() => false);
      const saved = await saveRemote({ id: initial?.id, label, base_url, default_batch: batch });
      await granted;
      onDone(saved);
    } catch (failure) {
      setError(failure.message || String(failure));
    }
  };

  return html`<form class="col" style="gap:10px" onSubmit=${save}>
    <div class="form-grid">
      <label class="field"><span class="field-label">Name</span>
        <input class="input" value=${label} placeholder="Home server" autofocus onInput=${(e) => setLabel(e.currentTarget.value)} /></label>
      <label class="field"><span class="field-label">Address</span>
        <input class=${`input mono ${addressError ? "invalid" : ""}`} value=${address} placeholder=${DEFAULT_BASE_URL}
          spellcheck="false" onInput=${(e) => setAddress(e.currentTarget.value)} /></label>
      <label class="field"><span class="field-label">Default batch</span>
        <input class=${`input ${batchError ? "invalid" : ""}`} inputmode="numeric" value=${batch} placeholder="unassigned"
          onInput=${(e) => setBatch(e.currentTarget.value.replace(/[^\d]/g, "").slice(0, 4))} /></label>
    </div>
    ${(error || addressError || batchError) && html`<span class="hint error-text">${error || addressError || batchError}</span>`}
    ${!error && !addressError && address.trim().startsWith("http://") && !/^http:\/\/(127\.0\.0\.1|localhost|\[::1\])(:|\/|$)/.test(address.trim()) &&
      html`<span class="hint warn-text">Plain http isn't encrypted. That's fine over Tailscale; elsewhere use it only on networks you trust.</span>`}
    <div class="row">
      <button class="btn btn-primary btn-sm" type="submit" disabled=${!label.trim() || !!addressError || !address.trim() || !!batchError}>
        <${Icon} name="check" /> ${initial ? "Save" : "Add remote"}</button>
      <button class="btn btn-ghost btn-sm" type="button" onClick=${() => onDone(null)}>Cancel</button>
    </div>
  </form>`;
}

/** Copies a remote's schedule from or to another machine, or keeps them in sync. */
function SchedulePanel({ remote }) {
  const [info, setInfo] = useState(null);
  const [direction, setDirection] = useState("pull");
  const [busy, setBusy] = useState(null);
  const [note, setNote] = useState(null);

  const load = async () => setInfo(await settle(scheduleSync(remote)));
  useEffect(() => void load(), [remote.base_url]);

  const act = async (key, method, params, done) => {
    setBusy(key);
    setNote(null);
    const result = await settle(request(remote, method, params));
    setNote(result.error ? { error: true, text: result.error.message } : { text: done });
    if (!result.error) await load();
    setBusy(null);
  };
  const pull = direction === "pull";
  const sync = (machine, keep) => act(`${machine.device_id}-${keep}`, "sync_schedule", { machine: machine.url, direction, keep },
    pull ? (keep ? `${remote.label} now follows ${machine.name}.` : `Copied the schedule from ${machine.name}.`)
      : (keep ? `${machine.name} now follows ${remote.label}.` : `Copied the schedule to ${machine.name}.`));

  if (!info) return html`<span class="row muted"><${Spinner} /> Looking for ${remote.label}'s other machines…</span>`;
  if (info.error) return html`<span class="error-text">${/404/.test(info.error.message) ? `${remote.label} runs an older AriaTUI. Update it to sync schedules.` : info.error.message}</span>`;
  const { follows, machines } = info.data;
  const source = follows && (machines.find((machine) => machine.device_id === follows)?.name || "another machine");
  return html`<div class="col" style="gap:10px">
    ${source && html`<div class="row"><${Icon} name="sync" /><span class="grow">Its schedule is in sync with <strong>${source}</strong>.</span>
      <button class="btn btn-secondary btn-sm" disabled=${!!busy}
        onClick=${() => act("stop", "stop_schedule_sync", undefined, "The schedule is its own again.")}>Stop syncing</button></div>`}
    <div class="row">
      <button class=${`btn btn-sm ${pull ? "btn-secondary" : "btn-ghost"}`} aria-pressed=${pull} onClick=${() => setDirection("pull")}>Take from</button>
      <button class=${`btn btn-sm ${pull ? "btn-ghost" : "btn-secondary"}`} aria-pressed=${!pull} onClick=${() => setDirection("push")}>Send to</button>
      <span class="muted small">${pull ? `Replaces ${remote.label}'s schedule.` : "Replaces the other machine's schedule."}</span>
    </div>
    ${machines.length === 0 && html`<span class="muted">No other AriaTUI machines found on its tailnet.</span>`}
    ${machines.map((machine) => html`<div class="row" key=${machine.device_id}>
      <strong class="truncate">${machine.name}</strong>
      ${machine.follows_this && html`<span class="badge">follows ${remote.label}</span>`}
      <span class="grow"></span>
      <button class="btn btn-ghost btn-sm" disabled=${!!busy} onClick=${() => sync(machine, false)}>Copy once</button>
      <button class="btn btn-primary btn-sm" disabled=${!!busy} onClick=${() => sync(machine, true)}>
        ${busy === `${machine.device_id}-true` ? html`<${Spinner} />` : html`<${Icon} name="sync" />`} Keep in sync</button>
    </div>`)}
    ${note && html`<span class=${note.error ? "error-text" : "muted"}>${note.text}</span>`}
  </div>`;
}

function RemoteRow({ remote, status = { kind: "checking" }, isDefault, expanded, setExpanded, refresh, makeDefault }) {
  const [confirmDelete, setConfirmDelete] = useState(false);
  useEffect(() => {
    if (!confirmDelete) return undefined;
    const timer = setTimeout(() => setConfirmDelete(false), 3000);
    return () => clearTimeout(timer);
  }, [confirmDelete]);

  const { kind } = status;
  const needsHelp = kind !== "ok" && kind !== "checking";
  return html`
    <div class="remote-row">
      <${LiveDot} tone=${STATUS_TONE[kind] ?? ""} pulse=${kind === "checking"} />
      <div class="col tight grow">
        <div class="name"><span class="truncate">${remote.label}</span>
          ${isDefault && html`<span class="badge solid">default</span>`}
          ${remote.default_batch != null &&
            html`<span class="badge">batch ${remote.default_batch}</span>`}
        </div>
        <div class="row small muted"><span class="mono truncate">${remote.base_url}</span>
          <span>· ${STATUS_TEXT[kind] || "…"}${kind === "ok" ? ` as ${describeClient(status.client)}` : ""}</span></div>
      </div>
      <div class="actions">
        ${needsHelp && expanded !== "connect" &&
          html`<button class="btn btn-secondary btn-sm" onClick=${() => setExpanded("connect")}>Connect</button>`}
        ${kind === "ok" && html`<button class="btn btn-ghost btn-sm" aria-expanded=${expanded === "schedule"}
          onClick=${() => setExpanded(expanded === "schedule" ? null : "schedule")}><${Icon} name="sync" /> Schedule</button>`}
        ${!isDefault && html`<button class="btn btn-ghost btn-sm" onClick=${makeDefault} title="Use for the toolbar button and quick send">Make default</button>`}
        <button class="btn btn-ghost btn-icon btn-sm" title="Open web UI" aria-label="Open web UI"
          onClick=${() => browser.tabs.create({ url: `${remote.base_url}/current` })}><${Icon} name="external" /></button>
        <button class="btn btn-ghost btn-icon btn-sm" title="Edit" aria-label="Edit"
          onClick=${() => setExpanded(expanded === "edit" ? null : "edit")}><${Icon} name="pencil" /></button>
        <button class=${`btn btn-sm ${confirmDelete ? "btn-destructive" : "btn-ghost btn-icon danger"}`}
          title="Delete" aria-label="Delete"
          onClick=${async () => {
            if (!confirmDelete) return setConfirmDelete(true);
            await deleteRemote(remote.id);
            refresh();
          }}>${confirmDelete ? "Delete?" : html`<${Icon} name="trash" />`}</button>
      </div>
    </div>
    ${expanded === "edit" && html`<div class="remote-extra"><${RemoteForm} initial=${remote}
      onDone=${() => { setExpanded(null); refresh(); }} /></div>`}
    ${expanded === "schedule" && kind === "ok" && html`<div class="remote-extra"><${SchedulePanel} remote=${remote} /></div>`}
    ${expanded === "connect" && needsHelp && html`<div class="remote-extra"><${Connect} compact remote=${remote} kind=${kind}
      message=${status.message} onResolved=${() => { setExpanded(null); refresh(); }} /></div>`}`;
}

function Switch({ on, onChange, label }) {
  return html`<button class=${`switch ${on ? "on" : ""}`} role="switch" aria-checked=${on} aria-label=${label}
    onClick=${() => onChange(!on)}></button>`;
}

function App() {
  const [remotes, setRemotes] = useState([]);
  const [prefs, setPrefsState] = useState(null);
  const [statuses, setStatuses] = useState({});
  const [expanded, setExpanded] = useState({ id: null, what: null });
  const [adding, setAdding] = useState(false);

  const refresh = async () => {
    const [list, current] = await Promise.all([getRemotes(), getPrefs()]);
    setRemotes(list);
    setPrefsState(current);
    setStatuses((old) => Object.fromEntries(list.map((remote) => [remote.id, old[remote.id] || { kind: "checking" }])));
    await Promise.all(list.map(async (remote) => {
      const status = await checkRemote(remote);
      setStatuses((old) => ({ ...old, [remote.id]: status }));
    }));
  };

  useEffect(() => {
    void refresh();
    const onFocus = () => void refresh();
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, []);

  const updatePrefs = async (patch) => setPrefsState(await setPrefs(patch));
  if (!prefs) return null;
  const defaultId = remotes.some((remote) => remote.id === prefs.default_remote_id) ? prefs.default_remote_id : remotes[0]?.id;

  return html`
    <header class="settings-top"><${Brand}><span class="muted" style="font-weight:400">· Firefox extension</span></${Brand}></header>
    <main class="settings-main">
      <section class="card">
        <div class="card-head">
          <div class="col tight grow"><span class="card-title">Remotes</span>
            <span class="card-desc">AriaTUI instances the right-click menu can send downloads to.</span></div>
          ${!adding && html`<button class="btn btn-secondary btn-sm" onClick=${() => setAdding(true)}><${Icon} name="plus" /> Add remote</button>`}
        </div>
        ${adding && html`<div class="remote-extra"><${RemoteForm}
          onDone=${(saved) => { setAdding(false); if (saved) void refresh(); }} /></div>`}
        ${remotes.map((remote) => html`<${RemoteRow} key=${remote.id} remote=${remote} status=${statuses[remote.id]}
          isDefault=${remote.id === defaultId}
          expanded=${expanded.id === remote.id ? expanded.what : null}
          setExpanded=${(what) => setExpanded({ id: what ? remote.id : null, what })}
          refresh=${refresh}
          makeDefault=${() => updatePrefs({ default_remote_id: remote.id })} />`)}
      </section>

      <section class="card">
        <div class="card-head"><span class="card-title">Behaviour</span></div>
        <div class="pref-row">
          <div class="col"><span class="pref-title">Skip the dialog</span>
            <span class="muted small">Queue right away with the detected name and the folder rules' choice. The dialog still opens if anything needs attention.</span></div>
          <${Switch} label="Skip the dialog" on=${prefs.quick_send} onChange=${(on) => updatePrefs({ quick_send: on })} />
        </div>
        <div class="pref-row">
          <div class="col"><span class="pref-title">Notify when queued</span>
            <span class="muted small">Show a system notification naming the file and its folder. Click it to open the web UI.</span></div>
          <${Switch} label="Notify when queued" on=${prefs.notify} onChange=${(on) => updatePrefs({ notify: on })} />
        </div>
      </section>

      <section class="card">
        <div class="card-head"><span class="card-title">How it works</span></div>
        <div class="card-body help">
          <p><strong>Access.</strong> There's nothing to sign in to: AriaTUI lets in requests from its own machine, from devices on your Tailscale network, and from networks you list under <strong>Access → Trusted networks</strong> in its web UI. A remote marked “Not allowed” needs one of those.</p>
          <p><strong>File names.</strong> The dialog picks the best name from the server's headers, redirects, the link address, and the link's text, and offers the others as one-click alternatives.</p>
          <p><strong>Folders.</strong> By default AriaTUI's folder rules choose where a file goes, and the dialog shows exactly where. Type or pick another folder to override it for that download.</p>
          <p><strong>Batches.</strong> Lower batch numbers download first, equal numbers download together, and unassigned downloads wait for every numbered batch. A remote's default batch prefills the dialog.</p>
        </div>
      </section>
    </main>`;
}

render(html`<${App} />`, document.getElementById("app"));
