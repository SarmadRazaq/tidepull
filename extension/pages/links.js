import { TYPE_GROUPS, baseName, cleanLinks, groupOf, urlExtension, webUrl } from '../lib/rules.js';
import { explain } from '../lib/native.js';
import { loadSettings, sendLinks } from '../lib/browser.js';

const $ = (id) => document.getElementById(id);
const NAMES = { archives: 'Archives', programs: 'Programs', documents: 'Documents', music: 'Music', video: 'Video', pictures: 'Pictures', other: 'Pages and other' };

const key = location.hash.slice(1);
const data = /^links:[0-9a-f-]{36}$/.test(key) ? (await chrome.storage.session.get(key))[key] : null;
// Read once; the list is not kept anywhere after that.
if (data) await chrome.storage.session.remove(key);
const settings = await loadSettings();

// Checked again: this list began on a web page.
const rows = cleanLinks(data?.links).map(({ url, text }) => {
  const ext = urlExtension(url);
  let name = '';
  try { name = decodeURIComponent(baseName(new URL(url).pathname)); } catch { /* use the text */ }
  return { url, ext, group: groupOf(ext), title: text || name || url, on: false };
});

for (const r of rows) {
  const li = document.createElement('li');
  const label = document.createElement('label');
  r.box = document.createElement('input');
  r.box.type = 'checkbox';
  const words = document.createElement('span');
  const name = document.createElement('span');
  name.className = 'name';
  name.textContent = r.title;
  const url = document.createElement('span');
  url.className = 'url';
  url.textContent = r.url;
  url.title = r.url;
  words.append(name, url);
  const kind = document.createElement('span');
  kind.className = 'kind';
  kind.textContent = r.ext && r.group !== 'other' ? r.ext : '';
  label.append(r.box, words, kind);
  li.append(label);
  r.li = li;
  r.box.addEventListener('change', () => { r.on = r.box.checked; count(); });
}
$('list').append(...rows.map((r) => r.li));

const files = rows.filter((r) => settings.types.includes(r.ext) || r.group === 'pictures');
$('group').append(new Option(`All links (${rows.length})`, 'all'));
if (files.length) $('group').append(new Option(`Files (${files.length})`, 'files'));
for (const g of [...Object.keys(TYPE_GROUPS), 'other']) {
  const n = rows.filter((r) => r.group === g).length;
  if (n) $('group').append(new Option(`${NAMES[g]} (${n})`, g));
}
$('group').value = files.length ? 'files' : 'all';

const shown = () => rows.filter((r) => !r.li.hidden);

function count() {
  const vis = shown();
  const on = rows.filter((r) => r.on).length;
  const visOn = vis.filter((r) => r.on).length;
  $('all').checked = vis.length > 0 && visOn === vis.length;
  $('all').indeterminate = visOn > 0 && visOn < vis.length;
  $('all').disabled = vis.length === 0;
  $('send').disabled = on === 0;
  $('note').className = 'muted';
  $('note').textContent = on === 1 ? '1 link ticked' : `${on} links ticked`;
}

function filter() {
  const g = $('group').value;
  const q = $('search').value.trim().toLowerCase();
  for (const r of rows) {
    const inGroup = g === 'all' || (g === 'files' ? files.includes(r) : r.group === g);
    r.li.hidden = !(inGroup && (!q || r.url.toLowerCase().includes(q) || r.title.toLowerCase().includes(q)));
  }
  const none = shown().length === 0;
  $('empty').hidden = !none;
  $('empty').textContent = !data ? 'This list is no longer available. Open it again from the page.'
    : !data.readable ? 'Tidepull cannot read this page yet. Reload the page and try again.'
      : rows.length ? 'No link matches.' : 'This page has no links to files or pages.';
  count();
}

$('from').textContent = data?.title || data?.pageUrl || '';
$('group').addEventListener('change', filter);
$('search').addEventListener('input', filter);
$('all').addEventListener('change', (e) => {
  for (const r of shown()) r.on = r.box.checked = e.target.checked;
  count();
});
$('cancel').addEventListener('click', () => window.close());
$('send').addEventListener('click', async () => {
  const picked = rows.filter((r) => r.on);
  $('send').disabled = true;
  $('note').className = 'muted';
  $('note').textContent = 'Sending...';
  const reply = await sendLinks(picked.map((r) => r.url), {
    pageUrl: webUrl(data.pageUrl), tabId: data.tabId, incognito: data.incognito,
  }).catch(() => ({ ok: false, error: 'host_failed', sent: 0 }));
  // What the app has is unticked, so trying again sends only the rest.
  for (const r of picked.slice(0, reply.sent)) r.on = r.box.checked = false;
  if (reply.ok) { window.close(); return; }
  count();
  const [headline, advice] = explain(reply.error);
  $('note').className = 'bad';
  $('note').textContent = `${reply.sent ? `${reply.sent} sent. ` : ''}${headline}. ${advice}`;
});


filter();
document.documentElement.dataset.ready = '1';
