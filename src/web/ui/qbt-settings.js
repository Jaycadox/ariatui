// Connecting to qBittorrent, and its settings. The daemon describes every
// setting, so this only has to draw them.
import { useEffect, useState } from "preact/hooks";
import {
  html, Icon, appState, request, updateSettings, useStore, useAction, toast, toastError, formatLimit, parseLimit,
} from "./lib.js";
import { Button, Card, CardHead, Dialog, Segmented, Switch, StatusLine, Empty, Spinner, Field } from "./components.js";

/** Sign in, or point AriaTUI at a qBittorrent somewhere else. */
export function ConnectForm({ onDone }) {
  const { qbittorrent: qbt } = useStore(appState);
  const needsLogin = qbt.link === "needs_login";
  const [url, setUrl] = useState(qbt.custom_url ? qbt.url : "");
  const [way, setWay] = useState("password");
  const [username, setUsername] = useState("admin");
  const [password, setPassword] = useState("");
  const [key, setKey] = useState("");
  const [busy, run] = useAction();
  const [error, setError] = useState(null);
  const submit = (event) => {
    event.preventDefault();
    setError(null);
    const login = way === "key" ? { api_key: key } : password ? { username, password } : {};
    run("connect", () => request("connect_qbittorrent", { url, ...login }).then(() => {
      toast("Connected to qBittorrent");
      setPassword("");
      onDone?.();
    }, (failure) => setError(failure.message)));
  };
  return html`<form class="col" style="gap:12px" onSubmit=${submit}>
    <${Field} label="Address" hint="blank finds it on this machine">
      <input class="input mono" placeholder=${needsLogin && qbt.url ? qbt.url.replace(/^https?:\/\//, "") : "192.168.1.5:8080"} spellcheck="false" autocapitalize="off"
        value=${url} onInput=${(event) => setUrl(event.target.value)} />
    </${Field}>
    <div class="row wrap"><${Segmented} size="sm" label="How to sign in" value=${way} onChange=${setWay}
      options=${[{ value: "password", label: "Name and password" }, { value: "key", label: "API key" }]} /></div>
    ${way === "key"
      ? html`<${Field} label="API key" hint="qBittorrent 5.2 and later"><input class="input mono" type="password" autocomplete="off" value=${key} onInput=${(event) => setKey(event.target.value)} /></${Field}>`
      : html`<div class="row" style="align-items:flex-start;gap:10px">
          <${Field} label="Name"><input class="input" autocomplete="username" value=${username} onInput=${(event) => setUsername(event.target.value)} /></${Field}>
          <${Field} label="Password"><input class="input" type="password" autocomplete="current-password" value=${password} onInput=${(event) => setPassword(event.target.value)} /></${Field}>
        </div>`}
    ${error ? html`<${StatusLine} tone="error" icon="alert">${error}</${StatusLine}>`
      : html`<${StatusLine} icon="shield">Kept on this machine in a file only you can read. Leave the login empty if qBittorrent doesn't ask for one.</${StatusLine}>`}
    <div class="row"><span class="grow"></span><${Button} variant="primary" type="submit" loading=${busy === "connect"}>Connect</${Button}></div>
  </form>`;
}

function PreferenceRow({ field, save }) {
  const { key, kind, value, unlimited } = field;
  const shown = kind === "speed" ? formatLimit(value || null) : String(value ?? "");
  const [text, setText] = useState(shown);
  const [error, setError] = useState(null);
  const [busy, setBusy] = useState(false);
  useEffect(() => setText(shown), [shown]);
  const send = async (next) => {
    setError(null);
    setBusy(true);
    try {
      await save({ [key]: next });
    } catch (failure) {
      setError(failure.message);
    } finally {
      setBusy(false);
    }
  };
  const commit = () => {
    if (text.trim() === shown) return undefined;
    if (kind === "text") return send(text);
    if (kind === "speed") {
      const parsed = parseLimit(text || "unlimited");
      return parsed.ok ? send(parsed.bps) : setError(parsed.error);
    }
    const number = Number(text);
    return text.trim() && Number.isFinite(number) ? send(number) : setError("Type a number");
  };
  const locked = !!field.locked;
  const off = unlimited != null && kind !== "speed" && value === unlimited;
  let control;
  if (kind === "switch") control = html`<${Switch} checked=${!!value} disabled=${locked || busy} label=${field.label} onChange=${send} />`;
  else if (kind === "choice") {
    control = html`<select class="select" style="width:210px" disabled=${locked} aria-label=${field.label}
      onChange=${(event) => send(field.options[event.target.selectedIndex].value)}>
      ${field.options.map((option) => html`<option selected=${option.value === value}>${option.label}</option>`)}
      ${!field.options.some((option) => option.value === value) && html`<option selected disabled>Something else</option>`}</select>`;
  } else if (kind === "text" && /_names$|^add_trackers$/.test(key)) {
    control = html`<textarea class="input mono" rows="3" style="width:300px" value=${text} aria-label=${field.label} spellcheck="false"
      onInput=${(event) => setText(event.target.value)} onBlur=${commit}></textarea>`;
  } else {
    control = html`<span class="row" style="gap:6px">
      ${unlimited != null && kind !== "speed" && html`<${Button} size="xs" variant=${off ? "secondary" : "ghost"} disabled=${locked || off} onClick=${() => send(unlimited)}>No limit</${Button}>`}
      <input class=${`input ${kind === "text" ? "mono" : "tabular"} ${error ? "invalid" : ""}`} style=${`width:${kind === "text" ? 240 : 110}px`}
        inputmode=${kind === "number" ? "numeric" : undefined} disabled=${locked} value=${off && text === shown ? "" : text} placeholder=${off ? "none" : ""} aria-label=${field.label}
        spellcheck="false" onInput=${(event) => setText(event.target.value)} onBlur=${commit} onKeyDown=${(event) => event.key === "Enter" && event.target.blur()} />
      ${field.unit && html`<span class="muted" style="min-width:32px">${field.unit}</span>`}</span>`;
  }
  return html`<div class=${`pref ${locked ? "locked" : ""}`}>
    <div class="grow"><div>${field.label}</div>
      ${error ? html`<div class="note error">${error}</div>` : (field.locked || field.help) && html`<div class="note">${field.locked || field.help}</div>`}</div>
    ${busy && html`<${Spinner} />`}${control}
  </div>`;
}

/** Everything about working with qBittorrent, in one dialog. */
export function QbtSettingsDialog({ open, onClose }) {
  const { qbittorrent: qbt } = useStore(appState);
  const [groups, setGroups] = useState(null);
  const [tab, setTab] = useState("AriaTUI");
  const [search, setSearch] = useState("");
  const [busy, run] = useAction();
  const [connecting, setConnecting] = useState(false);
  const connected = qbt.link === "connected";
  const load = () => request("torrent_preferences").then((payload) => setGroups(payload.data), (error) => { setGroups([]); toastError(error); });
  useEffect(() => {
    if (!open) return;
    setTab("AriaTUI");
    setSearch("");
    setConnecting(false);
    if (connected) load();
  }, [open, connected]);
  const patch = (values) => run(Object.keys(values)[0], () => updateSettings({ qbittorrent: values }));
  const save = async (values) => {
    await request("set_torrent_preferences", { values });
    await load();
  };
  const needle = search.trim().toLowerCase();
  const matches = needle && groups?.flatMap((group) => group.fields).filter((field) => `${field.label} ${field.help || ""} ${field.key}`.toLowerCase().includes(needle));
  const fields = matches || groups?.find((group) => group.title === tab)?.fields;
  const row = (title, note, control) => html`<div class="pref"><div class="grow"><div>${title}</div><div class="note">${note}</div></div>${control}</div>`;

  return html`<${Dialog} open=${open} onClose=${onClose} title="qBittorrent" class="huge"
    desc=${connected ? `Version ${qbt.version} · ${qbt.url.replace(/^https?:\/\//, "")}` : "Not connected"}>
    <div class="prefs">
      <div class="prefs-nav">
        <input class="input input-sm" type="search" placeholder="Find a setting" value=${search} onInput=${(event) => setSearch(event.target.value)} aria-label="Find a setting" />
        ${["AriaTUI", ...(groups || []).map((group) => group.title)].map((title) => html`<button type="button" class=${!needle && tab === title ? "on" : ""}
          onClick=${() => { setTab(title); setSearch(""); }}>${title === "AriaTUI" ? "With AriaTUI" : title}</button>`)}
      </div>
      <div class="prefs-body">
        ${needle || tab !== "AriaTUI"
          ? !groups ? html`<${Empty} icon="gauge" title="Loading…" />`
            : fields?.length ? fields.map((field) => html`<${PreferenceRow} key=${field.key} field=${field} save=${save} />`)
            : html`<${Empty} icon="search" title="No setting matches" />`
          : html`
            ${row("Use qBittorrent", "Find it on this machine and manage its torrents from AriaTUI.",
              html`<${Switch} checked=${qbt.link !== "off"} label="Use qBittorrent" disabled=${!!busy} onChange=${(enabled) => patch({ enabled })} />`)}
            ${row("New torrents", qbt.torrents_to === "automatic"
              ? "Magnets and .torrent files go to qBittorrent. If it stops answering they wait for you rather than download outside its VPN."
              : "Magnets and .torrent files use AriaTUI's built-in engine, which doesn't use qBittorrent's VPN.",
              html`<${Segmented} size="sm" label="New torrents" value=${qbt.torrents_to} onChange=${(torrents_to) => patch({ torrents_to })}
                options=${[{ value: "automatic", label: "qBittorrent" }, { value: "built_in", label: "Built in" }]} />`)}
            ${row("Share the speed limit", qbt.local
              ? "AriaTUI's limit and schedule cover qBittorrent too. While both download they split it. Upload limits are never touched."
              : "Only for a qBittorrent on this machine; one elsewhere has its own connection.",
              html`<${Switch} checked=${qbt.speed.sync} disabled=${!qbt.local || !!busy} label="Share the speed limit" onChange=${(sync_speed) => patch({ sync_speed })} />`)}
            ${row("Connection", qbt.custom_url ? `Set by you: ${qbt.url}` : qbt.url ? `Found at ${qbt.url}` : "Nothing found yet",
              html`<span class="row"><${Button} size="sm" variant="outline" onClick=${() => setConnecting(!connecting)}>${connecting ? "Cancel" : "Change"}</${Button}>
                <${Button} size="sm" variant="ghost" class="danger" loading=${busy === "forget"} onClick=${() => run("forget", () => request("forget_qbittorrent").then(() => toast("Address and login forgotten")))}>Forget</${Button}></span>`)}
            ${connecting && html`<div class="connect-box"><${ConnectForm} onDone=${() => setConnecting(false)} /></div>`}`}
      </div>
    </div>
  </${Dialog}>`;
}

const STATES = {
  searching: ["magnet", "No qBittorrent here yet", "AriaTUI looks for it on this machine by itself. Is yours somewhere else? Type its address."],
  needs_login: ["shield", "qBittorrent needs a login", "AriaTUI found it. Sign in once and it stays connected."],
  offline: ["wifioff", "qBittorrent isn't answering", "New torrents wait until it's back, so nothing downloads outside its VPN."],
  off: ["magnet", "qBittorrent is turned off", "Turn it on to manage its torrents from here."],
};

/** What the Torrents page shows until there is a connection. */
export function ConnectCard() {
  const { qbittorrent: qbt } = useStore(appState);
  const [icon, title, text] = STATES[qbt.link] || STATES.searching;
  const [busy, run] = useAction();
  return html`<${Card} class="connect-card">
    <div class="connect-hero"><span class="connect-icon"><${Icon} name=${icon} size=${20} /></span>
      <div><strong>${title}</strong><p class="muted">${text}</p>
        ${qbt.error && qbt.link !== "searching" && html`<${StatusLine} tone="warn" icon="alert">${qbt.error}</${StatusLine}>`}</div></div>
    ${qbt.link === "off"
      ? html`<div class="card-body"><${Button} variant="primary" loading=${busy === "on"} onClick=${() => run("on", () => updateSettings({ qbittorrent: { enabled: true } }))}>Use qBittorrent</${Button}></div>`
      : html`<div class="card-body"><${ConnectForm} /></div>`}
  </${Card}>`;
}
