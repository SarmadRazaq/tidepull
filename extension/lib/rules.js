// Pure decisions: no browser calls in this file, so Node can test all of it.

import './sites.js';

export const { isProtected, isYouTube, youTubeVideo } = globalThis.tidepullSites;

export const KEY_CHOICES = ['none', 'alt', 'ctrl', 'shift', 'ctrl+alt', 'ctrl+shift', 'alt+shift'];

export const TYPE_GROUPS = {
  archives: ['zip', 'rar', '7z', 'tar', 'gz', 'tgz', 'bz2', 'xz', 'zst', 'cab', 'arj', 'lzh', 'iso', 'img'],
  programs: ['exe', 'msi', 'msix', 'appx', 'apk', 'jar', 'deb', 'rpm', 'dmg', 'pkg', 'bin'],
  documents: ['pdf', 'doc', 'docx', 'xls', 'xlsx', 'ppt', 'pptx', 'odt', 'ods', 'odp', 'rtf', 'epub', 'mobi', 'csv'],
  music: ['mp3', 'm4a', 'aac', 'flac', 'wav', 'ogg', 'oga', 'opus', 'wma', 'aiff', 'mid'],
  video: ['mp4', 'm4v', 'mkv', 'webm', 'avi', 'mov', 'wmv', 'flv', 'mpg', 'mpeg', '3gp', 'ogv', 'ts'],
  pictures: ['jpg', 'jpeg', 'png', 'gif', 'webp', 'avif', 'bmp', 'svg', 'tif', 'tiff', 'heic', 'psd'],
};

export const DEFAULTS = Object.freeze({
  enabled: true,
  allTypes: true,
  types: [
    ...TYPE_GROUPS.archives, ...TYPE_GROUPS.programs, ...TYPE_GROUPS.documents,
    ...TYPE_GROUPS.music, ...TYPE_GROUPS.video, 'psd', 'tif', 'tiff', 'torrent',
  ],
  attachments: true,
  minSizeKb: 0,
  excludedSites: [],
  bypassKey: 'alt',
  forceKey: 'ctrl+alt',
  mediaButton: true,
});

// The app's limits. One value beyond them refuses the whole message.
export const MAX_URL = 16 * 1024;
export const MAX_COOKIE_HEADER = 32 * 1024;
export const MAX_USER_AGENT = 1024;
export const MAX_ITEMS = 500;
export const MAX_MESSAGE_BYTES = 1_000_000;
export const MAX_LINKS = 3000;

export const MAX_STREAMS = 5;
const MAX_TITLE = 300;

export function parseTypes(text) {
  const out = [];
  for (const raw of String(text).toLowerCase().split(/[\s,;]+/)) {
    const t = raw.replace(/^\*?\./, '');
    if (/^[a-z0-9_+-]{1,16}$/.test(t) && !out.includes(t)) out.push(t);
  }
  return out.slice(0, 500);
}

/** A site as typed by a person ("https://www.Example.com/x", "*.example.com") to a host name, or ''. */
export function normaliseSite(text) {
  let s = String(text).trim().replace(/^\*\./, '');
  if (!s) return '';
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(s)) s = `http://${s}`;
  try {
    const u = new URL(s);
    if (u.protocol !== 'http:' && u.protocol !== 'https:') return '';
    const host = u.hostname.replace(/\.$/, '');
    return /[*%]/.test(host) ? '' : host;
  } catch {
    return '';
  }
}

export function parseSites(text) {
  const out = [];
  for (const line of String(text).split(/[\s,;]+/)) {
    const s = normaliseSite(line);
    if (s && !out.includes(s)) out.push(s);
  }
  return out.slice(0, 2000);
}

/** Whatever is in storage becomes a complete, valid settings object. */
export function normaliseSettings(raw) {
  const r = raw && typeof raw === 'object' ? raw : {};
  const bool = (k) => (typeof r[k] === 'boolean' ? r[k] : DEFAULTS[k]);
  const key = (k) => (KEY_CHOICES.includes(r[k]) ? r[k] : DEFAULTS[k]);
  const size = Number(r.minSizeKb);
  const s = {
    enabled: bool('enabled'),
    allTypes: bool('allTypes'),
    types: Array.isArray(r.types) ? parseTypes(r.types.join(' ')) : [...DEFAULTS.types],
    attachments: bool('attachments'),
    minSizeKb: Number.isFinite(size) && size >= 0 ? Math.min(Math.floor(size), 1e9) : DEFAULTS.minSizeKb,
    excludedSites: Array.isArray(r.excludedSites) ? parseSites(r.excludedSites.join(' ')) : [],
    bypassKey: key('bypassKey'),
    forceKey: key('forceKey'),
    mediaButton: bool('mediaButton'),
  };
  if (s.forceKey === s.bypassKey) s.forceKey = 'none';
  return s;
}

/** An http(s) address without its fragment, or null. */
export function webUrl(value) {
  if (typeof value !== 'string' || value.length === 0 || value.length > MAX_URL) return null;
  try {
    const u = new URL(value);
    if (u.protocol !== 'http:' && u.protocol !== 'https:') return null;
    u.hash = '';
    return u.href.length <= MAX_URL ? u.href : null;
  } catch {
    return null;
  }
}

export function hostOf(value) {
  try {
    return new URL(value).hostname.replace(/\.$/, '');
  } catch {
    return '';
  }
}

export function hostMatches(host, site) {
  return host !== '' && (host === site || host.endsWith(`.${site}`));
}

export function siteExcluded(urls, sites) {
  return urls.some((u) => {
    const h = hostOf(u);
    return sites.some((s) => hostMatches(h, s));
  });
}

/** Last path component without control characters; '' when there is none. */
export function baseName(path) {
  const name = String(path ?? '').split(/[\\/]/).pop().replace(/[\u0000-\u001f\u007f]/g, '').trim();
  return name === '.' || name === '..' ? '' : name.slice(0, 255);
}

export function extensionOf(name) {
  const m = /\.([a-z0-9_+-]{1,16})$/i.exec(String(name ?? '').trim());
  return m ? m[1].toLowerCase() : '';
}

export function urlExtension(url) {
  try {
    const last = new URL(url).pathname.split('/').pop();
    let name = last;
    try { name = decodeURIComponent(last); } catch { /* keep the raw form */ }
    return extensionOf(name);
  } catch {
    return '';
  }
}

export function groupOf(ext) {
  for (const [group, list] of Object.entries(TYPE_GROUPS)) if (list.includes(ext)) return group;
  return 'other';
}

export function isAttachment(disposition) {
  return /^\s*attachment\s*(;|$)/i.test(disposition ?? '');
}

/**
 * Remembers the last responses seen by webRequest, to learn what a DownloadItem does not say:
 * whether a POST was involved, whether the server called it an attachment, and which tab asked.
 */
export class RequestLog {
  constructor(limit = 200, maxAge = 120_000) {
    this.limit = limit;
    this.maxAge = maxAge;
    this.map = new Map();
  }

  note(details, now = Date.now()) {
    const url = webUrl(details.url);
    if (!url) return;
    const old = this.map.get(details.requestId);
    const rec = old ?? { urls: [], safe: true, tabId: -1, type: '', initiator: '' };
    if (rec.urls.at(-1) !== url) rec.urls.push(url);
    if (details.method !== 'GET') rec.safe = false;
    rec.tabId = details.tabId ?? -1;
    rec.type = details.type ?? '';
    rec.initiator = details.initiator ?? '';
    rec.time = now;
    const cd = details.responseHeaders?.find((h) => h.name.toLowerCase() === 'content-disposition');
    if (details.responseHeaders) {
      const bytes = cd?.binaryValue;
      rec.disposition = cd?.value ?? (bytes ? String.fromCharCode(...bytes.slice(0, 64)) : '');
    }
    this.map.delete(details.requestId);
    this.map.set(details.requestId, rec);
    while (this.map.size > this.limit) this.map.delete(this.map.keys().next().value);
  }

  /** The newest request that started at `url` and ended at `finalUrl`. A browser may open an http
   * link as https without telling: the download then has the http address, the request does not. */
  find(url, finalUrl, now = Date.now()) {
    const a = webUrl(url);
    const b = webUrl(finalUrl) ?? a;
    let best = null;
    for (const rec of this.map.values()) {
      if (now - rec.time <= this.maxAge && sameStart(rec.urls[0], a) && rec.urls.at(-1) === b) best = rec;
    }
    return best;
  }

  /** For a browser that gives a download one address only: the newest request that started or ended there. */
  findEither(url, now = Date.now()) {
    const a = webUrl(url);
    let best = null;
    for (const rec of this.map.values()) {
      if (now - rec.time <= this.maxAge && (sameStart(rec.urls[0], a) || rec.urls.at(-1) === a)) best = rec;
    }
    return best;
  }
}

const sameStart = (seen, asked) => seen === asked || (asked?.startsWith('http:') && seen === webUrl(`https:${asked.slice(5)}`));

/** Keys held during a click, kept until the download they belong to shows up. */
export class ClickHints {
  constructor() { this.byTab = new Map(); }

  set(tabId, mode, url, now = Date.now()) {
    if (mode === 'clear') this.byTab.delete(tabId);
    else this.byTab.set(tabId, { mode, url: webUrl(url), time: now });
    while (this.byTab.size > 50) this.byTab.delete(this.byTab.keys().next().value);
  }

  /** The same address may take minutes to answer; anything else from that tab only seconds. */
  find(item, record, now = Date.now()) {
    const url = webUrl(item.url);
    for (const [tabId, h] of this.byTab) {
      const age = now - h.time;
      if (h.url && h.url === url && age < 120_000) return h.mode;
      if (record && record.tabId === tabId && age < 10_000) return h.mode;
    }
    return null;
  }
}

const PAGE_TYPES = /^(text\/html|application\/xhtml\+xml|multipart\/related|message\/rfc822)\b/i;

/** Should this browser download go to Tidepull? `why` is for tests and debugging only. */
export function decide(item, record, hint, settings) {
  const no = (why) => ({ take: false, why });
  if (item.byExtensionId) return no('extension');
  const url = webUrl(item.url);
  const finalUrl = item.finalUrl ? webUrl(item.finalUrl) : url;
  if (!url || !finalUrl) return no('scheme');
  if (item.state && item.state !== 'in_progress') return no('state');
  // Not seen on the network: made by the page's own service worker, or something we cannot
  // tell from a POST. The app could not fetch it again, so it stays where it is.
  if (!record) return no('unseen');
  if (!record.safe) return no('method');
  if (!settings.enabled) return no('off');
  if (hint === 'bypass') return no('bypass');
  if (hint === 'force') return { take: true, why: 'force' };
  if (siteExcluded([url, finalUrl, item.referrer, record.initiator], settings.excludedSites)) return no('site');
  const size = knownSize(item);
  if (size !== null && size < settings.minSizeKb * 1024) return no('small');
  const attachment = isAttachment(record.disposition);
  if (settings.attachments && attachment) return { take: true, why: 'attachment' };
  // "Save page as": the browser stores the page it is showing, which is not a file to fetch.
  if (!attachment && /_frame$/.test(record.type) && PAGE_TYPES.test(item.mime ?? '')) return no('page');
  if (settings.allTypes) return { take: true, why: 'all' };
  const exts = [extensionOf(baseName(item.filename)), urlExtension(finalUrl), urlExtension(url)];
  // The name the browser worked out counts first; addresses only when it has no extension.
  const ext = exts.find((e) => e !== '');
  return ext && settings.types.includes(ext) ? { take: true, why: 'type' } : no('type');
}

export function knownSize(item) {
  for (const n of [item.totalBytes, item.fileSize]) if (Number.isSafeInteger(n) && n > 0) return n;
  return null;
}

/** What the browser's default referrer policy would send. */
export function refererFor(pageUrl, targetUrl) {
  try {
    const page = new URL(pageUrl);
    const target = new URL(targetUrl);
    if (!/^https?:$/.test(page.protocol)) return undefined;
    if (page.protocol === 'https:' && target.protocol === 'http:') return undefined;
    page.hash = ''; page.username = ''; page.password = '';
    return page.origin === target.origin ? webUrl(page.href) ?? undefined : `${page.origin}/`;
  } catch {
    return undefined;
  }
}

/** Which address a right-click means: a link round a picture is taken only if it leads to a file. */
export function menuTarget(info, types) {
  const link = webUrl(info.linkUrl);
  const src = webUrl(info.srcUrl);
  if (info.mediaType === 'video' || info.mediaType === 'audio') return src ?? link;
  if (link && src) {
    const ext = urlExtension(link);
    return types.includes(ext) || TYPE_GROUPS.pictures.includes(ext) ? link : src;
  }
  return link ?? src;
}

const underSite = (topHost, topScheme, site) => {
  try {
    const u = new URL(site);
    return u.protocol === topScheme && hostMatches(topHost, u.hostname);
  } catch {
    return false;
  }
};

/**
 * Cookies the browser would use for `url` when the page at the top is `topUrl`: everything
 * unpartitioned, and partitioned ones only from the matching partition.
 */
export function cookieHeader(cookies, url, topUrl) {
  let top;
  let own;
  try { top = new URL(topUrl); own = new URL(url); } catch { return ''; }
  const parts = [];
  for (const c of cookies) {
    if (c.partitionKey) {
      const site = c.partitionKey.topLevelSite;
      if (!site || !underSite(top.hostname, top.protocol, site)) continue;
      const crossSite = !underSite(own.hostname, own.protocol, site);
      if (typeof c.partitionKey.hasCrossSiteAncestor === 'boolean'
        && c.partitionKey.hasCrossSiteAncestor !== crossSite) continue;
    }
    const pair = c.name ? `${c.name}=${c.value}` : c.value;
    if (pair && !/[\u0000-\u001f\u007f-\u009f;]/.test(pair)) parts.push(pair);
  }
  return parts.join('; ');
}

const headerOk = (s, max) => typeof s === 'string' && s !== '' && !/[\u0000-\u001f\u007f-\u009f]/.test(s)
  && new TextEncoder().encode(s).length <= max;

/** The last check before sending: null for an item the app would refuse, without its bad optional parts. */
export function cleanItem(raw) {
  const url = webUrl(raw?.url);
  if (!url) return null;
  const item = { url };
  const referer = webUrl(raw.referer);
  if (referer) item.referer = referer;
  if (headerOk(raw.user_agent, MAX_USER_AGENT)) item.user_agent = raw.user_agent;
  if (typeof raw.file_name === 'string' && raw.file_name) item.file_name = raw.file_name;
  if (typeof raw.mime === 'string' && raw.mime) item.mime = raw.mime;
  if (Number.isSafeInteger(raw.size) && raw.size > 0) item.size = raw.size;
  const cookies = (Array.isArray(raw.cookies) ? raw.cookies : [])
    .filter((c) => webUrl(c?.url) && headerOk(c.header, MAX_COOKIE_HEADER))
    .slice(0, 10)
    .map((c) => ({ url: webUrl(c.url), header: c.header }));
  if (cookies.length) item.cookies = cookies;
  return item;
}

/**
 * The page part of a `video` message, or null. `sender` is the address the browser itself gives
 * for the frame; `claimed` is what the script in it read at the click.
 */
export function videoPage({ sender, claimed, title, streams = [], userAgent }) {
  const own = webUrl(sender);
  const said = webUrl(claimed);
  if (!own || isProtected(hostOf(own))) return null;
  let url;
  if (isYouTube(hostOf(own))) url = youTubeVideo(said ?? own);
  // A site may change its address without loading a page, but never to another site's.
  else url = said && new URL(said).origin === new URL(own).origin ? said : own;
  if (!url) return null;
  const page = { url };
  const words = typeof title === 'string'
    ? [...title.slice(0, 2000).replace(/[\u0000-\u001f\u007f-\u009f\ud800-\udfff]/gu, ' ').trim()].slice(0, MAX_TITLE).join('') : '';
  if (words) page.title = words;
  if (headerOk(userAgent, MAX_USER_AGENT)) page.user_agent = userAgent;
  // YouTube's address says it all.
  const good = isYouTube(hostOf(own)) ? [] : streams.map(webUrl).filter(Boolean).slice(0, MAX_STREAMS);
  if (good.length) page.streams = good;
  return page;
}

/** Requests this close to a player's start, or to a change of address, belong to it. */
const NEAR = 10_000;

/**
 * Playlist addresses seen on the network, with the times they were asked for, kept per document,
 * so a new page starts with none. Everything is bounded: the oldest document or address goes first.
 */
export class StreamLog {
  constructor(saved, { docs = 60, perDoc = 24, chars = 1_000_000 } = {}) {
    this.max = { docs, perDoc, chars };
    this.docs = Array.isArray(saved?.docs) ? saved.docs.filter((d) => Array.isArray(d?.lists)) : [];
    this.pages = Array.isArray(saved?.pages) ? saved.pages : [];
  }

  toJSON() { return { docs: this.docs, pages: this.pages }; }

  /** True if anything changed. */
  note({ url: raw, tabId, frameId, documentId, statusCode, timeStamp: time = Date.now() }) {
    const url = webUrl(raw);
    if (!url || !documentId || !(tabId >= 0) || !(statusCode >= 200 && statusCode < 300)) return false;
    const u = new URL(url);
    if (!globalThis.tidepullSites.isPlaylist(u.pathname)) return false;
    let doc = this.docs.find((d) => d.id === documentId);
    if (!doc) {
      // A new page in the tab: the one before it is gone.
      if (frameId === 0) this.docs = this.docs.filter((d) => d.tabId !== tabId || d.frameId !== 0);
      doc = { id: documentId, tabId, frameId, lists: [], moves: [] };
      this.docs.push(doc);
    }
    // Players ask for the same list again and again, some with a new query each time.
    const plain = u.origin + u.pathname;
    const i = doc.lists.findIndex((x) => x.url.split('?')[0] === plain);
    const old = doc.lists[i];
    if (old?.url === url && time - old.times.at(-1) < 2000) return false;
    if (old) doc.lists.splice(i, 1);
    // The latest is always last, so the oldest is what the limit takes away.
    doc.lists.push({ url, times: [...(old?.times ?? []), time].slice(-5) });
    if (doc.lists.length > this.max.perDoc) doc.lists.shift();
    const size = () => this.docs.reduce((n, d) => n + d.lists.reduce((m, x) => m + x.url.length, 0), 0);
    while (this.docs.length > 1 && (this.docs.length > this.max.docs || size() > this.max.chars)) this.docs.shift();
    return true;
  }

  /**
   * The tab shows another address, perhaps only another "#" and perhaps without loading a page.
   * The lists stay, because the new video's may be among them; choose() leaves out the old ones.
   */
  moved(tabId, address, time = Date.now()) {
    const plain = webUrl(address);
    const url = plain ? plain + new URL(address).hash : '';
    const old = this.pages.find((p) => p.tabId === tabId);
    if (old?.url === url) return false;
    this.pages = this.pages.filter((p) => p.tabId !== tabId);
    this.pages.push({ tabId, url });
    if (this.pages.length > 100) this.pages.shift();
    // Another site is certainly another page.
    if (!plain || (old?.url && new URL(old.url).origin !== new URL(url).origin)) this.docs = this.docs.filter((d) => d.tabId !== tabId);
    for (const d of this.docs) if (d.tabId === tabId) d.moves = [...d.moves, time].slice(-20);
    return true;
  }

  drop(tabId) {
    const n = this.docs.length + this.pages.length;
    this.docs = this.docs.filter((d) => d.tabId !== tabId);
    this.pages = this.pages.filter((p) => p.tabId !== tabId);
    return n !== this.docs.length + this.pages.length;
  }

  /** `marks`: what the page's script saw the player do, see cleanMarks(). The best list is first. */
  ofDocument(documentId, marks) {
    const doc = this.docs.find((d) => d.id === documentId);
    return doc ? choose(doc, cleanMarks(marks)).slice(0, MAX_STREAMS) : [];
  }

  /** For the whole tab, the page itself before its frames. Nothing is known of the players here. */
  ofTab(tabId) {
    const docs = this.docs.filter((d) => d.tabId === tabId).sort((a, b) => a.frameId - b.frameId);
    return docs.flatMap((d) => choose(d, null)).slice(0, MAX_STREAMS);
  }
}

/**
 * From a page, so checked: {settled: [[time, duration, after a load?]], load, pending}. `settled` is each
 * time the player got a length; `pending` means that it began to load at `load` and has none yet.
 */
function cleanMarks(raw) {
  const settled = (Array.isArray(raw?.settled) ? raw.settled : []).slice(-30)
    .filter((m) => Array.isArray(m) && Number.isFinite(m[0]) && Number.isFinite(m[1]) && m[1] > 0)
    .map(([time, length, load]) => ({ time, near: time, length, load: load === true }))
    .sort((a, b) => a.time - b.time);
  if (raw?.pending === true && Number.isFinite(raw.load)) settled.push({ time: Infinity, near: raw.load, length: NaN, load: true });
  return settled.length ? settled : null;
}

const QUALITY = /chunklist|variant|audio|video|subs|\d{3,4}p|\d+k(bps)?\b/;
/** 0: by its name a list of all qualities, 2: a list of one, 1: cannot be told. */
function rank(path) {
  if (/\.mpd(\/|$)|master|manifest/.test(path)) return 0;
  return QUALITY.test(path.split('/').pop()) ? 2 : 1;
}

/** Does list `b`, asked for after `a`, look like one quality of the same film? */
function partOf(a, b) {
  const r = rank(b.path);
  if (r === 0 || rank(a.path) === 2) return false;
  const near = b.times[0] - a.times.at(-1) < NEAR;
  if (r === 2 && near) return true;
  if (a.origin !== b.origin) return false;
  const dir = a.path.slice(0, a.path.lastIndexOf('/') + 1);
  const stem = a.path.replace(/\.\w+$/, '');
  const named = r === 2 || QUALITY.test(b.path.slice(dir.length));
  // film.m3u8 with film_1.m3u8 or film/1.m3u8
  if (b.path.startsWith(stem) && /[-_./]/.test(b.path[stem.length] ?? '')) return near || named;
  if (dir === '/' || !b.path.startsWith(dir)) return false;
  const deeper = b.path.slice(dir.length).includes('/');
  return deeper ? near || named : named && /^(index|master|playlist|manifest)$/.test(stem.slice(dir.length));
}

/** Lists put together per film, in the order they were first asked for: [{times, urls}]. */
function films(lists) {
  const out = [];
  const all = lists.map((l) => {
    const u = new URL(l.url);
    return { url: l.url, times: l.times, origin: u.origin, path: u.pathname.toLowerCase() };
  }).sort((a, b) => a.times[0] - b.times[0]);
  for (const l of all) {
    const film = out.findLast((f) => partOf(f.head, l));
    if (film) film.urls.push(l.url);
    // Only the main list tells when a film was asked for; qualities change at any time.
    else out.push({ head: l, times: l.times, urls: [l.url] });
  }
  return out;
}

/**
 * The lists of the video that plays, then those asked for since, which may be the next video.
 * Follows the player from start to start: a new video is the one whose list was asked for last
 * before it. Without anything from the player, simply the newest first.
 */
function choose({ lists, moves }, marks) {
  const all = films(lists);
  const latest = (from, to, ok) => {
    let best = null;
    let at = from;
    for (const f of all) for (const t of f.times) if (t > at && t <= to && ok(t, f)) { best = f; at = t; }
    return best;
  };
  // An advert is never what the person wants, if there is a choice.
  const newest = (from, to, ok, not = []) => latest(from, to, (t, f) => ok(t) && !not.includes(f) && !isAdvert(f))
    ?? latest(from, to, (t, f) => ok(t) && !not.includes(f));
  const byTime = (some, time) => some.sort((a, b) => time(b) - time(a));
  const last = (f) => f.times.at(-1);
  if (!marks) {
    const from = (moves.at(-1) ?? -Infinity) - NEAR;
    return byTime(all.filter((f) => last(f) >= from), last).flatMap((f) => f.urls);
  }

  const played = [];
  let now = null;
  let since = -Infinity;
  for (const m of marks) {
    if (!m.load && now && Math.abs(m.length - now.length) <= Math.max(3, now.length * 0.02)) continue;
    // Asked for before a change of address: only if shortly before the first one.
    const fits = (t) => {
      const move = moves.find((x) => x > t && x <= m.time);
      return move === undefined || t >= move - NEAR;
    };
    let film = newest(Math.max(since, m.near - NEAR), m.time, fits);
    if (!film && !m.load && now) continue;
    // Back from an advert to what the player still had.
    film ??= played.findLast((p) => Math.abs(p.length - m.length) < 0.05)?.film
      ?? newest(since, m.time, fits)
      ?? newest(-Infinity, m.time, (t) => !moves.some((x) => x > t && x <= m.time), [...played.map((p) => p.film), ...all.filter(isAdvert)])
      ?? (now?.advert ? now.film : null);
    // If an advert was asked for too, that is what started, and the film comes with the next start.
    const advert = film !== null && !isAdvert(film) && latest(since, m.time, (_, f) => isAdvert(f)) !== null;
    now = { film, length: m.length, advert };
    if (film) played.push(now);
    since = m.time;
  }
  const next = all.filter((f) => f !== now.film && last(f) > since);
  // At the first start there is nothing to compare with, so the others stay as a second choice.
  const others = marks.length === 1 && !moves.length ? all.filter((f) => f !== now.film && last(f) <= since) : [];
  return [now.film, ...byTime(next, last), ...byTime(others, last)].flatMap((f) => f?.urls ?? []);
}
const isAdvert = (f) => /(^|[/_.-])(ads?|adverts?|preroll|midroll)([/_.-]|$)/.test(f.head.path);

/** Split items into messages that keep to the contract's limits. */
export function batches(items, maxItems = MAX_ITEMS, maxBytes = MAX_MESSAGE_BYTES - 1000) {
  const enc = new TextEncoder();
  const out = [];
  let cur = [];
  let size = 0;
  for (const item of items) {
    const n = enc.encode(JSON.stringify(item)).length + 1;
    if (n > maxBytes) throw new RangeError('item too large');
    if (cur.length && (cur.length >= maxItems || size + n > maxBytes)) {
      out.push(cur);
      cur = [];
      size = 0;
    }
    cur.push(item);
    size += n;
  }
  if (cur.length) out.push(cur);
  return out;
}

/** Links reported by a content script: check the shape, drop repeats, cap the number. */
export function cleanLinks(raw) {
  if (!Array.isArray(raw)) return [];
  const seen = new Map();
  for (const l of raw.slice(0, 20_000)) {
    if (!l || typeof l !== 'object') continue;
    const url = webUrl(l.url);
    if (!url) continue;
    const text = typeof l.text === 'string' ? l.text.replace(/\s+/g, ' ').trim().slice(0, 200) : '';
    const old = seen.get(url);
    if (old) { if (!old.text) old.text = text; continue; }
    if (seen.size >= MAX_LINKS) break;
    seen.set(url, { url, text });
  }
  return [...seen.values()];
}

/** At most `max` events per `span` ms for each key. */
export class RateLimit {
  constructor(max, span) { this.max = max; this.span = span; this.map = new Map(); }

  allow(key, now = Date.now()) {
    const recent = (this.map.get(key) ?? []).filter((t) => now - t < this.span);
    if (recent.length >= this.max) return false;
    recent.push(now);
    this.map.set(key, recent);
    if (this.map.size > 200) this.map.delete(this.map.keys().next().value);
    return true;
  }
}
