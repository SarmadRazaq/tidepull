// The add-on in a real Firefox, driven over WebDriver BiDi. Usage: node firefox.test.js [part of a test name]
// With TIDEPULL_REAL=1 it uses the real tidepull-host.exe and app instead of a stand-in: start that
// with hidden-desktop.ps1, with copies of both programs and a tidepull-host.dev.json in LAB\real.
// TIDEPULL_FIREFOX names firefox.exe; a copy unpacked from Mozilla's installer will do, nothing has
// to be installed. Firefox has one place for native hosts, so the test puts its own there while it
// runs and puts back what was there before.
import assert from 'node:assert/strict';
import { spawn, spawnSync, execFileSync } from 'node:child_process';
import { createServer } from 'node:net';
import { appendFileSync, cpSync, existsSync, mkdirSync, readFileSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import * as L from './lab.js';

const FIREFOX = process.env.TIDEPULL_FIREFOX;
if (!FIREFOX || !existsSync(FIREFOX)) throw new Error('set TIDEPULL_FIREFOX to firefox.exe');
const only = process.argv[2] ?? '';
const visible = Boolean(process.env.TIDEPULL_VISIBLE);
const GECKO_ID = JSON.parse(readFileSync(join(L.EXT, 'manifest.firefox.json'), 'utf8')).browser_specific_settings.gecko.id;
const UUID = '5b1f0a52-8f3e-4c6e-9d0b-7a1c2e3f4a5b';
const PAGES = `moz-extension://${UUID}/pages`;
const CTRL = '\uE009';

// ---- The add-on as Firefox gets it: the same files with Firefox's manifest ----
const ADDON = join(L.ROOT, 'firefox-addon');
rmSync(ADDON, { recursive: true, force: true });
mkdirSync(L.ROOT, { recursive: true });
cpSync(L.EXT, ADDON, { recursive: true });
renameSync(join(ADDON, 'manifest.firefox.json'), join(ADDON, 'manifest.json'));
// Only the add-on itself can open its pages, and the test needs one to ask the browser things.
// The list of links is opened from the toolbar or the menu, which a test cannot click.
appendFileSync(join(ADDON, 'background.js'), `
chrome.runtime.onInstalled.addListener(() => { chrome.tabs.create({ url: chrome.runtime.getURL('pages/options.html') }); });
chrome.runtime.onMessage.addListener((m, sender, respond) => {
  if (m?.type !== 'test-picker' || !sender.url?.startsWith(chrome.runtime.getURL(''))) return false;
  chrome.tabs.get(m.tabId).then((tab) => openPicker(tab)).then(respond, () => respond(null));
  return true;
});
`);

if (process.env.TIDEPULL_DEBUG) appendFileSync(join(ADDON, 'background.js'), "\nchrome.downloads.onCreated.addListener(async (item) => { await new Promise((r) => setTimeout(r, 800)); const record = requests.findEither(item.url); const st = await loadSettings(); chrome.storage.session.set({ dbg: { item, record, seen: [...requests.map.values()], why: decide(item, record, hints.find(item, record), st) } }); });\n");
// ---- Native host ----
const REG = 'HKCU\\Software\\Mozilla\\NativeMessagingHosts\\com.tidepull.host';
const KEPT = join(L.ROOT, 'firefox-host-before.json');
const regNow = () => {
  const r = spawnSync('reg', ['query', REG, '/ve'], { encoding: 'utf8' });
  return r.status === 0 ? (/REG_SZ\s+(.*)/.exec(r.stdout)?.[1].trim() ?? '') : null;
};
const regSet = (v) => execFileSync('reg', ['add', REG, '/ve', '/t', 'REG_SZ', '/d', v, '/f'], { stdio: 'ignore' });
function restoreHost() {
  if (!existsSync(KEPT)) return;
  const { before } = JSON.parse(readFileSync(KEPT, 'utf8'));
  if (before === null) spawnSync('reg', ['delete', REG, '/f'], { stdio: 'ignore' });
  else regSet(before);
  rmSync(KEPT);
}
// What a run that was stopped by force left behind.
restoreHost();
writeFileSync(KEPT, JSON.stringify({ before: regNow() }));
process.on('exit', restoreHost);
for (const s of ['SIGINT', 'SIGTERM']) process.on(s, () => process.exit(1));
let proc;
process.on('exit', () => { if (proc && proc.exitCode === null) spawnSync('taskkill', ['/PID', String(proc.pid), '/T', '/F']); });
function useFakeHost() {
  const cmd = join(L.ROOT, 'fake-host-firefox.cmd');
  writeFileSync(cmd, `@echo off\r\nset "TIDEPULL_FAKE_DIR=${L.ROOT}"\r\n"${process.execPath}" "${join(L.here, 'fake-host.js')}" %*\r\n`);
  const json = join(L.ROOT, 'com.tidepull.host.firefox.json');
  writeFileSync(json, JSON.stringify({ name: 'com.tidepull.host', description: 'test', path: cmd, type: 'stdio', allowed_extensions: [GECKO_ID] }));
  regSet(json);
}
const REAL = process.env.TIDEPULL_REAL ? join(L.ROOT, 'real') : '';
function useRealHost() {
  const json = join(REAL, 'com.tidepull.host.firefox.json');
  writeFileSync(json, JSON.stringify({ name: 'com.tidepull.host', description: 'test', path: join(REAL, 'tidepull-host.exe'), type: 'stdio', allowed_extensions: [GECKO_ID] }));
  regSet(json);
}
const appPids = () => execFileSync('powershell', ['-NoProfile', '-Command', `Get-Process Tidepull -ErrorAction SilentlyContinue | Where-Object Path -eq '${join(REAL, 'Tidepull.exe')}' | ForEach-Object Id; exit 0`], { encoding: 'utf8', windowsHide: true }).split(/\s+/).filter(Boolean).map(Number);
const hideHost = () => regSet(join(L.ROOT, 'no-such-host.json'));

// ---- Firefox ----
const freePort = () => new Promise((ok) => { const s = createServer(); s.listen(0, '127.0.0.1', () => { const { port } = s.address(); s.close(() => ok(port)); }); });
const profile = join(L.ROOT, `firefox-profile-${process.pid}`);
rmSync(profile, { recursive: true, force: true });
rmSync(L.DOWNLOADS, { recursive: true, force: true });
mkdirSync(profile, { recursive: true });
mkdirSync(L.DOWNLOADS, { recursive: true });
const prefs = {
  'browser.download.dir': L.DOWNLOADS,
  'browser.download.folderList': 2,
  'browser.download.useDownloadDir': true,
  'browser.download.always_ask_before_handling_new_types': false,
  'browser.download.alwaysOpenPanel': false,
  // So that the add-on's own pages have an address the test knows.
  'extensions.webextensions.uuids': JSON.stringify({ [GECKO_ID]: UUID }),
  'app.update.auto': false,
  'app.update.disabledForTesting': true,
  'browser.shell.checkDefaultBrowser': false,
  'datareporting.policy.dataSubmissionEnabled': false,
  'toolkit.telemetry.reportingpolicy.firstRun': false,
  'browser.aboutwelcome.enabled': false,
};
writeFileSync(join(profile, 'user.js'), Object.entries(prefs).map(([k, v]) => `user_pref(${JSON.stringify(k)}, ${JSON.stringify(v)});\n`).join(''));

// The other browsers' test reads the same list and must not find Firefox in it.
const hostList = join(L.ROOT, 'host.jsonl');
rmSync(hostList, { force: true });
process.on('exit', () => rmSync(hostList, { force: true }));
L.setMode({ kind: 'ok' });
// Firefox has a file of this size from this computer before the add-on hears of it, and then it is left alone.
const site = await L.startSite({ trickle: 1200 });
if (REAL) { assert.deepEqual(appPids(), [], 'no copy of the app left over'); useRealHost(); } else useFakeHost();
const port = await freePort();
proc = spawn(FIREFOX, ['--profile', profile, '--no-remote', '--remote-debugging-port', String(port), ...(visible ? [] : ['--headless']), '--width', '1100', '--height', '900', 'about:blank'], { stdio: 'ignore', windowsHide: !visible, env: { ...process.env, MOZ_REMOTE_ALLOW_SYSTEM_ACCESS: '1' } });
const ws = await L.until('Firefox', () => new Promise((ok) => {
  const w = new WebSocket(`ws://127.0.0.1:${port}/session`);
  w.onopen = () => ok(w); w.onerror = () => ok(null);
}), 60000);
let n = 0; const waiting = new Map();
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  const w = waiting.get(m.id);
  if (!w) return;
  waiting.delete(m.id);
  if (m.type === 'error') w.bad(new Error(`${w.method}: ${m.error}: ${m.message}`)); else w.ok(m.result);
};
const trace = process.env.TIDEPULL_TRACE ? (...a) => console.log('     ', ...a) : () => {};
const cmd = (method, params = {}) => {
  n += 1; const id = n;
  trace(method, JSON.stringify(params).slice(0, 120));
  ws.send(JSON.stringify({ id, method, params }));
  return new Promise((ok, bad) => {
    const timer = setTimeout(() => { waiting.delete(id); bad(new Error(`${method}: no answer from Firefox`)); }, 45000);
    waiting.set(id, { ok: (v) => { clearTimeout(timer); ok(v); }, bad: (e) => { clearTimeout(timer); bad(e); }, method });
  });
};
await cmd('session.new', { capabilities: {} });
const installed = await cmd('webExtension.install', { extensionData: { type: 'path', path: ADDON } });
assert.equal(installed.extension, GECKO_ID);

class Tab {
  static async open(url) {
    const { context } = await cmd('browsingContext.create', { type: 'tab' });
    await cmd('browsingContext.navigate', { context, url, wait: 'complete' });
    return new Tab(context);
  }
  constructor(context) { this.context = context; }
  /** The value of an expression, which may be a promise. Only what JSON can carry. */
  async eval(expression, userActivation = false) {
    const r = await cmd('script.evaluate', { expression: `(async()=>JSON.stringify(await (${expression})))()`, target: { context: this.context }, awaitPromise: true, userActivation });
    if (r.type !== 'success') throw new Error(r.exceptionDetails?.text ?? 'script failed');
    return r.result.type === 'string' ? JSON.parse(r.result.value) : undefined;
  }
  at(selector) {
    return this.eval(`(()=>{const e=document.querySelector(${JSON.stringify(selector)});e.scrollIntoView({block:'center'});const r=e.getBoundingClientRect();return{x:Math.round(r.x+Math.min(r.width/2,60)),y:Math.round(r.y+r.height/2)}})()`);
  }
  move(x, y) {
    return cmd('input.performActions', { context: this.context, actions: [{ type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' }, actions: [{ type: 'pointerMove', x: Math.round(x), y: Math.round(y) }] }] });
  }
  /** A real click, with a key held if one is named. */
  async clickAt(x, y, key) {
    const mouse = [{ type: 'pointerMove', x: Math.round(x), y: Math.round(y) }, { type: 'pointerDown', button: 0 }, { type: 'pointerUp', button: 0 }, { type: 'pause' }];
    const actions = [{ type: 'pointer', id: 'mouse', parameters: { pointerType: 'mouse' }, actions: mouse }];
    if (key) actions.unshift({ type: 'key', id: 'keys', actions: [{ type: 'keyDown', value: key }, { type: 'pause' }, { type: 'pause' }, { type: 'keyUp', value: key }] });
    await cmd('input.performActions', { context: this.context, actions });
    await cmd('input.releaseActions', { context: this.context });
  }
  async click(selector, key) { const { x, y } = await this.at(selector); await this.clickAt(x, y, key); }
  close() { return cmd('browsingContext.close', { context: this.context }).catch(() => {}); }
}

const pageOf = (end) => L.until(end, async () => {
  const { contexts } = await cmd('browsingContext.getTree', {});
  const c = contexts.find((x) => x.url === `${PAGES}/${end}`);
  return c ? new Tab(c.context) : null;
}, 20000);
const ctl = await pageOf('options.html');
await L.until('options page', () => ctl.eval('document.documentElement.dataset.ready==="1"').catch(() => false), 20000);
let t;
const set = (o) => ctl.eval(`chrome.storage.local.set({settings:${JSON.stringify(o)}})`).then(() => L.sleep(250));
const items = () => ctl.eval('chrome.downloads.search({}).then(a=>a.map(d=>({id:d.id,url:d.url,state:d.state,by:d.byExtensionId??null})))');
const partial = (x) => x.endsWith('.part');
const files = () => L.files().filter((x) => !partial(x));

/** Runs an action and reports the messages and files it led to once things are quiet. */
async function during(action, { settle = 1500 } = {}) {
  const a = L.adds().length; const f = files();
  const old = (await items()).map((i) => i.id);
  await action();
  let last = ''; let since = Date.now();
  while (Date.now() - since < settle) {
    await L.sleep(100);
    const now = JSON.stringify([L.adds().length, L.files()]);
    if (now !== last || L.files().some(partial)) { last = now; since = Date.now(); }
  }
  return { adds: L.adds().slice(a).flatMap((m) => m.items), files: files().filter((x) => !f.includes(x)), list: (await items()).filter((i) => !old.includes(i.id)) };
}
const taken = (r, end) => {
  assert.equal(r.adds.length, 1, 'one item sent');
  assert.ok(r.adds[0].url.endsWith(end), r.adds[0].url);
  assert.deepEqual(r.files, [], 'no file from the browser');
  assert.deepEqual(r.list, [], 'gone from the browser list');
};
const whole = (r, name) => {
  assert.equal(r.files.length, 1, JSON.stringify(r.files));
  assert.match(r.files[0], name);
  assert.equal(readFileSync(join(L.DOWNLOADS, r.files[0])).compare(L.FILE), 0, 'file is whole');
};
const left = (r, name) => { assert.deepEqual(r.adds, []); assert.deepEqual(r.files, [name]); };

let tests = [];
const test = (name, fn) => tests.push([name, fn]);

test('the add-on reaches the app', async () => {
  const r = await ctl.eval(`import('../lib/native.js').then(m=>m.request({type:'ping'}))`);
  assert.deepEqual(r, { ok: true, version: '0.4.0' });
  assert.equal(L.hostLog().at(-2).origin.endsWith('.json'), true, 'started the way Firefox starts a host');
});
test('normal link: taken, with name, referer and the cookies the browser sent', async () => {
  const r = await during(() => t.click('#zip'));
  taken(r, '/f/plain.zip');
  const [i] = r.adds;
  assert.deepEqual([i.file_name, i.referer], ['plain.zip', `${site.base}/page`]);
  assert.match(i.user_agent, /Firefox/);
  const sent = L.hits.filter((h) => h.path === '/f/plain.zip').at(-1).cookie.split('; ').sort();
  // Firefox sends this computer a cookie marked Secure over plain http, but does not give it to
  // add-ons for an http address. On the web such a cookie only travels over https.
  const plain = sent.filter((c) => c !== 'part=p1');
  assert.deepEqual(plain, ['only=files', 'sid=s3cret']);
  assert.equal(i.cookies.length, 1);
  assert.deepEqual(i.cookies[0].header.split('; ').sort(), plain);
});
test('cookies: none for another host, and only the origin as referer', async () => {
  const r = await during(() => t.click('#cross'));
  taken(r, '/f/cross.zip');
  assert.equal(r.adds[0].cookies, undefined);
  assert.equal(r.adds[0].referer, `${site.base}/`);
});
test('attachment of an unlisted type', async () => taken(await during(() => t.click('#att')), '/attach'));
test('redirect', async () => {
  const r = await during(() => t.click('#redir'));
  assert.equal(r.adds.length, 1);
  assert.match(r.adds[0].url, /\/(redir|f\/redirected\.zip)$/);
  assert.deepEqual([r.files, r.list], [[], []]);
});
test('download attribute', async () => taken(await during(() => t.click('#dl')), '/f/attr.zip'));
test('two downloads at once', async () => {
  L.setMode({ kind: 'ok', delay: 700 });
  const r = await during(async () => { await t.click('#two'); await L.sleep(150); await t.click('#three'); });
  assert.deepEqual(r.adds.map((i) => i.url.split('/').pop()).sort(), ['three.zip', 'two.zip']);
  assert.deepEqual(r.files, []);
});
test('a slowly arriving file is stopped in the browser', async () => {
  const r = await during(() => t.click('#drip'), { settle: 2500 });
  taken(r, '/drip/drip.zip');
});
test('POST stays', async () => left(await during(() => t.click('#post')), 'posted.zip'));
test('blob stays', async () => left(await during(() => t.click('#blob')), 'b.zip'));
for (const mode of [{ kind: 'refuse', error: 'refused' }, { kind: 'refuse', error: 'no_answer' }, { kind: 'junk' }, { kind: 'die' }]) {
  test(`host answers "${mode.error ?? mode.kind}": browser goes on, once`, async () => {
    L.setMode(mode);
    const r = await during(() => t.click('#zip'), { settle: 2500 });
    assert.equal(r.adds.length, 1);
    whole(r, /^plain.*\.zip$/);
  });
}
test('host missing: browser goes on, badge warns; taken again once it is back', async () => {
  hideHost();
  try {
    const r = await during(() => t.click('#three'), { settle: 2500 });
    assert.deepEqual(r.adds, []);
    whole(r, /^three.*\.zip$/);
    assert.equal(await ctl.eval('chrome.action.getBadgeText({})'), '!');
    // Known to be away: the next download is not even paused.
    const again = await during(() => t.click('#two'), { settle: 2500 });
    whole(again, /^two.*\.zip$/);
  } finally { useFakeHost(); }
  taken(await during(() => t.click('#zip')), '/f/plain.zip');
  assert.equal(await ctl.eval('chrome.action.getBadgeText({})'), '');
});
test('bypass key', async () => {
  // Firefox itself does nothing on a click with Alt held, so another key is tried here.
  await set({ bypassKey: 'ctrl' });
  const r = await during(() => t.click('#zip', CTRL), { settle: 2500 });
  assert.deepEqual(r.adds, []);
  whole(r, /^plain.*\.zip$/);
  taken(await during(() => t.click('#zip')), '/f/plain.zip');
});
test('off switch and badge', async () => {
  await set({ enabled: false });
  const r = await during(() => t.click('#zip'), { settle: 2500 });
  assert.deepEqual(r.adds, []);
  whole(r, /^plain.*\.zip$/);
  assert.equal(await ctl.eval('chrome.action.getBadgeText({})'), 'off');
});
test('excluded site and file types', async () => {
  await set({ excludedSites: ['127.0.0.1'] });
  assert.deepEqual((await during(() => t.click('#zip'), { settle: 2500 })).adds, []);
  await set({ allTypes: false, types: ['zip'] });
  assert.deepEqual((await during(() => t.click('#odd'), { settle: 2500 })).adds, []);
  taken(await during(() => t.click('#two')), '/f/two.zip');
});
const buttonHost = () => t.eval(`(()=>{const h=[...document.documentElement.children].find(e=>e.tagName==='DIV');if(!h)return null;const r=h.getBoundingClientRect();return{x:r.x,y:r.y,w:r.width,h:r.height,root:h.shadowRoot===null}})()`);
const hover = async (sel) => { const { x, y } = await t.at(sel); await t.move(x - 20, y); await L.sleep(150); await t.move(x, y); await L.sleep(400); };
test('media button: appears on hover, closed to the page, sends the file', async () => {
  await t.move(700, 5); await L.sleep(900);
  assert.equal(await buttonHost(), null);
  await hover('#v');
  const h = await L.until('button', buttonHost);
  assert.ok(h.w > 120 && h.root, JSON.stringify(h));
  await L.sleep(400);
  const r = await during(() => t.clickAt(h.x + 50, h.y + h.h / 2));
  assert.equal(r.adds.length, 1);
  assert.ok(r.adds[0].url.endsWith('/a.wav'));
});
test('a file that is there at once stays in the browser', async () => {
  const r = await during(() => t.click('#data'));
  assert.deepEqual(r.adds, []);
});
test('link list: collects the page and sends what is picked', async () => {
  const readable = await ctl.eval(`chrome.tabs.query({}).then(ts=>chrome.runtime.sendMessage({type:'test-picker',tabId:ts.find(x=>x.url?.endsWith('/page')).id}))`);
  assert.equal(readable, true);
  const list = await L.until('the list', async () => {
    const { contexts } = await cmd('browsingContext.getTree', {});
    const c = contexts.find((x) => x.url.startsWith(`${PAGES}/links.html`));
    return c ? new Tab(c.context) : null;
  });
  await L.until('rows', () => list.eval('document.body.innerText.includes("plain.zip")'));
  assert.equal(await list.eval('document.title.length>0 && !document.body.innerHTML.includes("<img src=x")'), true);
  await list.close();
  const sent = await ctl.eval(`import('../lib/browser.js').then(m=>m.sendLinks(['${site.base}/f/a.zip','${site.base}/f/b.zip','ftp://x/y'],{pageUrl:'${site.base}/page'}))`);
  assert.deepEqual(sent, { ok: true, sent: 2 });
});
test('popup and settings pages load', async () => {
  await ctl.eval(`chrome.tabs.create({url:'popup.html'}).then(()=>1)`);
  const p = await pageOf('popup.html');
  await L.until('popup', () => p.eval('document.documentElement.dataset.ready==="1"'));
  await L.until('connected', () => p.eval('document.getElementById("headline").textContent.startsWith("Connected to Tidepull")'));
  await p.close();
  assert.match(await ctl.eval('document.getElementById("private").textContent'), /private windows/);
});

if (REAL) {
  const gone = async (what) => { await L.sleep(500); await L.until(what, async () => (await items()).length === 0, 20000); };
  tests = [['the real app starts from cold, takes downloads and outlives the browser', async () => {
    let start = Date.now();
    await t.click('#zip');
    await gone('cold start');
    console.log(`      from cold: ${Date.now() - start} ms`);
    assert.equal(appPids().length, 1);
    start = Date.now();
    await t.click('#att');
    await gone('warm');
    console.log(`      with the app running: ${Date.now() - start} ms`);
    assert.deepEqual(files(), []);
    // Firefox ends the host, and everything in its job, when the add-on lets go of it.
    await L.sleep(3000);
    assert.equal(appPids().length, 1, 'the app goes on after the host is gone');
  }]];
}
let failed = 0; let passed = 0;
try {
  for (const [name, fn] of tests) {
    if (!name.includes(only)) continue;
    L.setMode({ kind: 'ok' });
    await set({});
    await ctl.eval("chrome.storage.session.set({problem:''})");
    t = await Tab.open(`${site.base}/page`);
    try { await fn(); passed += 1; console.log(`ok    ${name}`); } catch (e) { failed += 1; console.log(`FAIL  ${name}\n${e.stack}`); }
    await t.close();
  }
  const wrong = REAL ? [] : L.hostLog().filter((l) => l.origin && !l.origin.endsWith('.json'));
  if (wrong.length) { failed += 1; console.log('FAIL  host started by', wrong[0].origin); }
} finally {
  await cmd('browser.close').catch(() => {});
  await L.until('Firefox closed', () => proc.exitCode !== null || proc.signalCode !== null, 8000).catch(() => {});
  if (proc.exitCode === null && proc.signalCode === null) spawnSync('taskkill', ['/PID', String(proc.pid), '/T', '/F']);
  await L.sleep(300);
  try { rmSync(profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 }); } catch { /* left behind */ }
  site.close();
  if (REAL) {
    await L.sleep(1500);
    const alive = appPids();
    if (alive.length !== 1) { failed += 1; console.log('FAIL  the app did not outlive the browser'); } else console.log('ok    the app stays when the browser closes');
    for (const p of alive) spawnSync('taskkill', ['/PID', String(p), '/F']);
  }
}
console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
