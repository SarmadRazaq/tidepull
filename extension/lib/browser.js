// Shared by the service worker and the add-on's own pages.
import { cleanItem, cleanLinks, cookieHeader, normaliseSettings, refererFor, webUrl, batches } from './rules.js';
import { request } from './native.js';

export async function loadSettings() {
  return normaliseSettings((await chrome.storage.local.get('settings')).settings);
}

export async function saveSettings(change) {
  const settings = normaliseSettings({ ...(await loadSettings()), ...change });
  await chrome.storage.local.set({ settings });
  return settings;
}

/** The cookie store of the tab that asked, or null when that cannot be told for sure. */
async function storeFor(tabId, incognito) {
  const stores = await chrome.cookies.getAllCookieStores();
  const byTab = stores.find((s) => s.tabIds.includes(tabId));
  if (byTab) return byTab.id;
  // The browsers' fixed names for the normal and the private store.
  const [normal, hidden] = stores.some((s) => s.id.startsWith('firefox-')) ? ['firefox-default', 'firefox-private'] : ['0', '1'];
  const id = incognito ? hidden : normal;
  return incognito && !stores.some((s) => s.id === id) ? null : id;
}

/** Cookies for exactly the given addresses. Values are never logged or stored by the add-on. */
async function cookiesFor(urls, { tabId = -1, incognito = false, topUrl } = {}) {
  const storeId = await storeFor(tabId, incognito);
  if (storeId === null) return [];
  const out = [];
  for (const url of new Set(urls)) {
    // An empty partitionKey asks for all partitions as well; cookieHeader picks the right one.
    const found = await chrome.cookies.getAll({ url, storeId, partitionKey: {} });
    const header = cookieHeader(found, url, topUrl ?? url);
    // The app looks for this exact address first, then for the same origin.
    if (header) out.push({ url, header });
  }
  return out;
}

export async function makeItem(url, context = {}) {
  const urls = [url];
  if (context.finalUrl && context.finalUrl !== url) urls.push(context.finalUrl);
  const item = { url, user_agent: navigator.userAgent };
  if (context.referer) item.referer = context.referer;
  if (context.fileName) item.file_name = context.fileName;
  if (context.mime) item.mime = context.mime;
  if (context.size) item.size = context.size;
  // A download without cookies is better than none if the cookie store is unavailable.
  const cookies = await cookiesFor(urls, context).catch(() => []);
  item.cookies = cookies;
  return cleanItem(item);
}

/** For links the user picked: from the menu, the button or the list. */
export async function sendLinks(urls, { pageUrl, topUrl, tabId, incognito, subresource } = {}) {
  const items = [];
  for (const raw of urls) {
    const url = webUrl(raw);
    if (!url) continue;
    const item = await makeItem(url, {
      tabId,
      incognito,
      // Following a link makes its own site the top one; media belongs to the page around it.
      topUrl: subresource ? topUrl : url,
      referer: pageUrl ? refererFor(pageUrl, url) : undefined,
    });
    if (item) items.push(item);
  }
  if (!items.length) return { ok: false, error: 'bad_request', sent: 0 };
  let sent = 0;
  for (const part of batches(items)) {
    const reply = await request({ type: 'add', items: part });
    if (!reply.ok) return { ...reply, sent };
    sent += part.length;
  }
  return { ok: true, sent };
}

/** Collects a page's links and opens the list. Returns false if the page cannot be read. */
export async function openPicker(tab, frameId = 0) {
  let reply;
  try {
    reply = await chrome.tabs.sendMessage(tab.id, { type: 'collect' }, { frameId });
  } catch {
    reply = null;
  }
  const readable = Array.isArray(reply?.links);
  const key = `links:${crypto.randomUUID()}`;
  // Session storage lives in memory only and is closed to web pages.
  await chrome.storage.session.set({
    [key]: {
      readable,
      links: cleanLinks(reply?.links),
      pageUrl: webUrl(reply?.pageUrl) ?? webUrl(tab.url) ?? '',
      title: String(tab.title ?? '').slice(0, 200),
      tabId: tab.id,
      incognito: Boolean(tab.incognito),
    },
  });
  await chrome.windows.create({
    url: chrome.runtime.getURL(`pages/links.html#${key}`),
    type: 'popup',
    width: 820,
    height: 640,
  });
  return readable;
}
