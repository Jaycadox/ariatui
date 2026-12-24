// Adding downloads: links, magnets, and .torrent files, from one dialog that
// says what will happen while you type.
import { useEffect, useRef, useState } from "preact/hooks";
import {
  html, Icon, appState, createStore, useStore, useAction, usePreview, request, toast, toastError, formatBytes, parseBatch, plural, navigate,
} from "./lib.js";
import { Button, Badge, Dialog, StatusLine, Spinner, Switch, Kbd } from "./components.js";
import { FileTree } from "./files.js";

const SOURCE_LABELS = { server: "From the server", redirect: "After redirects", url: "From the link", magnet: "Torrent name" };
const DOWNLOADABLE = /^(https?|ftp|sftp|magnet):/i;
const MAX_TORRENT = 32 * 1024 * 1024;

/** `null` while closed, else what the dialog starts with. */
const adding = createStore(null);
export const openAdd = (start = {}) => adding.set({ url: "", files: [], ...start });

const isTorrentFile = (file) => /\.torrent$/i.test(file.name) || file.type === "application/x-bittorrent";

async function readTorrent(file) {
  if (file.size > MAX_TORRENT) return { name: file.name, error: "Too big to be a torrent" };
  const bytes = new Uint8Array(await file.arrayBuffer());
  let text = "";
  for (let at = 0; at < bytes.length; at += 0x8000) text += String.fromCharCode(...bytes.subarray(at, at + 0x8000));
  const data = btoa(text);
  try {
    const { data: meta } = await request("inspect_torrent", { file: data });
    return { name: file.name, data, meta };
  } catch (error) {
    return { name: file.name, error: error.message };
  }
}

/** Drop a .torrent file or a link anywhere to add it. */
export function DropZone() {
  const [over, setOver] = useState(false);
  useEffect(() => {
    let depth = 0;
    const wanted = (event) => [...(event.dataTransfer?.types || [])].some((type) => type === "Files" || type === "text/uri-list");
    const enter = (event) => { if (wanted(event)) { depth += 1; setOver(true); } };
    const leave = (event) => { if (wanted(event) && --depth <= 0) { depth = 0; setOver(false); } };
    const move = (event) => wanted(event) && event.preventDefault();
    const drop = (event) => {
      if (!wanted(event)) return;
      event.preventDefault();
      depth = 0;
      setOver(false);
      const files = [...event.dataTransfer.files].filter(isTorrentFile);
      const link = event.dataTransfer.getData("text/uri-list") || "";
      if (files.length) openAdd({ files });
      else if (DOWNLOADABLE.test(link)) openAdd({ url: link.trim() });
      else toastError(new Error("Drop a .torrent file or a link"));
    };
    const paste = (event) => {
      if (event.target.closest?.("input, textarea") || adding.get()) return;
      const files = [...(event.clipboardData?.files || [])].filter(isTorrentFile);
      const text = event.clipboardData?.getData("text").trim() || "";
      if (files.length) openAdd({ files });
      else if (DOWNLOADABLE.test(text)) openAdd({ url: text });
    };
    const listeners = { dragenter: enter, dragleave: leave, dragover: move, drop, paste };
    for (const [name, listener] of Object.entries(listeners)) addEventListener(name, listener);
    return () => { for (const [name, listener] of Object.entries(listeners)) removeEventListener(name, listener); };
  }, []);
  return over && html`<div class="drop-zone"><div><${Icon} name="magnet" size=${26} /><strong>Drop to add</strong><span class="muted">.torrent files or a link</span></div></div>`;
}

/** Category, tags, and how to start, for torrents that go to qBittorrent. */
function TorrentChoices({ value, onChange, magnet }) {
  const { qbittorrent: qbt } = useStore(appState);
  const set = (patch) => onChange({ ...value, ...patch });
  const option = (key, label, note) => html`<label class="switch-row"><${Switch} checked=${value[key]} label=${label} onChange=${(on) => set({ [key]: on })} />
    <span>${label}<small>${note}</small></span></label>`;
  return html`
    ${qbt.categories.length > 0 && html`<div class="col"><span class="field-label">Category</span>
      <div class="row wrap" style="gap:5px">${["", ...qbt.categories.map((entry) => entry.name)].map((name) => html`<button type="button" class=${`brush ${value.category === name ? "on" : ""}`}
        onClick=${() => set({ category: name })}>${name || "None"}</button>`)}</div></div>`}
    ${qbt.tags.length > 0 && html`<div class="col"><span class="field-label">Tags</span>
      <div class="row wrap" style="gap:5px">${qbt.tags.map((tag) => html`<button type="button" class=${`brush ${value.tags.includes(tag) ? "on" : ""}`}
        onClick=${() => set({ tags: value.tags.includes(tag) ? value.tags.filter((each) => each !== tag) : [...value.tags, tag] })}>${tag}</button>`)}</div></div>`}
    <div class="switch-grid">
      ${magnet && option("choose_files", "Choose files first", "Stops once the file list arrives")}
      ${option("sequential", "Download in order", "Start watching sooner")}
      ${option("paused", "Add stopped", "Start it yourself later")}
    </div>`;
}

const NO_CHOICES = { category: "", tags: [], sequential: false, paused: false, choose_files: false };

/** Live add flow: resolves the link and shows where it will land while you type. */
export function AddDialog() {
  const start = useStore(adding);
  const open = !!start;
  const { queue, qbittorrent: qbt, qbt_torrents: torrents } = useStore(appState);
  const [url, setUrl] = useState("");
  const [files, setFiles] = useState([]);
  const [reading, setReading] = useState(false);
  const [linked, setLinked] = useState(null);
  const [priorities, setPriorities] = useState([]);
  const [choices, setChoices] = useState(NO_CHOICES);
  const [batch, setBatch] = useState("");
  const [choice, setChoice] = useState(0);
  const [custom, setCustom] = useState("");
  const [directory, setDirectory] = useState("");
  const [busy, run] = useAction();
  const picker = useRef();
  const onClose = () => adding.set(null);

  async function addFiles(list) {
    setReading(true);
    const read = await Promise.all([...list].map(readTorrent));
    setFiles((known) => [...known, ...read.filter((entry) => !entry.meta || !known.some((other) => other.meta?.hash === entry.meta.hash))]);
    setReading(false);
  }
  useEffect(() => {
    if (!open) return;
    setUrl(start.url);
    setFiles([]);
    setBatch("");
    setDirectory("");
    setChoices(NO_CHOICES);
    if (start.files.length) addFiles(start.files);
    else if (!start.url) {
      navigator.clipboard?.readText?.().then((text) => {
        if (DOWNLOADABLE.test(text.trim())) setUrl((current) => current || text.trim());
      }).catch(() => {});
    }
  }, [start]);

  const links = files.length ? [] : url.split(/\s+/).filter(Boolean);
  const multiple = links.length > 1;
  const batchValue = parseBatch(batch);
  const batchValid = batchValue !== undefined;
  const folder = directory.trim();

  const link = usePreview("link", { url: links[0] || "" }, { delay: 380, enabled: open && links.length === 1 });
  const resolved = link.data?.ok && link.fresh ? link.data.resolved : null;
  const candidates = resolved?.candidates || [];
  const isFile = resolved?.kind === "file";
  const magnet = resolved?.kind === "magnet";
  const isTorrent = files.length > 0 || (resolved && !isFile);
  const toQbt = isTorrent && qbt.takes_torrents;
  const candidatesKey = JSON.stringify(candidates);
  useEffect(() => {
    setChoice(0);
    setCustom(candidates[0]?.name || "");
  }, [candidatesKey]);

  // A link to a .torrent file: read it, so its files can be chosen.
  const torrentLink = resolved?.kind === "torrent" ? links[0] : null;
  useEffect(() => {
    setLinked(null);
    if (!torrentLink) return undefined;
    let stale = false;
    request("inspect_torrent", { url: torrentLink }).then(({ data }) => !stale && setLinked({ meta: data }), (error) => !stale && setLinked({ error: error.message }));
    return () => { stale = true; };
  }, [torrentLink]);
  const single = files.length === 1 ? files[0] : files.length === 0 ? linked : null;
  const meta = single?.meta;
  useEffect(() => setPriorities(meta ? meta.files.map(() => 1) : []), [meta]);
  const known = magnet && torrents.find((torrent) => links[0].toLowerCase().includes(torrent.hash));

  const filename = !isFile ? undefined : choice === -1 ? custom.trim() : candidates[choice]?.name;
  const routeName = filename ?? candidates[0]?.name ?? "";
  const directories = usePreview("directories", {}, { enabled: open });
  const destination = usePreview("destination", { name: routeName, directory: folder || undefined }, { delay: 180, enabled: open && !!routeName && !toQbt });
  const dest = destination.fresh && !toQbt ? destination.data : null;
  const destError = dest?.error || dest?.name_error;

  const existing = queue.batches.find((entry) => entry.target === batchValue);
  const batchHint = !batchValid ? "Use 0–9999, or leave blank"
    : batchValue == null ? "Unassigned — runs after numbered batches"
    : existing ? `Joins batch ${batchValue} (${plural(existing.running + existing.waiting + existing.paused + existing.held, "download")})`
    : `New batch ${batchValue}`;
  const usable = files.filter((file) => file.meta && !file.meta.already_added);
  const nothingChosen = toQbt && meta && priorities.length > 0 && priorities.every((priority) => priority === 0);
  const blocked = toQbt && qbt.link !== "connected";
  const ready = !blocked && !reading && !nothingChosen && (files.length
    ? usable.length > 0
    : batchValid && (multiple || (!!resolved && (isTorrent ? !linked?.error && !meta?.already_added && !known && (!torrentLink || !!linked) : !!filename && !!dest && !destError))));

  function submit() {
    if (!ready || busy) return;
    run("add", async () => {
      const chosen = toQbt && meta && priorities.some((priority) => priority !== 1) ? priorities : undefined;
      const torrent = { category: choices.category || undefined, tags: choices.tags, sequential: choices.sequential, choose_files: magnet && choices.choose_files, file_priorities: chosen };
      const common = isTorrent && toQbt ? { directory: folder || undefined, paused: choices.paused, torrent }
        : { batch: batchValue, directory: folder || undefined };
      const jobs = files.length ? usable.map((file) => ({ torrent_file: file.data, ...common }))
        : links.map((each) => ({ url: each, filename, ...common }));
      let added = 0;
      let last;
      try {
        for (const job of jobs) {
          last = (await request("add_download", job)).data;
          added += 1;
        }
      } catch (error) {
        throw jobs.length > 1 ? new Error(`Added ${added} of ${jobs.length}: ${error.message}`) : error;
      }
      const inQbt = last.gid.startsWith("qbt:");
      toast(jobs.length > 1 ? `Added ${plural(added, "download")}` : last.created ? `Added ${last.name}` : `${last.name} was already there`,
        { desc: jobs.length > 1 ? undefined : last.directory });
      if (inQbt) navigate("/torrents");
      onClose();
    });
  }

  const setPriority = (indexes, priority) => setPriorities((list) => list.map((value, index) => (indexes.includes(index) ? priority : value)));
  const route = isTorrent && html`<div class=${`dest ${toQbt ? "to-qbt" : ""}`}><${Icon} name=${toQbt && qbt.network.vpn ? "shield" : "magnet"} size=${13} />
    <span class="grow">${toQbt ? html`Goes to <b>qBittorrent</b>${qbt.network.vpn ? ` through ${qbt.network.interface}` : ""}` : "Uses AriaTUI's built-in engine"}</span>
    ${toQbt && html`<span class="mono muted truncate">${folder || qbt.categories.find((entry) => entry.name === choices.category)?.save_path || qbt.default_save_path}</span>`}</div>`;
  const tree = meta && toQbt && !meta.already_added && html`<${FileTree} height=${260} onPriority=${setPriority}
    files=${meta.files.map((file, index) => ({ index, path: file.path, bytes: file.bytes, priority: priorities[index] ?? 1 }))} />`;

  let resolution = null;
  if (files.length) {
    resolution = html`<div class="resolve-card ready">
      ${files.map((file, index) => html`<div class="row"><${Icon} name="magnet" size=${14} /><strong class="truncate grow">${file.meta?.name || file.name}</strong>
        ${file.error ? html`<span class="err">${file.error}</span>` : file.meta.already_added ? html`<${Badge} variant="warn">already added</${Badge}>`
          : html`<${Badge} variant="info">${plural(file.meta.files.length, "file")}</${Badge}><span class="muted tabular">${formatBytes(file.meta.total_bytes)}</span>`}
        <${Button} size="xs" variant="ghost" icon="x" aria-label="Leave out" onClick=${() => setFiles(files.filter((_, i) => i !== index))} /></div>`)}
    </div>`;
  } else if (reading) {
    resolution = html`<div class="resolve-card"><${StatusLine} loading>Reading the torrent…</${StatusLine}></div>`;
  } else if (links.length === 0) {
    resolution = html`<${StatusLine}>Links, magnets and .torrent files · paste several to add them all</${StatusLine}>`;
  } else if (multiple) {
    resolution = html`<div class="resolve-card ready"><div class="row"><${Icon} name="layers" size=${14} /><strong>${plural(links.length, "link")}</strong>
      <span class="muted">· each uses its best filename</span></div></div>`;
  } else if (!resolved) {
    resolution = html`<div class="resolve-card">${link.loading || !link.data
      ? html`<${StatusLine} loading>Checking the link…</${StatusLine}>`
      : html`<${StatusLine} tone="error" icon="alert">${link.data.error}</${StatusLine}>`}</div>`;
  } else {
    const size = resolved.kind === "torrent" ? meta?.total_bytes : resolved.total_bytes;
    resolution = html`<div class="resolve-card ready">
      <div class="row">
        <${Icon} name=${isFile ? "file" : "magnet"} size=${14} />
        <strong class="truncate grow">${meta?.name || routeName}</strong>
        ${meta && html`<${Badge} variant="info">${plural(meta.files.length, "file")}</${Badge}>`}
        ${link.loading || (torrentLink && !linked) ? html`<${Spinner} />` : html`<${Badge} variant=${isFile ? "ok" : "info"} class=${size ? "mono" : ""}>${size ? formatBytes(size) : resolved.kind}</${Badge}>`}
      </div>
      ${linked?.error && html`<${StatusLine} tone="error" icon="alert">${linked.error}</${StatusLine}>`}
      ${(meta?.already_added || known) && html`<${StatusLine} tone="warn" icon="alert">qBittorrent already has this torrent</${StatusLine}>`}
      ${resolved.final_url && resolved.final_url !== links[0] && html`<div class="muted truncate" style="font-size:12px" title=${resolved.final_url}>↳ redirects to ${resolved.final_url}</div>`}
      ${resolved.warning && html`<${StatusLine} tone="warn" icon="alert">${resolved.warning}</${StatusLine}>`}
      ${isFile && html`<div class="col" role="radiogroup" aria-label="Filename">
        ${candidates.map((entry, index) => html`<label class=${`choice ${choice === index ? "checked" : ""}`}>
          <input type="radio" name="fname" checked=${choice === index} onChange=${() => setChoice(index)} />
          <span><small>${SOURCE_LABELS[entry.source] || entry.source}</small><span class="truncate">${entry.name}</span></span></label>`)}
        <label class=${`choice ${choice === -1 ? "checked" : ""}`}>
          <input type="radio" name="fname" checked=${choice === -1} onChange=${() => setChoice(-1)} />
          <span><small>Custom</small><input class="input input-sm" value=${custom} onFocus=${() => setChoice(-1)}
            onInput=${(event) => { setChoice(-1); setCustom(event.target.value); }} aria-label="Custom filename" /></span>
        </label>
      </div>`}
      ${dest && html`<div class="dest"><${Icon} name="folder" size=${13} />
        ${destError ? html`<span class="err">${destError}</span>`
          : html`<span class="mono truncate grow" title=${dest.destination}>${dest.destination}</span>
            ${!dest.exists && html`<${Badge} variant="warn">new folder</${Badge}>`}
            <${Badge} class="mono">${dest.overridden ? "chosen" : dest.rule == null ? "default folder" : `rule ${dest.rule + 1}`}</${Badge}>`}
      </div>`}
    </div>`;
  }
  const count = files.length ? usable.length : links.length;

  return html`<${Dialog} open=${open} onClose=${onClose} title="Add download" desc="We check it as you type." wide
    footer=${html`<span class="muted grow" style="font-size:12px">${ready ? html`<${Kbd}>Ctrl</${Kbd}><${Kbd}>Enter</${Kbd}> to add` : ""}</span>
      <${Button} variant="ghost" onClick=${onClose}>Cancel</${Button}>
      <${Button} variant="primary" icon="plus" disabled=${!ready} loading=${busy === "add"} onClick=${submit}>
        ${count > 1 ? `Add ${count}` : isTorrent ? "Add torrent" : "Add download"}</${Button}>`}>
    <div onKeyDown=${(event) => { if (event.key === "Enter" && event.target.tagName !== "BUTTON" && (event.ctrlKey || event.metaKey || !multiple)) { event.preventDefault(); submit(); } }} class="col" style="gap:12px">
      ${!files.length && html`<div class="field">
        <span class="field-label">Link<span class="grow"></span><button type="button" class="link" onClick=${() => picker.current.click()}>Open a .torrent file</button></span>
        <textarea class="input mono" rows=${Math.min(6, Math.max(1, url.split("\n").length))} autofocus spellcheck="false"
          placeholder="https://example.com/file.iso  or  magnet:?xt=…" value=${url} onInput=${(event) => setUrl(event.target.value)}></textarea>
      </div>`}
      <input ref=${picker} type="file" accept=".torrent,application/x-bittorrent" multiple hidden onChange=${(event) => { addFiles(event.target.files); event.target.value = ""; }} />
      ${resolution}
      ${route}
      ${blocked && html`<${StatusLine} tone="error" icon="alert">${qbt.error || "qBittorrent isn't connected"}. Open Torrents to fix it.</${StatusLine}>`}
      ${tree}
      ${toQbt && html`<${TorrentChoices} value=${choices} onChange=${setChoices} magnet=${magnet} />`}
      <div class="row wrap" style="gap:12px;align-items:flex-start">
        <div class="field grow" style="min-width:220px">
          <span class="field-label">Folder <span class="muted">· optional</span></span>
          <input class=${`input mono ${dest?.error && folder ? "invalid" : ""}`} list="add-folders" placeholder=${toQbt ? "Chosen by qBittorrent" : "Chosen by your folder rules"}
            spellcheck="false" value=${directory} onInput=${(event) => setDirectory(event.target.value)} />
          <datalist id="add-folders">${toQbt ? qbt.categories.filter((entry) => entry.save_path).map((entry) => html`<option value=${entry.save_path}>${entry.name}</option>`)
            : (directories.data?.directories || []).map((entry) => html`<option value=${entry.path}>${entry.source}</option>`)}</datalist>
        </div>
        ${!isTorrent && html`<div class="field" style="width:220px">
          <span class="field-label">Batch <span class="muted">· optional</span></span>
          <input class=${`input ${batchValid ? "" : "invalid"}`} inputmode="numeric" placeholder="unassigned" value=${batch} onInput=${(event) => setBatch(event.target.value)} />
          <${StatusLine} tone=${batchValid ? "" : "error"}>${batchHint}</${StatusLine}>
        </div>`}
      </div>
    </div>
  </${Dialog}>`;
}
