import { getPrefs, getRemote, getRemotes, defaultRemote, preview, rankFilenames, request, settle } from "./lib/common.js";

const MENU_ROOT = "ariatui";
const MENU_REMOTE = "ariatui:remote:";
const MENU_SETTINGS = "ariatui:settings";
const DIALOG_WIDTH = 460;
const DIALOG_HEIGHT = 500;

/**
 * Dialog sessions: the link that was clicked, plus the server lookups started
 * the moment it was clicked so they finish while the window is still opening.
 */
const sessions = new Map();
const notificationTargets = new Map();

function reportError(error) {
  console.error("AriaTUI:", error);
}

/* ---------------- context menu ---------------- */

let menuWork = Promise.resolve();

function rebuildMenus() {
  menuWork = menuWork.then(buildMenus).catch(reportError);
  return menuWork;
}

async function buildMenus() {
  const remotes = await getRemotes();
  const contexts = ["link", "image", "video", "audio"];
  await browser.contextMenus.removeAll();
  if (remotes.length === 1) {
    browser.contextMenus.create({
      id: `${MENU_REMOTE}${remotes[0].id}`,
      title: "Download with &AriaTUI",
      contexts,
      icons: { 16: "icons/ariatui-48.svg" },
    });
  } else {
    browser.contextMenus.create({
      id: MENU_ROOT,
      title: "Download with &AriaTUI",
      contexts,
      icons: { 16: "icons/ariatui-48.svg" },
    });
    for (const remote of remotes) {
      browser.contextMenus.create({
        id: `${MENU_REMOTE}${remote.id}`,
        parentId: MENU_ROOT,
        title: remote.label,
        contexts,
      });
    }
  }
  browser.contextMenus.create({
    id: MENU_SETTINGS,
    title: "AriaTUI settings",
    contexts: ["action"],
  });
}

/* ---------------- sessions ---------------- */

/** Starts the lookups a dialog needs, keyed by remote so switching reuses them. */
function prefetch(session, remote) {
  if (!session.prefetched.has(remote.id)) {
    session.prefetched.set(remote.id, {
      link: settle(preview(remote, "link", { url: session.url })),
      directories: settle(preview(remote, "directories")),
    });
  }
  return session.prefetched.get(remote.id);
}

function createSession(fields) {
  const session = {
    id: crypto.randomUUID(),
    url: fields.url,
    linkText: fields.linkText || "",
    pageTitle: fields.pageTitle || "",
    remoteId: fields.remoteId,
    draft: fields.draft || null,
    error: fields.error || null,
    prefetched: new Map(),
    windowId: null,
  };
  sessions.set(session.id, session);
  return session;
}

async function openDialog(session) {
  const geometry = { width: DIALOG_WIDTH, height: DIALOG_HEIGHT };
  try {
    const anchor = await browser.windows.getLastFocused();
    if (anchor && anchor.width) {
      geometry.left = Math.max(0, anchor.left + Math.round((anchor.width - DIALOG_WIDTH) / 2));
      geometry.top = Math.max(0, anchor.top + Math.round((anchor.height - DIALOG_HEIGHT) / 3));
    }
  } catch (_) {}
  const created = await browser.windows.create({
    type: "popup",
    url: browser.runtime.getURL(`popup.html?session=${session.id}`),
    ...geometry,
  });
  session.windowId = created.id;
}

browser.windows.onRemoved.addListener((windowId) => {
  for (const [id, session] of sessions) {
    if (session.windowId === windowId) sessions.delete(id);
  }
});

/* ---------------- queueing ---------------- */

async function notify(title, message, target) {
  const prefs = await getPrefs();
  if (!prefs.notify) return;
  const id = await browser.notifications.create({
    type: "basic",
    iconUrl: browser.runtime.getURL("icons/ariatui-96.svg"),
    title,
    message,
  });
  if (target) notificationTargets.set(id, target);
}

/**
 * Queues a download after its dialog has already closed. A failure reopens
 * the dialog exactly as it was, with the reason shown.
 */
async function runJob(job) {
  const remote = await getRemote(job.remoteId);
  try {
    if (!remote) throw new Error("That AriaTUI remote no longer exists.");
    const { data } = await request(remote, "add_download", {
      url: job.torrentFile ? "" : job.url,
      filename: job.filename ?? undefined,
      batch: job.batch ?? undefined,
      directory: job.directory ?? undefined,
      paused: job.paused || undefined,
      torrent_file: job.torrentFile ?? undefined,
      torrent: job.torrent ?? undefined,
    });
    notify(data.created ? `Queued ${data.name}` : `Already there: ${data.name}`, `${remote.label} → ${data.directory}`, `${remote.base_url}/${data.gid.startsWith("qbt:") ? "torrents" : "current"}`).catch(reportError);
  } catch (error) {
    reportError(error);
    const session = createSession({
      url: job.url,
      linkText: job.linkText,
      pageTitle: job.pageTitle,
      remoteId: job.remoteId,
      draft: job.draft,
      error: `Couldn't queue the download: ${error?.message || String(error)}`,
    });
    if (remote) prefetch(session, remote);
    await openDialog(session);
  }
}

/**
 * Queues straight from the menu with the best guessed name, no dialog. The
 * dialog opens instead when the remote needs attention or rejects the link.
 */
async function quickSend(remote, fields) {
  const link = await settle(preview(remote, "link", { url: fields.url }));
  if ((link.error && link.error.kind !== "server") || link.data?.ok === false) {
    const session = createSession({ ...fields, remoteId: remote.id });
    prefetch(session, remote);
    return openDialog(session);
  }
  const resolved = link.data?.resolved;
  const torrent = resolved?.kind === "magnet" || resolved?.kind === "torrent";
  const [best] = rankFilenames({ url: fields.url, linkText: fields.linkText, resolved });
  return runJob({
    ...fields,
    remoteId: remote.id,
    filename: torrent ? null : best.name,
    batch: torrent ? null : remote.default_batch,
    directory: null,
  });
}

/* ---------------- events ---------------- */

browser.contextMenus.onClicked.addListener((info, tab) => {
  const menuId = String(info.menuItemId);
  if (menuId === MENU_SETTINGS) {
    void browser.runtime.openOptionsPage();
    return;
  }
  if (!menuId.startsWith(MENU_REMOTE)) return;
  const url = info.linkUrl || info.srcUrl;
  if (!url) return;
  const fields = {
    url,
    linkText: info.linkUrl ? info.linkText : "",
    pageTitle: tab?.title || "",
  };
  void (async () => {
    const remote = await getRemote(menuId.slice(MENU_REMOTE.length)) || await defaultRemote();
    const prefs = await getPrefs();
    if (prefs.quick_send) return quickSend(remote, fields);
    const session = createSession({ ...fields, remoteId: remote.id });
    prefetch(session, remote);
    return openDialog(session);
  })().catch(reportError);
});

browser.notifications.onClicked.addListener((id) => {
  const target = notificationTargets.get(id);
  notificationTargets.delete(id);
  if (target) void browser.tabs.create({ url: target });
});

browser.notifications.onClosed.addListener((id) => notificationTargets.delete(id));

browser.runtime.onMessage.addListener((message) => {
  switch (message?.type) {
    case "session": {
      const session = sessions.get(message.id);
      if (!session) return Promise.resolve(null);
      const { prefetched, ...plain } = session;
      return Promise.resolve(plain);
    }
    case "prefetched": {
      const session = sessions.get(message.id);
      if (!session) return Promise.resolve(null);
      return getRemote(message.remoteId).then(async (remote) => {
        if (!remote) return null;
        const lookups = prefetch(session, remote);
        return { link: await lookups.link, directories: await lookups.directories };
      });
    }
    case "refresh": {
      // The remote's access changed; stale lookups would show the old state.
      for (const session of sessions.values()) session.prefetched.delete(message.remoteId);
      return Promise.resolve(true);
    }
    case "submit":
      void runJob(message.job);
      return Promise.resolve(true);
    default:
      return undefined;
  }
});

browser.storage.onChanged.addListener((changes, area) => {
  if (area === "local" && changes.remotes) void rebuildMenus();
});

browser.runtime.onInstalled.addListener(() => void rebuildMenus());
browser.runtime.onStartup.addListener(() => void rebuildMenus());
void rebuildMenus();
