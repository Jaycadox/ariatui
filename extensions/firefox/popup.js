// The download dialog. Opens from the context menu as its own window, or from
// the toolbar button as a popup where a link can be pasted.
import { render } from "./vendor/preact.js";
import { useEffect, useMemo, useRef, useState } from "./vendor/hooks.js";
import {
  fetchTorrentHere, filenameError, formatBytes, getPrefs, getRemotes, isDownloadableUrl, normalizeBatch, preview,
  rankFilenames, request, setPrefs, settle, shortUrl, splitExtension,
} from "./lib/common.js";
import { Brand, Connect, Icon, Kbd, LiveDot, STATUS_TONE, Spinner, html, useDebounced } from "./ui/kit.js";
import { FileTree, Monitor, NO_CHOICES, TorrentChoices } from "./torrents.js";

const params = new URLSearchParams(location.search);
const SESSION_ID = params.get("session");
const IN_WINDOW = !!SESSION_ID;
document.documentElement.classList.add(IN_WINDOW ? "in-window" : "in-action");

const batchText = (remote) => (remote.default_batch == null ? "" : String(remote.default_batch));
const sourceLabel = (source) => (source === "torrent name" ? "torrent" : source);

function closeDialog() {
  if (!IN_WINDOW) {
    window.close();
    return;
  }
  browser.windows.getCurrent().then((current) => browser.windows.remove(current.id)).catch(() => window.close());
}

/** Keeps the dialog window exactly as tall as its content. */
function fitWindowToContent() {
  const app = document.getElementById("app");
  let windowId = null;
  let lastHeight = 0;
  let frame = 0;
  const fit = () => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(async () => {
      const content = Math.ceil(app.getBoundingClientRect().height);
      const chrome = Math.max(0, window.outerHeight - window.innerHeight);
      const height = Math.min(screen.availHeight - 40, content + chrome);
      if (!content || Math.abs(height - lastHeight) < 2) return;
      lastHeight = height;
      try {
        windowId ??= (await browser.windows.getCurrent()).id;
        await browser.windows.update(windowId, { height });
      } catch (_) {}
    });
  };
  new ResizeObserver(fit).observe(app);
}

/* ---------------- pieces ---------------- */

function RemotePicker({ remotes, remote, status, onPick }) {
  const [open, setOpen] = useState(false);
  const ref = useRef(null);
  useEffect(() => {
    if (!open) return undefined;
    const away = (event) => !ref.current?.contains(event.target) && setOpen(false);
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [open]);
  const single = remotes.length < 2;
  return html`<div class="popover-anchor" ref=${ref}>
    <button type="button" class="btn btn-ghost btn-sm remote-btn" disabled=${single} title=${remote.base_url}
      onClick=${() => setOpen(!open)} aria-haspopup="menu" aria-expanded=${open}>
      <${LiveDot} tone=${STATUS_TONE[status] ?? "warn"} pulse=${status === "checking"} />
      <span class="truncate">${remote.label}</span>
      ${!single && html`<${Icon} name="chevron" size=${12} />`}
    </button>
    ${open && html`<div class="popover right" role="menu">
      <div class="menu-label">Send to</div>
      ${remotes.map((item) => html`<button type="button" class=${`menu-item ${item.id === remote.id ? "on" : ""}`} role="menuitemradio"
          aria-checked=${item.id === remote.id} onClick=${() => { setOpen(false); onPick(item.id); }}>
        <span class="grow"><span class="truncate">${item.label}</span><span class="desc mono truncate">${item.base_url}</span></span>
        ${item.id === remote.id && html`<span class="check"><${Icon} name="check" /></span>`}
      </button>`)}
    </div>`}
  </div>`;
}

function SourceCard({ url, link, linkState, torrentName }) {
  const kind = link?.kind || (url.startsWith("magnet:") ? "magnet" : "link");
  const torrent = kind === "magnet" || kind === "torrent";
  const size = formatBytes(link?.total_bytes);
  const type = String(link?.content_type || "").split(";")[0].trim().replace(/^(application|binary)\/octet-stream$/, "");
  const finalHost = (() => {
    try {
      const final = link?.final_url && new URL(link.final_url);
      return final && final.host !== new URL(url).host ? final.host : null;
    } catch (_) {
      return null;
    }
  })();
  return html`<div class="source">
    <div class="source-icon"><${Icon} name=${torrent ? "magnet" : "file"} size=${16} /></div>
    <div class="grow col tight">
      ${torrentName
        ? html`<div class="source-title truncate" title=${torrentName}>${torrentName}</div>`
        : null}
      <div class=${`truncate ${torrentName ? "muted small" : "source-url"}`} title=${url}>${shortUrl(url)}</div>
      <div class="row source-meta">
        ${linkState === "loading" && html`<span class="row muted small"><${Spinner} /> Inspecting link…</span>`}
        ${linkState !== "loading" && size && html`<span class="badge mono">${size}</span>`}
        ${linkState !== "loading" && kind === "torrent" && html`<span class="badge info">torrent</span>`}
        ${linkState !== "loading" && kind === "magnet" && html`<span class="badge info">magnet</span>`}
        ${linkState !== "loading" && type && !torrent && html`<span class="badge mono" title=${type}>${type}</span>`}
        ${finalHost && html`<span class="muted small truncate" title=${link.final_url}>via ${finalHost}</span>`}
        ${linkState === "unresolved" && html`<span class="muted small" title=${link?.warning || ""}>Couldn't inspect — name guessed from the link</span>`}
      </div>
    </div>
  </div>`;
}

function selectStem(input) {
  const [stem] = splitExtension(input.value);
  input.setSelectionRange(0, stem.length || input.value.length);
}

function NameField({ name, setName, touched, ranked, error, inputRef, onEnter }) {
  const alternatives = ranked.filter((entry) => entry.name !== name).slice(0, 3);
  const best = ranked[0];
  const onFocus = (event) => {
    const input = event.currentTarget;
    requestAnimationFrame(() => selectStem(input));
  };
  // A better guess arriving mid-focus keeps the stem selected, ready to type over.
  useEffect(() => {
    const input = inputRef.current;
    if (!touched && input && document.activeElement === input) selectStem(input);
  }, [name]);
  return html`<div class="field">
    <label class="field-label" for="name">File name
      ${best && best.name === name && best.source !== "fallback" &&
        html`<span class="muted">· from ${sourceLabel(best.source)}</span>`}
    </label>
    <input id="name" ref=${inputRef} class=${`input mono ${error ? "invalid" : ""}`} value=${name} spellcheck="false"
      autocomplete="off" onFocus=${onFocus} onInput=${(event) => setName(event.currentTarget.value, true)}
      onKeyDown=${(event) => event.key === "Enter" && onEnter(event)} />
    ${error && html`<span class="hint error-text">${error}</span>`}
    ${alternatives.length > 0 && html`<div class="chips" aria-label="Other names">
      ${alternatives.map((entry) => html`<button class="chip" type="button" title=${entry.name} onClick=${() => setName(entry.name, true)}>
        <span class="chip-source">${sourceLabel(entry.source)}</span><span class="truncate mono">${entry.name}</span>
      </button>`)}
    </div>`}
  </div>`;
}

function DirectoryField({ value, overridden, setDirectory, resetDirectory, directories, destination, onEnter }) {
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(-1);
  const [filtering, setFiltering] = useState(false);
  const ref = useRef(null);
  const options = useMemo(() => {
    // "~/Vid" should still find "/home/me/Videos".
    const query = filtering ? value.trim().toLowerCase().replace(/^~\/?/, "") : "";
    return directories.filter((entry) => !query || entry.path.toLowerCase().includes(query)).slice(0, 8);
  }, [directories, value, filtering]);
  useEffect(() => {
    if (!open) return undefined;
    const away = (event) => !ref.current?.contains(event.target) && setOpen(false);
    document.addEventListener("pointerdown", away);
    return () => document.removeEventListener("pointerdown", away);
  }, [open]);
  useEffect(() => setActive(-1), [open, value]);

  const pick = (path) => {
    setDirectory(path);
    setOpen(false);
    setFiltering(false);
  };
  const onKeyDown = (event) => {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (!open) setOpen(true);
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActive((index) => (options.length ? (index + step + options.length) % options.length : -1));
    } else if (event.key === "Enter") {
      if (open && active >= 0 && options[active]) {
        event.preventDefault();
        pick(options[active].path);
      } else {
        onEnter(event);
      }
    } else if (event.key === "Escape" && open) {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
    }
  };

  let status = null;
  if (destination?.error) {
    status = html`<span class="error-text">${destination.error}</span>`;
  } else if (destination && !overridden) {
    status = html`<span><${Icon} name="route" size=${12} /> ${destination.rule == null ? "Default folder" : `Folder rule ${destination.rule + 1}`}</span>`;
  } else if (destination && overridden) {
    status = destination.exists
      ? html`<span class="ok-text"><${Icon} name="check" size=${12} /> Folder exists</span>`
      : html`<span class="warn-text"><${Icon} name="plus" size=${12} /> Folder will be created</span>`;
  }

  return html`<div class="field" ref=${ref}>
    <div class="field-label"><label for="directory">Save to</label>
      ${overridden && html`<button class="btn btn-ghost btn-xs push" type="button" onClick=${resetDirectory}
        title="Let AriaTUI's folder rules pick the folder"><${Icon} name="undo" size=${12} /> Use folder rules</button>`}
    </div>
    <div class="input-wrap combo">
      <${Icon} name="folder" />
      <input id="directory" class=${`input mono ${destination?.error ? "invalid" : ""}`} value=${value} spellcheck="false"
        autocomplete="off" placeholder="Folder on the AriaTUI machine" role="combobox" aria-expanded=${open}
        onInput=${(event) => { setDirectory(event.currentTarget.value); setFiltering(true); setOpen(true); }}
        onKeyDown=${onKeyDown} />
      <button class="btn btn-ghost btn-icon btn-xs combo-toggle" type="button" tabindex="-1" aria-label="Show folders"
        onClick=${() => { setFiltering(false); setOpen(!open); }}><${Icon} name="chevron" size=${12} /></button>
      ${open && options.length > 0 && html`<div class="popover combo-list" role="listbox">
        ${options.map((entry, index) => html`<button type="button" role="option" aria-selected=${index === active}
            class=${`menu-item ${index === active ? "on" : ""}`} onMouseEnter=${() => setActive(index)} onClick=${() => pick(entry.path)}>
          <${Icon} name=${entry.source === "recent" ? "history" : entry.source === "rule" ? "route" : "folder"} size=${13} />
          <span class="grow truncate mono" title=${entry.path}>${entry.path}</span>
          <span class="menu-tag">${entry.source}</span>
        </button>`)}
      </div>`}
    </div>
    <div class="hint row">${status}</div>
  </div>`;
}

function BatchField({ value, setValue, error }) {
  const number = value === "" ? null : Number(value);
  const step = (delta) => {
    const next = number === null ? (delta > 0 ? 0 : null) : number + delta;
    setValue(next === null || next < 0 ? "" : String(Math.min(9999, next)));
  };
  return html`<div class="batch-row">
    <div class="col tight grow">
      <label class="field-label" for="batch">Batch</label>
      <span class="hint">${error
        ? html`<span class="error-text">${error}</span>`
        : number === null ? "Unassigned — waits for numbered batches" : `Lower batches download first`}</span>
    </div>
    <div class="stepper">
      <button type="button" aria-label="Lower batch" onClick=${() => step(-1)} disabled=${number === null}><${Icon} name="minus" size=${12} /></button>
      <input id="batch" inputmode="numeric" value=${value} placeholder="–" aria-label="Batch number"
        onInput=${(event) => setValue(event.currentTarget.value.replace(/[^\d]/g, "").slice(0, 4))} />
      <button type="button" aria-label="Raise batch" onClick=${() => step(1)} disabled=${number === 9999}><${Icon} name="plus" size=${12} /></button>
    </div>
  </div>`;
}

/* ---------------- dialog ---------------- */

function App() {
  const nameRef = useRef(null);
  const urlRef = useRef(null);

  const [boot, setBoot] = useState(null); // { remotes, prefs, session }
  const [remoteId, setRemoteId] = useState(null);
  const [url, setUrl] = useState("");
  const [conn, setConn] = useState({ state: "checking" });
  // state: idle | loading | ready | unresolved (couldn't probe, still downloadable) | invalid
  const [link, setLink] = useState({ state: "idle", data: null });
  const [directories, setDirectories] = useState({ default: "", directories: [] });
  const [name, setNameValue] = useState("");
  const [nameTouched, setNameTouched] = useState(false);
  const [directory, setDirectoryValue] = useState(null); // null = folder rules decide
  const [batch, setBatch] = useState("");
  const [destination, setDestination] = useState(null);
  const [failure, setFailure] = useState(null);
  const [reload, setReload] = useState(0);
  const [choices, setChoices] = useState(NO_CHOICES);
  // The .torrent behind the link: { meta, priorities, file? } | { error }
  const [contents, setContents] = useState(null);
  const [fetching, setFetching] = useState(false);

  /* boot: stored remotes + the session the background prepared */
  useEffect(() => {
    (async () => {
      const [remotes, prefs, session] = await Promise.all([
        getRemotes(),
        getPrefs(),
        SESSION_ID ? browser.runtime.sendMessage({ type: "session", id: SESSION_ID }) : null,
      ]);
      const chosen = remotes.find((item) => item.id === (session?.remoteId || prefs.default_remote_id)) || remotes[0];
      setBoot({ remotes, prefs, session });
      setRemoteId(chosen.id);
      setUrl(session?.url || "");
      setBatch(batchText(chosen));
      if (session?.draft) {
        setNameValue(session.draft.name || "");
        setNameTouched(!!session.draft.nameTouched);
        setDirectoryValue(session.draft.directory ?? null);
        setBatch(session.draft.batch ?? "");
        if (session.draft.choices) setChoices(session.draft.choices);
      }
      if (session?.error) setFailure(session.error);
      if (SESSION_ID && !session) setFailure("This download dialog expired. Use the menu on the link again.");
    })().catch((error) => setFailure(String(error?.message || error)));
  }, []);

  const remote = boot?.remotes.find((item) => item.id === remoteId) || null;
  const settledUrl = useDebounced(url.trim(), IN_WINDOW ? 0 : 280);
  const urlValid = isDownloadableUrl(settledUrl);

  /* server lookups for the link and folder suggestions, per remote */
  useEffect(() => {
    if (!remote) return undefined;
    let cancelled = false;
    setConn({ state: "checking" });
    setLink(urlValid ? { state: "loading", data: null } : { state: "idle", data: null });
    (async () => {
      let result = null;
      if (SESSION_ID && reload === 0 && settledUrl === boot.session?.url) {
        result = await browser.runtime.sendMessage({ type: "prefetched", id: SESSION_ID, remoteId: remote.id }).catch(() => null);
      }
      if (!result) {
        const directoriesLookup = settle(preview(remote, "directories"));
        const linkLookup = urlValid ? settle(preview(remote, "link", { url: settledUrl })) : Promise.resolve({ data: null });
        result = { directories: await directoriesLookup, link: await linkLookup };
      }
      if (cancelled) return;
      if (result.directories.error) {
        setConn({ state: result.directories.error.kind, message: result.directories.error.message });
        setLink({ state: "idle", data: null });
        return;
      }
      setConn({ state: "ok" });
      setDirectories(result.directories.data);
      if (!urlValid) return;
      const { data, error } = result.link;
      if (error) setLink({ state: "unresolved", data: { warning: error.message } });
      else if (!data.ok) setLink({ state: "invalid", data: null, error: data.error });
      else setLink({ state: data.resolved.warning ? "unresolved" : "ready", data: data.resolved });
    })();
    return () => {
      cancelled = true;
    };
  }, [remote?.id, settledUrl, reload]);

  /* recheck when the user comes back after fixing access or starting the daemon */
  useEffect(() => {
    const onFocus = () => {
      if (conn.state !== "ok" && conn.state !== "checking") setReload((count) => count + 1);
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [conn.state]);

  const torrent = link.data?.kind === "magnet" || link.data?.kind === "torrent" || /^magnet:/i.test(settledUrl);
  const qbt = directories.qbittorrent;
  const toQbt = torrent && !!qbt?.takes_torrents;
  const magnet = link.data?.kind === "magnet";

  /* a link to a .torrent file: read it on the remote, so its files can be chosen */
  const inspected = toQbt && link.data?.kind === "torrent" ? settledUrl : null;
  const showContents = ({ data: meta }, file) => setContents({ meta, file, priorities: meta.files.map(() => 1) });
  useEffect(() => {
    setContents(null);
    if (!inspected || !remote) return undefined;
    let cancelled = false;
    request(remote, "inspect_torrent", { url: inspected }).then((payload) => !cancelled && showContents(payload), (error) => !cancelled && setContents({ error: error.message }));
    return () => { cancelled = true; };
  }, [inspected, remote?.id, reload]);
  const fetchHere = async () => {
    setFetching(true);
    try {
      const file = await fetchTorrentHere(settledUrl);
      showContents(await request(remote, "inspect_torrent", { file }), file);
    } catch (error) {
      setContents({ error: error.message });
    } finally {
      setFetching(false);
    }
  };
  const setPriority = (indexes, priority) => setContents((now) => ({ ...now, priorities: now.priorities.map((value, index) => (indexes.includes(index) ? priority : value)) }));

  const ranked = useMemo(
    () => (urlValid ? rankFilenames({ url: settledUrl, linkText: boot?.session?.linkText, resolved: link.data }) : []),
    [settledUrl, urlValid, link.data, boot],
  );

  /* the best guess fills the name until the user edits it */
  useEffect(() => {
    if (!nameTouched && ranked[0]) setNameValue(ranked[0].name);
  }, [ranked, nameTouched]);

  /* focus the name with its stem selected, like a save dialog */
  const focused = useRef(false);
  useEffect(() => {
    if (focused.current || !boot) return;
    if (!IN_WINDOW) {
      focused.current = true;
      urlRef.current?.focus();
    } else if (name && nameRef.current) {
      focused.current = true;
      nameRef.current.focus();
    }
  }, [boot, name]);

  const setName = (value, touched) => {
    setNameValue(value);
    if (touched) setNameTouched(true);
  };

  const routingName = torrent ? (ranked[0]?.name || "torrent") : name.trim();
  const destinationQuery = useDebounced(
    JSON.stringify({ name: routingName, directory: directory?.trim() || null }),
    directory === null ? 60 : 160,
  );
  useEffect(() => {
    if (!remote || conn.state !== "ok") return undefined;
    let cancelled = false;
    settle(preview(remote, "destination", JSON.parse(destinationQuery))).then(({ data, error }) => {
      if (cancelled) return;
      if (!error) setDestination(data);
      else if (error.kind === "server") setDestination({ error: error.message });
      else setConn({ state: error.kind, message: error.message });
    });
    return () => {
      cancelled = true;
    };
  }, [destinationQuery, remote?.id, conn.state]);

  const overridden = directory !== null;
  const routedDirectory = !overridden && destination?.directory ? destination.directory : "";
  const directoryValue = overridden ? directory : routedDirectory;
  const setDirectory = (value) => {
    if (!overridden && value === routedDirectory) return;
    setDirectoryValue(value);
  };

  let batchError = null;
  try {
    normalizeBatch(batch);
  } catch (error) {
    batchError = error.message;
  }
  const nameProblem = torrent || !urlValid ? null : filenameError(name) || destination?.name_error || null;
  const destinationStale = destinationQuery !== JSON.stringify({ name: routingName, directory: directory?.trim() || null });
  const ready = !!remote && conn.state === "ok" && urlValid && link.state !== "invalid" && !nameProblem && !batchError
    && (toQbt
      ? qbt.link === "connected" && (!inspected || (!!contents?.meta && !contents.meta.already_added && contents.priorities.some(Boolean)))
      : !destination?.error && !(overridden && !directory.trim()));

  const submit = async (event) => {
    event?.preventDefault();
    if (!ready) return;
    const job = {
      remoteId: remote.id,
      url: settledUrl,
      filename: torrent ? null : name.trim(),
      directory: overridden && !toQbt ? directory.trim() : null,
      batch: torrent ? null : normalizeBatch(batch),
      paused: toQbt && choices.paused,
      torrentFile: contents?.file || null,
      torrent: toQbt ? {
        category: choices.category || null, tags: choices.tags, sequential: choices.sequential, choose_files: magnet && choices.choose_files,
        file_priorities: contents?.priorities?.some((priority) => priority !== 1) ? contents.priorities : null,
      } : null,
      linkText: boot.session?.linkText,
      pageTitle: boot.session?.pageTitle,
      draft: { name, nameTouched, directory, batch, choices },
    };
    await browser.runtime.sendMessage({ type: "submit", job });
    closeDialog();
  };

  useEffect(() => {
    const onKey = (event) => {
      if (event.key === "Escape" && !event.defaultPrevented) closeDialog();
      if (event.key === "Enter" && (event.ctrlKey || event.metaKey)) submit(event);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  });

  const pickRemote = (id) => {
    const next = boot.remotes.find((item) => item.id === id);
    setRemoteId(id);
    setDestination(null);
    if (!SESSION_ID) void setPrefs({ default_remote_id: id });
    if (next && !boot.session?.draft) {
      setBatch(batchText(next));
    }
  };

  const onConnected = async () => {
    await browser.runtime.sendMessage({ type: "refresh", remoteId }).catch(() => {});
    setReload((count) => count + 1);
  };

  if (!boot || !remote) {
    return html`<div class="dialog-shell"><div class="boot"><${Spinner} /></div></div>`;
  }

  const category = qbt?.categories.find((entry) => entry.name === choices.category);
  const fullPath = toQbt ? category?.save_path || qbt.default_save_path : destination?.destination || "";
  const watching = !IN_WINDOW && !url.trim() && conn.state === "ok";

  return html`<form class="dialog-shell" onSubmit=${submit}>
    <header class="dialog-top">
      <${Brand} />
      <div class="push row">
        <${RemotePicker} remotes=${boot.remotes} remote=${remote} status=${conn.state} onPick=${pickRemote} />
        <button class="btn btn-ghost btn-icon btn-sm" type="button" title="Extension settings" aria-label="Extension settings"
          onClick=${() => { browser.runtime.openOptionsPage(); if (!IN_WINDOW) window.close(); }}><${Icon} name="settings" /></button>
      </div>
    </header>

    <div class="dialog-main">
      ${failure && html`<div class="error-banner"><${Icon} name="alert" /><span class="grow">${failure}</span>
        <button class="btn btn-ghost btn-icon btn-xs" type="button" aria-label="Dismiss" onClick=${() => setFailure(null)}><${Icon} name="x" size=${12} /></button></div>`}

      ${!IN_WINDOW && html`<div class="field">
        <label class="field-label" for="url">Link</label>
        <div class="input-wrap"><${Icon} name="link" />
          <input id="url" ref=${urlRef} class=${`input mono ${url.trim() && !isDownloadableUrl(url) ? "invalid" : ""}`}
            value=${url} placeholder="Paste a link or magnet" spellcheck="false" autocomplete="off"
            onInput=${(event) => { setUrl(event.currentTarget.value); setNameTouched(false); }}
            onKeyDown=${(event) => event.key === "Enter" && submit(event)} />
        </div>
      </div>`}

      ${urlValid && html`<${SourceCard} url=${settledUrl} link=${link.data} linkState=${link.state}
        torrentName=${torrent ? contents?.meta?.name || ranked[0]?.name : null} />`}
      ${link.state === "invalid" && html`<div class="error-banner"><${Icon} name="alert" />${link.error}</div>`}

      ${conn.state !== "ok" && conn.state !== "checking" && html`<${Connect} remote=${remote} kind=${conn.state}
        message=${conn.message} onResolved=${onConnected} />`}

      ${urlValid && conn.state !== "checking" && conn.state !== "ok" ? null : urlValid && toQbt ? html`<div class="form-fields">
        <div class="route-note"><${Icon} name=${qbt.vpn ? "shield" : "magnet"} size=${13} /><span>Goes to <b>qBittorrent</b>${qbt.vpn ? ` through ${qbt.vpn}` : ""}</span></div>
        ${qbt.link !== "connected" && html`<div class="error-banner"><${Icon} name="alert" />${qbt.error || "qBittorrent isn't connected"}</div>`}
        ${inspected && !contents && html`<span class="row muted small"><${Spinner} /> Reading the torrent…</span>`}
        ${contents?.error && html`<div class="error-banner"><${Icon} name="alert" /><span class="grow">${contents.error}</span>
          <button class="btn btn-secondary btn-sm" type="button" disabled=${fetching} onClick=${fetchHere} title="For sites that only give torrents to people who are signed in">Use my login</button></div>`}
        ${contents?.meta?.already_added && html`<div class="error-banner"><${Icon} name="alert" />qBittorrent already has this torrent</div>`}
        ${contents?.meta && !contents.meta.already_added && html`<${FileTree} onPriority=${setPriority}
          files=${contents.meta.files.map((file, index) => ({ index, ...file, priority: contents.priorities[index] }))} />`}
        <${TorrentChoices} qbt=${qbt} value=${choices} onChange=${setChoices} magnet=${magnet} />
      </div>` : urlValid && html`<div class="form-fields">
        ${!torrent && html`<${NameField} name=${name} setName=${setName} touched=${nameTouched} ranked=${ranked} error=${nameTouched || destination?.name_error ? nameProblem : null}
          inputRef=${nameRef} onEnter=${submit} />`}
        <${DirectoryField} value=${directoryValue} overridden=${overridden} setDirectory=${setDirectory}
          resetDirectory=${() => setDirectoryValue(null)} directories=${directories.directories || []}
          destination=${destination} onEnter=${submit} />
        ${!torrent && html`<${BatchField} value=${batch} setValue=${setBatch} error=${batchError} />`}
      </div>`}
    </div>
    ${watching && html`<${Monitor} remote=${remote} onError=${setFailure} />`}

    ${!watching && html`<footer class="dialog-foot">
      ${urlValid && fullPath && conn.state === "ok"
        ? html`<div class=${`destination ${destinationStale ? "stale" : ""}`} title=${fullPath}>
            <${Icon} name="download" size=${12} /><span class="path mono"><bdi>${fullPath}</bdi></span></div>`
        : conn.state === "checking" || !urlValid
          ? html`<div class="destination muted">${conn.state === "checking" ? "Connecting…" : "Paste a link to start"}</div>`
          : null}
      <div class="row">
        <button class="btn btn-ghost" type="button" onClick=${closeDialog}>Cancel <${Kbd}>Esc</${Kbd}></button>
        <button class="btn btn-primary" type="submit" disabled=${!ready}>
          <${Icon} name="download" /> Download <${Kbd}>↵</${Kbd}>
        </button>
      </div>
    </footer>`}
  </form>`;
}

render(html`<${App} />`, document.getElementById("app"));
if (IN_WINDOW) fitWindowToContent();
