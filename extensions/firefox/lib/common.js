// Shared by the background script, the download dialog, and the settings
// page: stored remotes and preferences, the AriaTUI API client, and the
// filename heuristics.

export const DEFAULT_BASE_URL = "http://127.0.0.1:39123";
const REMOTES_KEY = "remotes";
const PREFS_KEY = "prefs";
const REQUEST_TIMEOUT_MS = 15000;

const DEFAULT_PREFS = {
  default_remote_id: "local",
  notify: true,
  quick_send: false,
};

const LOCAL_REMOTE = {
  id: "local",
  label: "Local",
  base_url: DEFAULT_BASE_URL,
  default_batch: null,
  created_at: 0,
};

/* ---------------- storage ---------------- */

function remoteSort(left, right) {
  return (left.created_at || 0) - (right.created_at || 0);
}

export async function getRemotes() {
  const stored = await browser.storage.local.get(REMOTES_KEY);
  const remotes = Array.isArray(stored[REMOTES_KEY]) ? stored[REMOTES_KEY] : [];
  if (remotes.length === 0) {
    await browser.storage.local.set({ [REMOTES_KEY]: [LOCAL_REMOTE] });
    return [{ ...LOCAL_REMOTE }];
  }
  return remotes.map((remote) => ({ ...LOCAL_REMOTE, ...remote })).sort(remoteSort);
}

async function writeRemotes(remotes) {
  await browser.storage.local.set({ [REMOTES_KEY]: remotes.slice().sort(remoteSort) });
}

export async function getRemote(id) {
  const remotes = await getRemotes();
  return remotes.find((remote) => remote.id === id) || null;
}

export async function getPrefs() {
  const stored = await browser.storage.local.get(PREFS_KEY);
  return { ...DEFAULT_PREFS, ...(stored[PREFS_KEY] || {}) };
}

export async function setPrefs(patch) {
  const next = { ...(await getPrefs()), ...patch };
  await browser.storage.local.set({ [PREFS_KEY]: next });
  return next;
}

/** The remote a new download goes to when nothing else picks one. */
export async function defaultRemote() {
  const [remotes, prefs] = await Promise.all([getRemotes(), getPrefs()]);
  return remotes.find((remote) => remote.id === prefs.default_remote_id) || remotes[0];
}

export function normalizeBaseUrl(input) {
  let value = String(input || "").trim();
  if (!value) throw new Error("Address cannot be empty.");
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(value)) value = `http://${value}`;
  let url;
  try {
    url = new URL(value);
  } catch (_) {
    throw new Error("That doesn't look like an address.");
  }
  if (url.protocol !== "http:" && url.protocol !== "https:") {
    throw new Error("Address must use http or https.");
  }
  return url.origin;
}

export function normalizeBatch(value) {
  if (value === null || value === undefined || String(value).trim() === "") return null;
  const text = String(value).trim();
  if (!/^\d{1,4}$/.test(text)) {
    throw new Error("Batch must be a whole number from 0 to 9999, or blank.");
  }
  return Number(text);
}

export async function saveRemote(input) {
  const remotes = await getRemotes();
  const label = String(input.label || "").trim();
  if (!label) throw new Error("Name cannot be empty.");
  const base_url = normalizeBaseUrl(input.base_url);
  const existing = remotes.find((remote) => remote.id === input.id) || null;
  const next = {
    ...LOCAL_REMOTE,
    ...(existing || {}),
    id: existing ? existing.id : crypto.randomUUID(),
    label,
    base_url,
    default_batch: normalizeBatch(input.default_batch),
    created_at: existing ? existing.created_at : Date.now(),
  };
  await writeRemotes(remotes.filter((remote) => remote.id !== next.id).concat(next));
  return next;
}

export async function deleteRemote(id) {
  const remotes = (await getRemotes()).filter((remote) => remote.id !== id);
  await writeRemotes(remotes.length ? remotes : [LOCAL_REMOTE]);
  const prefs = await getPrefs();
  if (prefs.default_remote_id === id) {
    await setPrefs({ default_remote_id: (remotes[0] || LOCAL_REMOTE).id });
  }
}

/* ---------------- host access ---------------- */

/** Match patterns can't name a port, so access covers every port on the host. */
function originPattern(remote) {
  const url = new URL(remote.base_url);
  return `${url.protocol}//${url.hostname}/*`;
}

async function hasHostAccess(remote) {
  try {
    return await browser.permissions.contains({ origins: [originPattern(remote)] });
  } catch (_) {
    return false;
  }
}

/** Must run straight from a click: Firefox only prompts from user input. */
export function requestHostAccess(remote) {
  return browser.permissions.request({ origins: [originPattern(remote)] });
}

/* ---------------- API client ---------------- */

class ApiError extends Error {
  constructor(kind, message, status = 0) {
    super(message);
    this.kind = kind; // "access" | "forbidden" | "unreachable" | "server"
    this.status = status;
  }
}

/**
 * One JSON request. AriaTUI decides access by where the request comes from
 * (this machine, the tailnet, or a trusted network), so no credentials are sent.
 */
async function api(remote, path, body) {
  if (!(await hasHostAccess(remote))) {
    throw new ApiError("access", `Firefox needs permission to talk to ${new URL(remote.base_url).host}.`);
  }
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), REQUEST_TIMEOUT_MS);
  let response;
  try {
    response = await fetch(`${remote.base_url}${path}`, {
      method: body === undefined ? "GET" : "POST",
      headers: body === undefined ? { Accept: "application/json" } : { Accept: "application/json", "Content-Type": "application/json" },
      body: body === undefined ? undefined : JSON.stringify(body),
      credentials: "omit",
      cache: "no-store",
      signal: controller.signal,
    });
  } catch (_) {
    throw new ApiError("unreachable", `Can't reach ${remote.label} at ${remote.base_url}.`);
  } finally {
    clearTimeout(timer);
  }
  const data = await response.json().catch(() => null);
  if (response.ok) return data;
  const message = data?.error?.message;
  if (response.status === 403) {
    throw new ApiError("forbidden", message || `${remote.label} doesn't allow this device.`, 403);
  }
  throw new ApiError("server", message || `${remote.label} answered ${response.status}.`, response.status);
}

export const preview = (remote, type, fields = {}) => api(remote, "/api/preview", { type, ...fields });

/** A daemon request; resolves to its payload. */
export async function request(remote, method, params) {
  const reply = await api(remote, "/api/request?brief=true", params === undefined ? { method } : { method, params });
  return reply.payload;
}

/** The state after one `delta` event (see src/web/stream.rs). */
function mergeDelta(state, delta) {
  const next = { ...state, ...delta };
  for (const [list, key] of [["current_downloads", "gid"], ["history_downloads", "gid"], ["qbt_torrents", "hash"]]) {
    const change = delta[`${list}_delta`];
    if (!change) continue;
    const items = new Map(state[list].map((item) => [item[key], item]));
    for (const item of change.changed) items.set(item[key], { ...items.get(item[key]), ...item });
    next[list] = (change.order || state[list].map((item) => item[key])).map((id) => items.get(id));
    delete next[`${list}_delta`];
  }
  return next;
}

/** Calls `onState` with a remote's state whenever it changes. Returns a stop function. */
export function followState(remote, onState) {
  const controller = new AbortController();
  let state = null;
  const handle = (block) => {
    const field = (name) => block.split("\n").filter((line) => line.startsWith(`${name}:`)).map((line) => line.slice(name.length + 1).trimStart()).join("\n");
    const data = field("data");
    if (!data) return;
    state = field("event") === "delta" ? mergeDelta(state, JSON.parse(data)) : JSON.parse(data);
    onState(state);
  };
  const connect = async () => {
    const response = await fetch(`${remote.base_url}/api/events?delta=true`, { credentials: "omit", cache: "no-store", signal: controller.signal });
    if (!response.ok) throw new Error(`answered ${response.status}`);
    const reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
    let pending = "";
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return;
      const blocks = (pending + value).split("\n\n");
      pending = blocks.pop();
      blocks.forEach(handle);
    }
  };
  (async () => {
    while (!controller.signal.aborted) {
      await connect().catch(() => {});
      await new Promise((resolve) => setTimeout(resolve, 2000));
    }
  })();
  return () => controller.abort();
}

/**
 * A `.torrent` file fetched with this browser's own cookies, as base64. Private
 * trackers only hand theirs to someone who is signed in. Must run from a click.
 */
export async function fetchTorrentHere(url) {
  const { origin } = new URL(url);
  if (!(await browser.permissions.request({ origins: [`${origin}/*`] }))) throw new Error("Firefox wasn't allowed to open that site.");
  const response = await fetch(url, { credentials: "include" });
  if (!response.ok) throw new Error(`The site answered ${response.status}.`);
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (bytes[0] !== 0x64) throw new Error("The site sent a page instead of a torrent. Sign in there and try again.");
  let text = "";
  for (let at = 0; at < bytes.length; at += 0x8000) text += String.fromCharCode(...bytes.subarray(at, at + 0x8000));
  return btoa(text);
}

/** Whose schedule a remote follows (a device id), and the machines it can sync with. */
export async function scheduleSync(remote) {
  const [own, machines] = await Promise.all([api(remote, "/api/schedule"), request(remote, "find_machines")]);
  return { name: own.host_name, follows: own.follows || null, machines: machines.data };
}

/** `{ data }` or `{ error: { kind, message } }`, so results can cross messaging and be awaited twice. */
export function settle(promise) {
  return promise.then(
    (data) => ({ data }),
    (error) => ({ error: { kind: error instanceof ApiError ? error.kind : "server", message: error?.message || String(error) } }),
  );
}

/** Connection status for a remote: `{ kind: "ok", client }` or `{ kind, message }`. */
export async function checkRemote(remote) {
  const result = await settle(api(remote, "/api/whoami"));
  return result.error ? result.error : { kind: "ok", client: result.data };
}

/** "this machine", "tailnet · laptop", "trusted network". */
export function describeClient(client) {
  if (!client) return "";
  if (client.kind === "local") return "this machine";
  if (client.kind === "tailnet") return client.device ? `tailnet · ${client.device}` : "tailnet";
  return "trusted network";
}

/* ---------------- filename heuristics ---------------- */

const GENERIC_NAMES = new Set([
  "download", "downloads", "file", "files", "get", "index", "view", "open", "attachment", "content",
  "raw", "blob", "media", "dl", "fetch", "export", "data", "default", "redirect", "go", "link",
]);

const QUERY_NAME_KEYS = ["filename", "file_name", "file", "name", "fn", "title", "dl", "download", "f"];

const TYPE_EXTENSIONS = {
  "application/pdf": "pdf",
  "application/zip": "zip",
  "application/x-zip-compressed": "zip",
  "application/gzip": "gz",
  "application/x-gzip": "gz",
  "application/x-tar": "tar",
  "application/x-7z-compressed": "7z",
  "application/vnd.rar": "rar",
  "application/x-rar-compressed": "rar",
  "application/x-xz": "xz",
  "application/zstd": "zst",
  "application/x-iso9660-image": "iso",
  "application/x-bittorrent": "torrent",
  "application/vnd.debian.binary-package": "deb",
  "application/x-rpm": "rpm",
  "application/vnd.android.package-archive": "apk",
  "application/x-msdownload": "exe",
  "application/x-apple-diskimage": "dmg",
  "application/json": "json",
  "application/epub+zip": "epub",
  "application/msword": "doc",
  "application/vnd.openxmlformats-officedocument.wordprocessingml.document": "docx",
  "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet": "xlsx",
  "application/vnd.openxmlformats-officedocument.presentationml.presentation": "pptx",
  "text/csv": "csv",
  "text/plain": "txt",
  "image/jpeg": "jpg",
  "image/png": "png",
  "image/gif": "gif",
  "image/webp": "webp",
  "image/avif": "avif",
  "image/svg+xml": "svg",
  "audio/mpeg": "mp3",
  "audio/flac": "flac",
  "audio/ogg": "ogg",
  "audio/wav": "wav",
  "video/mp4": "mp4",
  "video/webm": "webm",
  "video/x-matroska": "mkv",
  "video/quicktime": "mov",
};

const EXTENSION_RE = /\.([a-z0-9]{1,5})(\.(gz|xz|bz2|zst|lz|lz4))?$/i;

export function splitExtension(name) {
  const match = name.match(EXTENSION_RE);
  if (!match || match.index === 0) return [name, ""];
  return [name.slice(0, match.index), name.slice(match.index)];
}

function hasExtension(name) {
  const [, extension] = splitExtension(name);
  return !!extension && !/^\.\d+$/.test(extension);
}

function safeDecode(value) {
  try {
    return decodeURIComponent(value.replace(/\+/g, " "));
  } catch (_) {
    return value;
  }
}

/** Makes any candidate safe to save: one path segment, no control characters. */
function sanitizeFilename(value) {
  let name = String(value || "")
    .replace(/[\u0000-\u001f\u007f]/g, "")
    .replace(/[\\/]+/g, "-")
    .replace(/^["'\s]+|["'\s]+$/g, "")
    .replace(/\s+/g, " ")
    .trim();
  if (name === "." || name === "..") name = "";
  if (name.length > 240) {
    const [stem, extension] = splitExtension(name);
    name = stem.slice(0, 240 - extension.length) + extension;
  }
  return name;
}

/** Validation the server will also apply, checked here for instant feedback. */
export function filenameError(name) {
  const trimmed = name.trim();
  if (!trimmed) return "Name the file.";
  if (trimmed === "." || trimmed === "..") return "That isn't a file name.";
  if (/[\\/\0]/.test(trimmed)) return "File names can't contain slashes.";
  return null;
}

function contentDispositionName(value) {
  const star = value.match(/filename\*\s*=\s*(?:[\w-]+)?'[^']*'([^;]+)/i);
  if (star) return safeDecode(star[1].trim().replace(/^"|"$/g, ""));
  const plain = value.match(/filename\s*=\s*("([^"]*)"|[^;]+)/i);
  return plain ? (plain[2] ?? plain[1]).trim() : null;
}

function isGeneric(name) {
  const [stem] = splitExtension(name.toLowerCase());
  return GENERIC_NAMES.has(stem) || /^[0-9a-f-]{16,}$/.test(stem) || stem.length < 2;
}

/** "Download Ubuntu 24.04 (5.8 GB)" → "Ubuntu 24.04". */
function cleanLinkText(value) {
  return String(value || "")
    .replace(/\s+/g, " ")
    .trim()
    .replace(/^(download|get|grab|save|install)(\s+(now|here|the|a|an|this|file))*[\s:–-]+/i, "")
    .replace(/\s*[([]\s*[\d.,]+\s*[kmgt]?i?b\s*[)\]]\s*$/i, "")
    .replace(/^(here|click here|link|this)$/i, "")
    .trim();
}

/** Candidates the extension can read from the link alone, before any request. */
function localCandidates({ url, linkText }) {
  const found = [];
  let parsed = null;
  try {
    parsed = new URL(url);
  } catch (_) {}

  if (parsed && parsed.protocol === "magnet:") {
    const dn = parsed.searchParams.get("dn");
    if (dn) found.push({ name: dn, source: "torrent name", score: 90 });
    return found;
  }

  if (parsed) {
    for (const [key, value] of parsed.searchParams) {
      const lower = key.toLowerCase();
      if (lower === "response-content-disposition" || lower === "rscd") {
        const name = contentDispositionName(value);
        if (name) found.push({ name, source: "link", score: 92 });
      } else if (QUERY_NAME_KEYS.includes(lower) && value && hasExtension(value)) {
        found.push({ name: safeDecode(value).split(/[\\/]/).pop(), source: "link", score: 84 });
      }
    }
    const segments = parsed.pathname.split("/").filter(Boolean);
    // "download.php" names the script serving the file, not the file.
    const last = segments.length ? safeDecode(segments[segments.length - 1]).replace(/\.(php\d?|aspx?|jsp|cgi|pl|do|action)$/i, "") : "";
    if (last) {
      const score = isGeneric(last) ? 8 : hasExtension(last) ? 72 : 30;
      found.push({ name: last, source: "address", score });
    }
  }

  const text = cleanLinkText(linkText);
  if (text && text.length <= 200 && !/^https?:\/\//i.test(text)) {
    if (hasExtension(text) && !/\s{2,}/.test(text)) {
      found.push({ name: text, source: "link text", score: 66 });
    } else if (text.length >= 3 && text.split(/\s+/).length <= 12) {
      found.push({ name: text, source: "link text", score: 24, needsExtension: true });
    }
  }
  return found;
}

/**
 * Ranks every filename the link, its text, and the server's candidates
 * suggest. The first entry is the best guess; the rest are alternatives.
 */
export function rankFilenames({ url, linkText, resolved }) {
  const found = localCandidates({ url, linkText });
  for (const { name, source } of resolved?.candidates || []) {
    if (source === "server") found.push({ name, source: "server", score: 100 });
    else if (source === "magnet") found.push({ name, source: "torrent name", score: 90 });
    else if (source === "redirect") found.push({ name: safeDecode(name), source: "redirect", score: isGeneric(name) ? 10 : hasExtension(name) ? 80 : 34 });
    else found.push({ name: safeDecode(name), source: "address", score: isGeneric(name) ? 8 : hasExtension(name) ? 72 : 30 });
  }

  // A content type fills in a missing extension: "Annual report" → "Annual report.pdf".
  const typeExtension = TYPE_EXTENSIONS[String(resolved?.content_type || "").split(";")[0].trim().toLowerCase()];
  const known = found.find((entry) => hasExtension(entry.name) && entry.score >= 60);
  const fallbackExtension = typeExtension ? `.${typeExtension}` : known ? splitExtension(known.name)[1] : "";

  const ranked = [];
  const seen = new Set();
  for (const entry of found) {
    let name = sanitizeFilename(entry.name);
    let score = entry.score;
    if (!name) continue;
    if (!hasExtension(name) && fallbackExtension) {
      name = `${name}${fallbackExtension}`;
      score += entry.needsExtension ? 34 : 10;
    } else if (entry.needsExtension) {
      // Descriptive text still beats a generic address like "/get?id=5".
      score = 20;
    }
    if (typeExtension && hasExtension(name) && splitExtension(name)[1].toLowerCase().endsWith(typeExtension)) score += 4;
    const key = name.toLowerCase();
    if (seen.has(key)) {
      const existing = ranked.find((item) => item.name.toLowerCase() === key);
      if (existing && score > existing.score) Object.assign(existing, { score, source: entry.source });
      continue;
    }
    seen.add(key);
    ranked.push({ name, source: entry.source, score });
  }
  ranked.sort((a, b) => b.score - a.score);
  if (ranked.length === 0) ranked.push({ name: `download${fallbackExtension}`, source: "fallback", score: 0 });
  return ranked;
}

/* ---------------- formatting ---------------- */

export function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value >= 100 || unit === 0 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

export function shortUrl(url) {
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "magnet:") return "magnet link";
    return `${parsed.host}${parsed.pathname === "/" ? "" : safeDecode(parsed.pathname)}`;
  } catch (_) {
    return url;
  }
}

export function isDownloadableUrl(url) {
  return /^(https?|ftp|sftp|magnet):/i.test(String(url || "").trim());
}
