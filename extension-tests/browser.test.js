// Real-browser tests. Usage: node browser.test.js [part of a test name]
import assert from 'node:assert/strict';
import { mkdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import * as L from './lab.js';

const only = process.argv[2] ?? '';
const SHOTS = join(L.ROOT, 'shots');
mkdirSync(SHOTS, { recursive: true });
const ALT = 1; const CTRL = 2;

L.setMode({ kind: 'ok' });
const site = await L.startSite();
await L.useFakeHost();
process.on('exit', L.unregisterHost);
for (const s of ['SIGINT', 'SIGTERM']) process.on(s, () => process.exit(1));
const b = await L.Browser.start();
await L.until('worker', () => b.worker());
// An add-on page, so the browser can be asked things without waking or needing the worker.
const ctl = await b.open(`chrome-extension://${L.ID}/pages/options.html`);
let t;

const set = (o) => ctl.eval(`chrome.storage.local.set({settings:${JSON.stringify(o)}})`).then(() => L.sleep(250));
const items = () => ctl.eval('chrome.downloads.search({}).then(a=>a.map(d=>({id:d.id,url:d.url,state:d.state,by:d.byExtensionId??null})))');
const pages = async () => (await b.targets()).filter((x) => x.type === 'page').length;
const swEval = async (code) => {
  if (!await b.worker()) await ctl.eval('chrome.storage.local.set({wake:Date.now()})');
  const w = await b.attach((await L.until('worker', () => b.worker())).targetId);
  try { return await w.eval(code); } finally { await b.cmd('Target.detachFromTarget', { sessionId: w.session }).catch(() => {}); }
};
const killWorker = async () => {
  const w = await b.worker();
  await b.cmd('Target.closeTarget', { targetId: w.targetId });
  // Another event may start a new one at once; the old one is gone all the same.
  await L.until('worker stopped', async () => (await b.worker())?.targetId !== w.targetId);
};
const newTarget = async (before, match) => L.until('new page', async () => (await b.targets()).find((x) => x.type === 'page' && !before.includes(x.targetId) && match.test(x.url)), 10000);

/** Runs an action and reports the messages and files it led to once things are quiet. */
async function during(action, { settle = 1500 } = {}) {
  const a = L.adds().length; const f = L.files();
  const old = (await items()).map((i) => i.id);
  await action();
  let last = ''; let since = Date.now();
  while (Date.now() - since < settle) {
    await L.sleep(100);
    const now = JSON.stringify([L.adds().length, L.files()]);
    if (now !== last || L.files().some((x) => x.endsWith('.crdownload'))) { last = now; since = Date.now(); }
  }
  return { adds: L.adds().slice(a).flatMap((m) => m.items), files: L.files().filter((x) => !f.includes(x)), list: (await items()).filter((i) => !old.includes(i.id)) };
}
const taken = async (r, end) => {
  assert.equal(r.adds.length, 1, 'one item sent');
  assert.ok(r.adds[0].url.endsWith(end), r.adds[0].url);
  assert.deepEqual(r.files, [], 'no file from the browser');
  assert.deepEqual(r.list, [], 'gone from the browser list');
};
const left = (r, name) => { assert.deepEqual(r.adds, []); assert.deepEqual(r.files, [name]); };

const tests = [];
const test = (name, fn) => tests.push([name, fn]);

test('normal link: taken, with name, size, type, referer', async () => {
  const r = await during(() => t.click('#zip'));
  await taken(r, '/f/plain.zip');
  const [i] = r.adds;
  assert.deepEqual([i.file_name, i.size, i.mime, i.referer], ['plain.zip', L.FILE.length, 'application/octet-stream', `${site.base}/page`]);
  assert.match(i.user_agent, /Chrome/);
});
test('cookies: HttpOnly, path-bound and partitioned ones for exactly this address', async () => {
  const r = await during(() => t.click('#zip'));
  assert.equal(r.adds[0].cookies.length, 1);
  assert.deepEqual(r.adds[0].cookies[0].header.split('; ').sort(), ['only=files', 'part=p1', 'sid=s3cret']);
  // The same as the browser itself sent.
  assert.deepEqual(L.hits.filter((h) => h.path === '/f/plain.zip').at(-1).cookie.split('; ').sort(), ['only=files', 'part=p1', 'sid=s3cret']);
});
test('cookies: none for another host, and only the origin as referer', async () => {
  const r = await during(() => t.click('#cross'));
  await taken(r, '/f/cross.zip');
  assert.equal(r.adds[0].cookies, undefined);
  assert.equal(r.adds[0].referer, `${site.base}/`);
});
test('attachment of an unlisted type', async () => taken(await during(() => t.click('#att')), '/attach'));
test('unlisted type, no ending, picture', async () => {
  for (const [id, end] of [['#odd', '/f/thing.qqq'], ['#bare', '/f/noending'], ['#pic', '/f/pic.jpg']]) await taken(await during(() => t.click(id)), end);
});
test('redirect: first address, cookies for both', async () => {
  const r = await during(() => t.click('#redir'));
  await taken(r, '/redir');
  assert.deepEqual(r.adds[0].cookies.map((c) => new URL(c.url).pathname), ['/redir', '/f/redirected.zip']);
});
test('download attribute', async () => taken(await during(() => t.click('#dl')), '/f/attr.zip'));
test('from the browser cache', async () => {
  await taken(await during(() => t.click('#cached')), '/c.zip');
  await taken(await during(() => t.click('#cached')), '/c.zip');
});
test('target=_blank leaves no empty tab and keeps the page', async () => {
  const n = await pages();
  await taken(await during(() => t.click('#blank')), '/f/blank.zip');
  await L.until('empty tab closed', async () => await pages() === n);
  assert.equal(await t.eval('document.title'), 'Test page');
});
test('POST stays', async () => left(await during(() => t.click('#post')), 'posted.zip'));
test('POST that becomes a GET stays', async () => left(await during(() => t.click('#post303')), 'after-post.zip'));
test('blob stays', async () => left(await during(() => t.click('#blob')), 'b.zip'));
test('data stays', async () => left(await during(() => t.click('#data')), 'd.zip'));
test('a file made by the page\'s own service worker stays', async () => {
  const s = await b.open(`${site.base}/swpage`);
  await L.until('sw ready', () => s.eval('document.title==="ready" && !!navigator.serviceWorker.controller'));
  left(await during(() => s.click('#made')), 'up.zip');
  await s.close();
});
test('two downloads at once', async () => {
  L.setMode({ kind: 'ok', delay: 700 });
  const r = await during(async () => { await t.click('#two'); await L.sleep(120); await t.click('#three'); });
  assert.deepEqual(r.adds.map((i) => i.file_name).sort(), ['three.zip', 'two.zip']);
  assert.deepEqual(r.files, []);
});
test('slow host (5 s) is waited for', async () => {
  L.setMode({ kind: 'ok', delay: 5000 });
  await taken(await during(() => t.click('#zip'), { settle: 6000 }), '/f/plain.zip');
});
for (const mode of [{ kind: 'refuse', error: 'refused' }, { kind: 'refuse', error: 'no_answer' }, { kind: 'junk' }, { kind: 'die' }]) {
  test(`host answers "${mode.error ?? mode.kind}": browser goes on, once`, async () => {
    L.setMode(mode);
    const r = await during(() => t.click('#zip'), { settle: 1500 });
    assert.equal(r.adds.length, 1);
    assert.equal(r.files.length, 1);
    assert.match(r.files[0], /^plain.*\.zip$/);
    assert.equal(readFileSync(join(L.DOWNLOADS, r.files[0])).compare(L.FILE), 0, 'file is whole');
  });
}
test('host missing: browser goes on, badge warns', async () => {
  await L.hideHost();
  try {
    const r = await during(() => t.click('#three'), { settle: 1500 });
    left(r, 'three.zip');
    assert.equal(await ctl.eval('chrome.action.getBadgeText({})'), '!');
  } finally { await L.useFakeHost(); }
  await taken(await during(() => t.click('#zip')), '/f/plain.zip');
  assert.equal(await ctl.eval('chrome.action.getBadgeText({})'), '');
});
test('silent host: browser goes on after about 12 s', async () => {
  L.setMode({ kind: 'silent' });
  const start = Date.now();
  await t.click('#two');
  await L.until('file', () => L.files().includes('two.zip'), 20000);
  const took = Date.now() - start;
  assert.ok(took > 11000 && took < 14500, `${took} ms`);
});
test('late ok stops the browser\'s unfinished copy', async () => {
  L.setMode({ kind: 'ok', delay: 13500 });
  await t.click('#drip');
  await L.until('released', async () => {
    const i = (await items()).find((x) => x.url.endsWith('drip.zip'));
    return i && await ctl.eval(`chrome.storage.session.get('dl:${i.id}').then(o=>o['dl:${i.id}']==='browser')`);
  }, 16000);
  assert.ok((await items()).some((i) => i.url.endsWith('drip.zip') && i.state === 'in_progress'));
  await L.until('cancelled', async () => !(await items()).some((i) => i.url.endsWith('drip.zip')), 8000);
  assert.ok(!L.files().some((f) => f.startsWith('drip')));
});
test('worker stopped midway: browser finishes the file by itself', async () => {
  L.setMode({ kind: 'silent' });
  const before = L.files().filter((f) => f.startsWith('blank')).length;
  const start = Date.now();
  await t.click('#blank');
  await L.until('sent', () => L.adds().at(-1)?.items[0].url.endsWith('blank.zip'));
  await killWorker();
  await L.until('file', () => L.files().filter((f) => /^blank.*zip$/.test(f)).length === before + 1, 25000);
  console.log(`      browser went on after ${Date.now() - start} ms`);
});
test('worker stopped between ok and cancel: finished at the next start', async () => {
  L.setMode({ kind: 'silent' });
  await t.click('#drip');
  await L.until('sent', () => L.adds().at(-1)?.items[0].url.endsWith('drip.zip'));
  const { id } = (await items()).find((i) => i.url.endsWith('drip.zip'));
  await killWorker();
  await ctl.eval(`chrome.storage.session.set({'dl:${id}':'accepted'})`);
  const p = await b.open(`${site.base}/other`);
  await L.until('cancelled', async () => !(await items()).some((i) => i.id === id));
  await p.close();
});
test('worker asleep before the click', async () => {
  await killWorker();
  await taken(await during(() => t.click('#zip'), { settle: 1500 }), '/f/plain.zip');
});
test('bypass key', async () => {
  const r = await during(() => t.click('#cached', ALT));
  left(r, 'c.zip');
  await taken(await during(() => t.click('#zip')), '/f/plain.zip');
});
test('bypass key with an answer after 2.5 s; plain click afterwards is taken', async () => {
  left(await during(() => t.click('#slow', ALT), { settle: 3500 }), 'late.zip');
  await taken(await during(() => t.click('#slow'), { settle: 3500 }), 'late.zip');
});
test('force key: takes a page, does not leave the current one', async () => {
  const n = await pages();
  const r = await during(() => t.click('#html', ALT | CTRL));
  assert.equal(r.adds.length, 1);
  assert.ok(r.adds[0].url.endsWith('/other'));
  assert.equal(await t.eval('document.title'), 'Test page');
  assert.equal(await pages(), n);
});
test('force key without the app: the browser downloads it, no loop', async () => {
  L.setMode({ kind: 'refuse', error: 'no_answer' });
  const r = await during(() => t.click('#two', ALT | CTRL), { settle: 1500 });
  assert.equal(r.adds.length, 1);
  assert.equal(r.files.length, 1);
  assert.ok((await items()).some((i) => i.by === L.ID));
});
test('changed keys', async () => {
  await set({ bypassKey: 'ctrl+alt', forceKey: 'none' });
  // Ctrl opens the link in a new tab, which becomes a download all the same.
  const r = await during(() => t.click('#att', ALT | CTRL));
  left(r, 'report.xyz');
});
test('excluded site', async () => {
  await set({ excludedSites: ['127.0.0.1'] });
  const r = await during(() => t.click('#redir'));
  left(r, 'redirected.zip');
});
test('off switch and badge', async () => {
  await set({ enabled: false });
  left(await during(() => t.click('#dl')), 'attr.zip');
  assert.equal(await ctl.eval('chrome.action.getBadgeText({})'), 'off');
  await set({});
  assert.equal(await ctl.eval('chrome.action.getBadgeText({})'), '');
});
test('minimum size and file types', async () => {
  await set({ minSizeKb: 1000 });
  assert.equal((await during(() => t.click('#two'))).files.length, 1);
  await set({ allTypes: false, types: ['iso'] });
  assert.equal((await during(() => t.click('#two'))).files.length, 1);
});
test('made-up clicks and messages from the page do nothing', async () => {
  const r = await during(async () => {
    await t.eval(`zip.dispatchEvent(new MouseEvent('click',{bubbles:true,cancelable:true,altKey:true,ctrlKey:true}));0`);
    await L.sleep(300);
  });
  // The page may start an ordinary download, which goes the ordinary way and is not "forced".
  assert.ok(r.adds.length <= 1);
  assert.equal(await t.eval('typeof chrome==="undefined"||!chrome.runtime||!chrome.runtime.sendMessage'), true);
});
test('private window: the add-on does nothing', async () => {
  const { browserContextId } = await b.cmd('Target.createBrowserContext');
  const p = await b.open(`${site.base}/page`, { browserContextId });
  const r = await during(() => p.click('#zip'), { settle: 1500 });
  assert.deepEqual(r.adds, []);
  await b.cmd('Target.disposeBrowserContext', { browserContextId });
});

// ---- Menu, list, button, pages ----

const menu = (info) => swEval(`(async()=>{const [tab]=(await chrome.tabs.query({})).filter(x=>x.url?.endsWith('/page'));chrome.contextMenus.onClicked.dispatch({pageUrl:tab.url,frameId:0,editable:false,...${JSON.stringify(info)}},tab)})()`);
test('menu: link, linked picture, video', async () => {
  let r = await during(() => menu({ menuItemId: 'one', linkUrl: `${site.base}/other` }));
  assert.deepEqual([r.adds.length, r.adds[0].url, r.adds[0].referer], [1, `${site.base}/other`, `${site.base}/page`]);
  assert.match(r.adds[0].cookies[0].header, /sid=s3cret/);
  r = await during(() => menu({ menuItemId: 'one', mediaType: 'image', linkUrl: `${site.base}/other`, srcUrl: `${site.base}/p.png` }));
  assert.ok(r.adds[0].url.endsWith('/p.png'));
  r = await during(() => menu({ menuItemId: 'one', mediaType: 'video', srcUrl: 'blob:http://x/1' }));
  assert.equal(r.adds.length, 0);
});
test('link list: shows page data as text, filters, sends what is ticked', async () => {
  const before = (await b.targets()).map((x) => x.targetId);
  await menu({ menuItemId: 'all' });
  const p = await b.attach((await newTarget(before, /links\.html/)).targetId);
  await L.until('ready', () => p.eval('document.documentElement?.dataset.ready==="1"'));
  const names = () => p.eval(`[...document.querySelectorAll('li:not([hidden]) .name')].map(x=>x.textContent)`);
  assert.equal(await p.eval('group.value'), 'files');
  assert.ok((await names()).includes('<img src=x onerror="document.title=\'owned\'">'));
  assert.equal(await p.eval('document.querySelectorAll("li img").length'), 0);
  assert.ok(!(await names()).includes('Other page'));
  await p.size(820, 600);
  await p.eval(`document.querySelectorAll('li:not([hidden]) input')[0].click();document.querySelectorAll('li:not([hidden]) input')[1].click()`);
  await p.shot(join(SHOTS, 'link-picker.png'));
  await p.size(820, 600, true);
  await p.shot(join(SHOTS, 'link-picker-dark.png'));
  assert.equal(await p.eval('note.textContent'), '2 links ticked');
  await p.eval(`group.value='all';group.dispatchEvent(new Event('change'))`);
  assert.ok((await names()).includes('Other page'));
  await p.eval(`search.value='redirect';search.dispatchEvent(new Event('input'))`);
  assert.deepEqual(await names(), ['Redirect']);
  await p.eval('all.click()');
  L.setMode({ kind: 'refuse', error: 'closing' });
  await p.eval('send.click()');
  await L.until('error shown', () => p.eval('note.className==="bad"'));
  assert.equal(await p.eval('send.disabled'), false);
  L.setMode({ kind: 'ok' });
  const r = await during(() => p.eval('send.click()').catch(() => {}));
  assert.equal(r.adds.length, 3);
  await L.until('window closed', async () => !(await b.targets()).some((x) => x.url.includes('links.html')));
  assert.ok(!(await ctl.eval('chrome.storage.session.get(null).then(o=>Object.keys(o))')).some((k) => k.startsWith('links:')));
});
const buttonHost = () => t.eval(`(()=>{const h=[...document.documentElement.children].find(e=>e.tagName==='DIV');if(!h)return null;const r=h.getBoundingClientRect();return{x:r.x,y:r.y,w:r.width,h:r.height,root:h.shadowRoot===null}})()`);
const hover = async (sel) => { const { x, y } = await t.at(sel); await t.move(x - 20, y); await L.sleep(150); await t.move(x, y); await L.sleep(250); };
test('media button: appears on hover, closed to the page, sends the file', async () => {
  await t.move(700, 5); await L.sleep(900);
  assert.equal(await buttonHost(), null);
  await hover('#v');
  const h = await buttonHost();
  assert.ok(h && h.w > 120, JSON.stringify(h));
  assert.equal(h.root, true);
  const v = await t.eval('(()=>{const r=v.getBoundingClientRect();return{x:r.x,y:r.y,width:r.width,height:r.height}})()');
  await t.shot(join(SHOTS, 'media-button.png'), { x: 0, y: Math.max(0, v.y + await t.eval('scrollY') - 60), width: 620, height: 340 });
  assert.equal((await during(() => t.eval(`document.documentElement.lastElementChild.click()`))).adds.length, 0, 'made-up click');
  await hover('#v');
  await L.sleep(400);
  const r = await during(() => t.clickAt(h.x + 50, h.y + h.h / 2));
  assert.equal(r.adds.length, 1);
  assert.ok(r.adds[0].url.endsWith('/a.wav'));
  await L.sleep(2500);
});
test('media button: a page stylesheet cannot hide it; stays away once dismissed', async () => {
  await t.eval(`(()=>{const s=document.createElement('style');s.textContent='html>div{display:none!important;left:-999px!important}';document.head.append(s)})()`);
  await hover('#v');
  const h = await buttonHost();
  assert.ok(h.w > 120 && h.x > 0);
  await t.clickAt(h.x + h.w - 12, h.y + h.h / 2);
  await L.sleep(200);
  assert.equal(await buttonHost(), null);
  await hover('#v');
  assert.equal(await buttonHost(), null);
  await hover('#a');
  assert.ok(await buttonHost());
});
test('media button: off by setting and on excluded sites', async () => {
  for (const s of [{ mediaButton: false }, { excludedSites: ['127.0.0.1'] }, { enabled: false }]) {
    await set(s);
    await t.move(700, 5); await hover('#a');
    assert.equal(await buttonHost(), null, JSON.stringify(s));
  }
});
test('popup: connection, site switch, open, missing app', async () => {
  await b.cmd('Target.activateTarget', { targetId: t.id });
  const show = async () => {
    const before = (await b.targets()).map((x) => x.targetId);
    await swEval('chrome.action.openPopup()');
    const found = await L.until('popup', async () => (await b.targets()).find((x) => !before.includes(x.targetId) && /popup\.html/.test(x.url)));
    const p = await b.attach(found.targetId);
    await L.until('ready', () => p.eval('document.documentElement?.dataset.ready==="1"'));
    return p;
  };
  let p = await show();
  await L.until('connected', () => p.eval('headline.textContent==="Connected to Tidepull 0.4.0"'));
  assert.equal(await p.eval('siteLabel.textContent'), 'On 127.0.0.1');
  await p.shot(join(SHOTS, 'popup.png'));
  await p.eval('site.click()');
  await L.until('excluded', () => ctl.eval('chrome.storage.local.get("settings").then(s=>s.settings.excludedSites[0]==="127.0.0.1")'));
  await p.eval('site.click()');
  await L.until('included', () => ctl.eval('chrome.storage.local.get("settings").then(s=>s.settings.excludedSites.length===0)'));
  await p.eval('document.getElementById("open").click()').catch(() => {});
  await L.until('open sent', () => L.hostLog().some((l) => l.got?.type === 'open'));
  await L.until('popup closed', async () => !(await b.targets()).some((x) => /popup\.html/.test(x.url)));
  await L.hideHost();
  try {
    p = await show();
    await L.until('hint', () => p.eval('headline.textContent==="The Tidepull app was not found" && !advice.hidden'));
    await p.cmd('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: 'dark' }] });
    await p.shot(join(SHOTS, 'popup-missing-dark.png'));
    await p.eval('window.close()').catch(() => {});
  } finally { await L.useFakeHost(); }
});
test('options: saved, cleaned, clash refused', async () => {
  await b.cmd('Target.activateTarget', { targetId: ctl.id });
  await ctl.cmd('Page.reload'); await L.sleep(300);
  await L.until('ready', () => ctl.eval('document.documentElement?.dataset.ready==="1"'));
  const change = (id, v) => ctl.eval(`(()=>{const e=document.getElementById('${id}');e.value=${JSON.stringify(v)};e.dispatchEvent(new Event('change'))})()`);
  assert.equal(await ctl.eval('allTypes.checked && types.disabled'), true);
  await ctl.eval('allTypes.click()');
  await L.until('list on', () => ctl.eval('!types.disabled'));
  await change('types', '.ZIP, *.iso <script>');
  await change('excludedSites', 'https://www.Shop.test/x\nexample.com');
  await change('minSizeKb', '50');
  await L.until('saved', () => ctl.eval('chrome.storage.local.get("settings").then(({settings:s})=>JSON.stringify([s.types,s.excludedSites,s.minSizeKb])===JSON.stringify([["zip","iso"],["www.shop.test","example.com"],50]))'));
  await change('forceKey', 'alt');
  assert.equal(await ctl.eval('keyNote.hidden'), false);
  assert.equal(await ctl.eval('chrome.storage.local.get("settings").then(s=>s.settings.forceKey)'), 'ctrl+alt');
  await change('forceKey', 'ctrl+alt');
  await ctl.eval('resetTypes.click()');
  for (const dark of [false, true]) {
    await ctl.size(900, 1120, dark);
    await L.sleep(2300);
    await ctl.shot(join(SHOTS, `options${dark ? '-dark' : ''}.png`));
  }
  // Every control has a name for screen readers.
  const { nodes } = await ctl.cmd('Accessibility.getFullAXTree');
  const bad = nodes.filter((n) => ['textbox', 'switch', 'checkbox', 'button', 'combobox', 'spinbutton', 'searchbox'].includes(n.role?.value) && !n.name?.value);
  assert.deepEqual(bad.map((n) => n.role.value), []);
});

let failed = 0; let passed = 0;
try {
  for (const [name, fn] of tests) {
    if (!name.includes(only)) continue;
    L.setMode({ kind: 'ok' });
    await set({});
    await ctl.eval("chrome.storage.session.set({problem:''})");
    t = await b.open(`${site.base}/page`);
    try { await fn(); passed += 1; console.log(`ok    ${name}`); } catch (e) { failed += 1; console.log(`FAIL  ${name}\n${e.stack}`); }
    await t.close();
    for (const x of await b.targets()) if (x.url.includes('links.html')) await b.cmd('Target.closeTarget', { targetId: x.targetId }).catch(() => {});
  }
  if (b.errors.length) { failed += 1; console.log('FAIL  errors in the add-on or page:', [...new Set(b.errors)]); }
  const wrong = L.hostLog().filter((l) => l.origin && l.origin !== `chrome-extension://${L.ID}/`);
  if (wrong.length) { failed += 1; console.log('FAIL  host started by', wrong[0].origin); }
} finally {
  await b.stop();
  L.unregisterHost();
  site.close();
}
console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
