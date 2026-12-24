import {
  ClickHints, RateLimit, RequestLog, StreamLog, baseName, decide, knownSize, menuTarget, refererFor, siteExcluded, videoPage, webUrl,
} from './lib/rules.js';
import { ADD_TIMEOUT, request } from './lib/native.js';
import { loadSettings, makeItem, openPicker, sendLinks } from './lib/browser.js';

const requests = new RequestLog();
const hints = new ClickHints();
const pageLimit = new RateLimit(10, 10_000);

// ---- What the network says about a download -------------------------------------------------

// Observing only. "other" covers links with a download attribute and the browser's own saves.
const seen = {
  urls: ['http://*/*', 'https://*/*'],
  types: ['main_frame', 'sub_frame', 'other'],
};
chrome.webRequest.onHeadersReceived.addListener((d) => { requests.note(d); }, seen, ['responseHeaders']);
// The browser's own redirects, such as http to https, have no answer from a server to see above.
chrome.webRequest.onBeforeRedirect.addListener((d) => { requests.note(d); }, seen);

// ---- Playlists players ask for --------------------------------------------------------------

// Kept in memory only (session storage), so that a stopped worker does not forget them. The
// events wait for the saved list and are then handled in order.
let streams;
let streamWork = chrome.storage.session.get('streams').then(
  (r) => { streams = new StreamLog(r.streams); },
  () => { streams = new StreamLog(); },
);
function changeStreams(change) {
  streamWork = streamWork.then(async () => {
    if (change(streams)) await chrome.storage.session.set({ streams: streams.toJSON() });
  }).catch(() => {});
}
// Firefox names no document, so there a frame stands for the page in it.
const frameKey = (tabId, frameId) => `frame:${tabId}:${frameId}`;
chrome.webRequest.onResponseStarted.addListener(
  (d) => { changeStreams((s) => s.note(d.documentId ? d : { ...d, documentId: frameKey(d.tabId, d.frameId) })); },
  { urls: ['http://*/*.m3u8*', 'https://*/*.m3u8*', 'http://*/*.mpd*', 'https://*/*.mpd*'] },
);
chrome.tabs.onUpdated.addListener((tabId, info) => {
  if (info.url) changeStreams((s) => s.moved(tabId, info.url));
});
chrome.tabs.onRemoved.addListener((tabId) => { changeStreams((s) => s.drop(tabId)); });

// ---- Taking over ----------------------------------------------------------------------------

// Download ids and a stage, nothing else. Survives a stopped worker, not a closed browser.
const stageKey = (id) => `dl:${id}`;
const setStage = (id, stage) => chrome.storage.session.set({ [stageKey(id)]: stage });
const clearStage = (id) => chrome.storage.session.remove(stageKey(id));

/** True once the browser has nothing left of it. */
async function removeFromBrowser(id) {
  const [now] = await chrome.downloads.search({ id });
  // A finished file is the user's; leave it alone.
  if (!now) return true;
  if (now.state === 'complete') return false;
  await chrome.downloads.cancel(id).catch(() => {});
  const erased = await chrome.downloads.erase({ id }).catch(() => []);
  return erased.includes(id);
}

/** Resolves to true if the download is gone from the browser; otherwise the browser must go on. */
async function takeOver(item, record, hint) {
  const started = Date.now();
  const settings = await loadSettings();
  if (!decide(item, record, hint, settings).take) return false;
  const url = webUrl(item.url);
  const finalUrl = webUrl(item.finalUrl) ?? url;

  // One attempt per download, also when the user resumes it later or the worker restarts.
  const key = stageKey(item.id);
  if ((await chrome.storage.session.get(key))[key]) return false;
  await setStage(item.id, 'sending');

  let topUrl;
  if (record.type === 'sub_frame' && record.tabId >= 0) {
    topUrl = (await chrome.tabs.get(record.tabId).catch(() => null))?.url;
  }
  const entry = await makeItem(url, {
    finalUrl,
    tabId: record.tabId,
    incognito: item.incognito,
    topUrl,
    // Firefox gives the whole address of the page, whatever would have been sent.
    referer: (webUrl(item.referrer) && refererFor(item.referrer, url)) || undefined,
    fileName: baseName(item.filename) || undefined,
    mime: item.mime || undefined,
    size: knownSize(item) ?? undefined,
  });

  if (!entry) return false;

  const accepted = async () => {
    await setStage(item.id, 'accepted');
    const gone = await removeFromBrowser(item.id);
    await clearStage(item.id);
    return gone;
  };
  const reply = await request({ type: 'add', items: [entry] }, {
    timeout: Math.max(1000, ADD_TIMEOUT - (Date.now() - started)),
    // The browser already went on. If it is not done yet, stop it so there is only one copy.
    onLate: () => { accepted().catch(() => {}); },
  });
  if (reply.ok) {
    warn('').catch(() => {});
    return accepted();
  }
  await setStage(item.id, 'browser');
  if (reply.error !== 'refused') warn(reply.error).catch(() => {});
  return false;
}

// Chromium asks add-ons for a file name before a download goes on, which holds it. Firefox has
// nothing like that: there a download has already started when the add-on hears of it.
const HOLDS = Boolean(chrome.downloads.onDeterminingFilename);

if (HOLDS) {
  chrome.downloads.onDeterminingFilename.addListener((item, suggest) => {
    // Returning nothing lets the browser carry on at once.
    if (item.byExtensionId || !webUrl(item.url)) return undefined;
    const record = requests.find(item.url, item.finalUrl);
    const hint = hints.find(item, record);
    // Until suggest() is called the download cannot finish, show a "Save as" window or appear as a
    // file. If this worker is stopped, Chrome carries on by itself, within 15 seconds at the latest.
    takeOver(item, record, hint).catch(() => false).then((gone) => { if (!gone) suggest(); });
    return true;
  });
} else {
  chrome.downloads.onCreated.addListener((item) => { takeStarted(item).catch(() => {}); });
}

/** Firefox: the download is paused while the app is asked, so that a file is not there twice. */
async function takeStarted(item) {
  if (item.byExtensionId || !webUrl(item.url)) return;
  // Firefox tells of a download a moment before it tells of the answer that started it. It does
  // not say where a redirect ended.
  let record = null;
  for (let i = 0; i < 60 && !record; i += 1) {
    record = requests.findEither(item.url);
    if (!record) await new Promise((r) => { setTimeout(r, 25); });
  }
  const hint = hints.find(item, record);
  if (!decide(item, record, hint, await loadSettings()).take) return;
  // Not while the app is known to be away: every download would stop for nothing.
  const { problem } = await chrome.storage.session.get('problem');
  let paused = false;
  if (!problem) {
    paused = await chrome.downloads.pause(item.id).then(() => true, () => false);
    const [now] = await chrome.downloads.search({ id: item.id });
    // Finished before it could be paused: a file that small needs no help.
    if (!now || now.state === 'complete') return;
  }
  const gone = await takeOver(item, record, hint).catch(() => false);
  if (!gone && paused) await goOn(item);
}

/** Lets Firefox finish a download that was paused for the app. */
async function goOn(item) {
  if (await chrome.downloads.resume(item.id).then(() => true, () => false)) return;
  const [now] = await chrome.downloads.search({ id: item.id });
  if (!now || now.state === 'complete') return;
  // The server cannot continue a file, so Firefox starts it again. Being the add-on's own
  // download, it is never taken over.
  await chrome.downloads.cancel(item.id).catch(() => {});
  await chrome.downloads.erase({ id: item.id }).catch(() => {});
  const referer = webUrl(item.referrer);
  await chrome.downloads.download({
    url: item.url,
    saveAs: false,
    incognito: Boolean(item.incognito),
    ...(referer ? { headers: [{ name: 'Referer', value: referer }] } : {}),
    ...(item.cookieStoreId ? { cookieStoreId: item.cookieStoreId } : {}),
  }).catch(() => {});
}

// If the worker was stopped between the app's ok and the cancel, finish that now. An attempt with
// an unknown result is left to the browser: a file twice is better than none.
(async () => {
  const all = await chrome.storage.session.get(null);
  for (const [key, stage] of Object.entries(all)) {
    if (!key.startsWith('dl:')) continue;
    const id = Number(key.slice(3));
    if (stage === 'accepted') {
      await removeFromBrowser(id);
      await clearStage(id);
    } else if (stage === 'sending' && !HOLDS) {
      // Paused by takeStarted, which never got to its end.
      await chrome.downloads.resume(id).catch(() => {});
      await setStage(id, 'browser');
    }
  }
})().catch(() => {});

chrome.downloads.onErased.addListener((id) => { clearStage(id); });

// ---- Toolbar badge --------------------------------------------------------------------------

async function warn(error) {
  await chrome.storage.session.set({ problem: error });
  await paintBadge();
}

async function paintBadge() {
  const { enabled } = await loadSettings();
  const { problem } = await chrome.storage.session.get('problem');
  await chrome.action.setBadgeBackgroundColor({ color: enabled ? '#b3261e' : '#5f6b76' });
  await chrome.action.setBadgeTextColor({ color: '#ffffff' });
  await chrome.action.setBadgeText({ text: enabled ? (problem ? '!' : '') : 'off' });
}

chrome.storage.onChanged.addListener((changes, area) => {
  if ((area === 'local' && changes.settings) || (area === 'session' && changes.problem)) paintBadge();
});
chrome.runtime.onStartup.addListener(() => { paintBadge(); });

// ---- Menu -----------------------------------------------------------------------------------

chrome.runtime.onInstalled.addListener(async () => {
  await chrome.contextMenus.removeAll();
  const web = ['http://*/*', 'https://*/*'];
  chrome.contextMenus.create({
    id: 'one',
    title: 'Download with Tidepull',
    contexts: ['link', 'image', 'audio', 'video'],
    targetUrlPatterns: web,
  });
  chrome.contextMenus.create({
    id: 'all',
    title: 'Download all links with Tidepull...',
    contexts: ['page', 'frame'],
    documentUrlPatterns: web,
  });
  await paintBadge();
});

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  if (info.menuItemId === 'all' && tab) {
    await openPicker(tab, info.frameId ?? 0);
    return;
  }
  if (info.menuItemId !== 'one') return;
  const settings = await loadSettings();
  const url = menuTarget(info, settings.types);
  if (!url) return;
  const reply = await sendLinks([url], {
    pageUrl: info.frameUrl ?? info.pageUrl,
    topUrl: tab?.url ?? info.pageUrl,
    tabId: tab?.id,
    incognito: tab?.incognito,
    subresource: url === webUrl(info.srcUrl),
  });
  await warn(reply.ok ? '' : reply.error);
  // Nothing visible happened, so show the popup, which explains the problem.
  if (!reply.ok) await chrome.action.openPopup?.().catch(() => {});
});

// ---- Messages from content scripts ----------------------------------------------------------

async function fromPage(message, sender) {
  const url = webUrl(message.url);
  const page = webUrl(sender.url);
  if (message.type === 'hint') {
    if (['bypass', 'force', 'clear'].includes(message.mode)) hints.set(sender.tab.id, message.mode, url);
    return { ok: true };
  }
  if (message.type === 'video') return videoFromPage(message, sender);
  if (message.type !== 'media' && message.type !== 'force') return { ok: false, error: 'bad_request' };
  const settings = await loadSettings();
  if (!url || !page || !settings.enabled || !pageLimit.allow(sender.tab.id)) return { ok: false, error: 'bad_request' };
  const reply = await sendLinks([url], {
    pageUrl: page,
    topUrl: sender.tab.url,
    tabId: sender.tab.id,
    incognito: sender.tab.incognito,
    subresource: message.type === 'media',
  });
  await warn(reply.ok ? '' : reply.error);
  if (!reply.ok && message.type === 'force') {
    // The click was stopped on the page, so the browser has to do it. Being our own download,
    // it is never taken over again.
    await chrome.downloads.download({ url });
  }
  return { ok: reply.ok, error: reply.error };
}

/** The page only says "this one": which page it is comes from the browser, except on YouTube, where
 * a preview is another video of the same site. */
async function videoFromPage(message, sender) {
  const settings = await loadSettings();
  if (!settings.enabled || !settings.mediaButton || !pageLimit.allow(sender.tab.id)
    || siteExcluded([sender.url, sender.tab.url], settings.excludedSites)) return { ok: false, error: 'bad_request' };
  await streamWork;
  const page = videoPage({
    sender: sender.url,
    claimed: message.url,
    title: message.title,
    streams: streams.ofDocument(sender.documentId ?? frameKey(sender.tab.id, sender.frameId), message.marks),
    userAgent: navigator.userAgent,
  });
  if (!page) return { ok: false, error: 'bad_request' };
  const reply = await request({ type: 'video', page });
  await warn(reply.ok ? '' : reply.error);
  return { ok: reply.ok, error: reply.error };
}

chrome.runtime.onMessage.addListener((message, sender, respond) => {
  if (sender.id !== chrome.runtime.id || !sender.tab || typeof sender.tab.id !== 'number') return false;
  if (!message || typeof message !== 'object' || typeof message.type !== 'string') return false;
  if (!webUrl(sender.url)) return false;
  fromPage(message, sender).then(respond, () => respond({ ok: false, error: 'host_failed' }));
  return true;
});
