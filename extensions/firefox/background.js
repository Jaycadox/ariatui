import {
  ApiError, action, getPrefs, getRemote, getRemotes, defaultRemote, preview, rankFilenames,
} from "./lib/common.js";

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

function settle(promise) {
  return promise.then(
    (data) => ({ data }),
    (error) => ({
      error: {
        kind: error instanceof ApiError ? error.kind : "server",
        message: error?.message || String(error),
      },
    }),
  );
}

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
    const reply = await action(remote, "add", {
      url: job.url,
      filename: job.filename ?? undefined,
      batch: job.batch ?? undefined,
      directory: job.directory ?? undefined,
    });
    if (reply?.result?.needs_filename) throw new Error("AriaTUI needs a file name for this link.");
    const name = reply?.result?.queued || job.filename || "Download";
    const where = job.destinationLabel ? ` → ${job.destinationLabel}` : "";
    notify(`Queued ${name}`, `${remote.label}${where}`, remote.base_url).catch(reportError);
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

/** Queues straight from the menu with the best guessed name, no dialog. */
async function quickSend(remote, fields) {
  const link = await settle(preview(remote, "link", { url: fields.url }));
  if (link.error && link.error.kind !== "server") {
    const session = createSession({ ...fields, remoteId: remote.id });
    prefetch(session, remote);
    return openDialog(session);
  }
  const server = link.data || {};
  const torrent = server.kind === "magnet" || server.kind === "torrent";
  const [best] = rankFilenames({ url: fields.url, linkText: fields.linkText, server });
  return runJob({
    ...fields,
    remoteId: remote.id,
    filename: torrent ? null : best.name,
    batch: remote.default_batch,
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
  if (target) void browser.tabs.create({ url: `${target}/current` });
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
    case "forget": {
      // A remote's credentials changed; stale lookups would show the old state.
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
