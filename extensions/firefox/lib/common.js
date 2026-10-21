// Shared by the background script, the download dialog, and the settings
// page: stored remotes and preferences, the AriaTUI API client, and the
// filename heuristics.

export const DEFAULT_BASE_URL = "http://127.0.0.1:39123";
const REMOTES_KEY = "remotes";
const PREFS_KEY = "prefs";
const AUTH_COOKIE = "ariatui_auth";
const REQUEST_TIMEOUT_MS = 15000;

export const DEFAULT_PREFS = {
  default_remote_id: "local",
  notify: true,
  quick_send: false,
};

const LOCAL_REMOTE = {
  id: "local",
  label: "Local",
  base_url: DEFAULT_BASE_URL,
  default_batch: null,
  token: null,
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
  // A token belongs to the server that issued it.
  if (existing && existing.base_url !== base_url) next.token = null;
  await writeRemotes(remotes.filter((remote) => remote.id !== next.id).concat(next));
  return next;
}

export async function updateRemote(id, patch) {
  const remotes = await getRemotes();
  await writeRemotes(remotes.map((remote) => (remote.id === id ? { ...remote, ...patch } : remote)));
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
export function originPattern(remote) {
  const url = new URL(remote.base_url);
  return `${url.protocol}//${url.hostname}/*`;
}

export async function hasHostAccess(remote) {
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

export class ApiError extends Error {
  constructor(kind, message, status = 0) {
    super(message);
    this.kind = kind; // "access" | "auth" | "unreachable" | "server"
    this.status = status;
  }
}

/**
 * The browser's own web UI session cookie, if this browser is signed into
 * the remote. The cookie value is the same token the API accepts.
 */
async function cookieToken(remote) {
  const query = { url: `${remote.base_url}/`, name: AUTH_COOKIE };
  let stores = [{ id: undefined }];
  try {
    stores = await browser.cookies.getAllCookieStores();
  } catch (_) {}
  for (const store of stores) {
    const scoped = store.id ? { ...query, storeId: store.id } : query;
    let cookies = [];
    try {
      // `firstPartyDomain: null` keeps this working with first-party isolation
      // (LibreWolf, resistFingerprinting); plain Firefox rejects it on older builds.
      cookies = await browser.cookies.getAll({ ...scoped, firstPartyDomain: null });
    } catch (_) {
      try {
        cookies = await browser.cookies.getAll(scoped);
      } catch (_) {}
    }
    const found = cookies.find((cookie) => cookie.value);
    if (found) return found.value;
  }
  return null;
}

/** Tokens to try, best first: the extension's own pairing, then the browser session. */
async function candidateTokens(remote) {
  const tokens = [];
  if (remote.token) tokens.push(remote.token);
  const cookie = await cookieToken(remote).catch(() => null);
  if (cookie && cookie !== remote.token) tokens.push(cookie);
  return tokens;
}

const workingToken = new Map();

async function rawFetch(remote, path, { method = "GET", body, token, signal } = {}) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), REQUEST_TIMEOUT_MS);
  signal?.addEventListener("abort", () => controller.abort(), { once: true });
  const headers = { Accept: "application/json" };
  if (body !== undefined) headers["Content-Type"] = "application/json";
  if (token) headers.Authorization = `Bearer ${token}`;
  try {
    return await fetch(`${remote.base_url}${path}`, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
      credentials: "omit",
      cache: "no-store",
      signal: controller.signal,
    });
  } catch (error) {
    if (signal?.aborted) throw error;
    throw new ApiError("unreachable", `Can't reach ${remote.label} at ${remote.base_url}.`);
  } finally {
    clearTimeout(timer);
  }
}

/** One authenticated JSON request, trying each known token. */
export async function api(remote, path, options = {}) {
  if (!(await hasHostAccess(remote))) {
    throw new ApiError("access", `Firefox needs permission to talk to ${new URL(remote.base_url).host}.`);
  }
  // The token that worked last time goes first, skipping the cookie lookup,
  // unless it was a pairing token the user has since forgotten.
  let cached = workingToken.get(remote.id);
  if (cached && cached.paired && cached.token !== remote.token) {
    workingToken.delete(remote.id);
    cached = null;
  }
  cached = cached?.token;
  let response = cached ? await rawFetch(remote, path, { ...options, token: cached }) : null;
  if (!response || response.status === 401) {
    workingToken.delete(remote.id);
    const tokens = (await candidateTokens(remote)).filter((token) => token !== cached);
    for (const token of tokens.length ? tokens : [null]) {
      response = await rawFetch(remote, path, { ...options, token });
      if (response.status !== 401) {
        if (token) workingToken.set(remote.id, { token, paired: token === remote.token });
        break;
      }
    }
  }
  if (response.status === 401) {
    throw new ApiError("auth", `Not signed in to ${remote.label}.`, 401);
  }
  if (response.status === 204) return null;
  let data = null;
  try {
    data = await response.json();
  } catch (_) {}
  if (!response.ok) {
    throw new ApiError("server", data?.error || `${remote.label} answered ${response.status}.`, response.status);
  }
  return data;
}

export const preview = (remote, type, body = {}, options = {}) =>
  api(remote, "/api/ui/preview", { method: "POST", body: { type, ...body }, ...options });

export const action = (remote, type, body = {}) =>
  api(remote, "/api/ui/action", { method: "POST", body: { type, ...body } });

/** "ok" | "auth" | "access" | "unreachable", for status dots. */
export async function checkRemote(remote) {
  try {
    await api(remote, "/api/session");
    return "ok";
  } catch (error) {
    return error instanceof ApiError ? error.kind : "unreachable";
  }
}

/* ---------------- pairing ---------------- */

/**
 * Asks the remote for a PIN and resolves once someone approves it in the
 * terminal UI or web UI. `onPin` receives `{ pin, expiresAt }`.
 */
export async function pair(remote, { onPin, signal }) {
  if (!(await hasHostAccess(remote))) {
    throw new ApiError("access", `Firefox needs permission to talk to ${new URL(remote.base_url).host}.`);
  }
  for (;;) {
    const created = await rawFetch(remote, "/api/pairings", { method: "POST", signal });
    if (!created.ok) throw new ApiError("server", `${remote.label} refused to pair (${created.status}).`);
    const { request_id, pin, expires_in_secs } = await created.json();
    onPin({ pin, expiresAt: Date.now() + expires_in_secs * 1000 });
    for (;;) {
      await sleep(1000, signal);
      let status;
      try {
        const response = await rawFetch(remote, `/api/pairings/${encodeURIComponent(request_id)}`, { signal });
        status = await response.json();
      } catch (error) {
        if (signal?.aborted) throw error;
        continue;
      }
      if (status.status === "approved") {
        await updateRemote(remote.id, { token: status.auth_token });
        workingToken.set(remote.id, { token: status.auth_token, paired: true });
        return status.auth_token;
      }
      if (status.status === "expired") break;
    }
  }
}

/** Revokes the extension's own session on the remote and drops it locally. */
export async function forgetPairing(remote) {
  if (remote.token) {
    await rawFetch(remote, "/api/session", { method: "DELETE", token: remote.token }).catch(() => {});
  }
  workingToken.delete(remote.id);
  await updateRemote(remote.id, { token: null });
}

function sleep(ms, signal) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(resolve, ms);
    signal?.addEventListener("abort", () => {
      clearTimeout(timer);
      reject(new DOMException("Aborted", "AbortError"));
    }, { once: true });
  });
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
export function sanitizeFilename(value) {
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
 * Ranks every filename the link, the page, and the server suggest. The first
 * entry is the best guess; the rest are alternatives worth offering.
 */
export function rankFilenames({ url, linkText, server }) {
  const found = localCandidates({ url, linkText });
  if (server) {
    if (server.remote_filename) found.push({ name: server.remote_filename, source: "server", score: 100 });
    if (server.redirect_filename) {
      const name = server.redirect_filename;
      found.push({ name: safeDecode(name), source: "redirect", score: isGeneric(name) ? 10 : hasExtension(name) ? 80 : 34 });
    }
  }

  // A content type fills in a missing extension: "Annual report" → "Annual report.pdf".
  const typeExtension = TYPE_EXTENSIONS[String(server?.content_type || "").split(";")[0].trim().toLowerCase()];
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
