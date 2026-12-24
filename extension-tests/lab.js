// A private Chromium with the add-on, a local web site and helpers. Nothing here touches the
// user's own browsers. Usage: node browser.test.js [name filter]
import { spawn, spawnSync, execFileSync } from 'node:child_process';
import { createServer } from 'node:http';
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

export const here = dirname(fileURLToPath(import.meta.url));
export const EXT = join(here, '..', 'extension');
export const ID = 'clpjlmjhljigfionkipgjlipjngpiggg';
// The newest Chromium that Playwright has installed (npx playwright install chromium).
function playwrightChromium() {
  const dir = join(process.env.LOCALAPPDATA ?? '', 'ms-playwright');
  const versions = existsSync(dir) ? readdirSync(dir).filter((n) => /^chromium-\d+$/.test(n)) : [];
  versions.sort((a, b) => Number(b.slice(9)) - Number(a.slice(9)));
  if (!versions.length) throw new Error('no Chromium: set TIDEPULL_CHROMIUM or run npx playwright install chromium');
  return join(dir, versions[0], 'chrome-win64', 'chrome.exe');
}
const CHROMIUM = process.env.TIDEPULL_CHROMIUM ?? playwrightChromium();
export const ROOT = process.env.TIDEPULL_LAB
  ?? join(tmpdir(), 'tidepull-lab');
export const DOWNLOADS = join(ROOT, 'downloads');
const REG = 'HKCU\\Software\\Chromium\\NativeMessagingHosts\\com.tidepull.host';
export const sleep = (ms) => new Promise((r) => { setTimeout(r, ms); });
export async function until(what, fn, ms = 8000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out: ${what}`);
    await sleep(60);
  }
}

// ---- Registry ----
let ownsReg = false;
export async function registerHost(manifestPath) {
  // An entry with our own path was left by a run that was stopped by force.
  const foreign = () => { const r = spawnSync('reg', ['query', REG, '/ve'], { encoding: 'utf8' }); return r.status === 0 && !r.stdout.includes(ROOT); };
  for (let i = 0; !ownsReg && foreign(); i += 1) {
    if (i === 60) throw new Error('the registry entry belongs to someone else');
    await sleep(5000);
  }
  execFileSync('reg', ['add', REG, '/ve', '/t', 'REG_SZ', '/d', manifestPath, '/f'], { stdio: 'ignore' });
  ownsReg = true;
}
export function unregisterHost() {
  if (ownsReg) execFileSync('reg', ['delete', REG, '/f'], { stdio: 'ignore' });
  ownsReg = false;
}
// As if Tidepull were not installed. Without an entry of its own, Chromium takes Chrome's, and
// then an installed Tidepull would be started for real.
export const hideHost = () => registerHost(join(ROOT, 'no-such-host.json'));
export async function useFakeHost() {
  const cmd = join(ROOT, 'fake-host.cmd');
  writeFileSync(cmd, `@echo off\r\nset "TIDEPULL_FAKE_DIR=${ROOT}"\r\n"${process.execPath}" "${join(here, 'fake-host.js')}" %*\r\n`);
  const json = join(ROOT, 'com.tidepull.host.json');
  writeFileSync(json, JSON.stringify({ name: 'com.tidepull.host', description: 'test', path: cmd, type: 'stdio', allowed_origins: [`chrome-extension://${ID}/`] }));
  await registerHost(json);
}
export const setMode = (m) => writeFileSync(join(ROOT, 'mode.json'), JSON.stringify(m));
const logFile = join(ROOT, 'host.jsonl');
export const hostLog = () => (existsSync(logFile) ? readFileSync(logFile, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l)) : []);
export const adds = () => hostLog().filter((l) => l.got?.type === 'add').map((l) => l.got);
export const files = () => (existsSync(DOWNLOADS) ? readdirSync(DOWNLOADS) : []);

// ---- Web site ----
export const hits = [];
export const FILE = Buffer.alloc(300_000, 7);
/** `trickle`: files arrive in two halves this many ms apart, for a browser that cannot hold a download. */
export async function startSite({ trickle = 0 } = {}) {
  const wav = Buffer.alloc(44 + 8000);
  wav.write('RIFF', 0); wav.writeUInt32LE(36 + 8000, 4); wav.write('WAVEfmt ', 8); wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20); wav.writeUInt16LE(1, 22); wav.writeUInt32LE(8000, 24); wav.writeUInt32LE(8000, 28);
  wav.writeUInt16LE(1, 32); wav.writeUInt16LE(8, 34); wav.write('data', 36); wav.writeUInt32LE(8000, 40); wav.fill(128, 44);
  const server = createServer((req, res) => {
    const u = new URL(req.url, 'http://x');
    hits.push({ method: req.method, path: u.pathname, cookie: req.headers.cookie ?? '', referer: req.headers.referer ?? '' });
    const html = (b, h = {}) => { res.writeHead(200, { 'content-type': 'text/html; charset=utf-8', ...h }); res.end(b); };
    const file = (h = {}) => {
      res.writeHead(200, { 'content-type': 'application/octet-stream', 'content-length': FILE.length, ...h });
      if (!trickle) { res.end(FILE); return; }
      res.write(FILE.subarray(0, FILE.length / 2));
      const t = setTimeout(() => res.end(FILE.subarray(FILE.length / 2)), trickle);
      res.on('close', () => clearTimeout(t));
    };
    const p = u.pathname;
    if (p === '/page') {
      const cross = `http://localhost:${server.address().port}`;
      return html(`<!doctype html><title>Test page</title><style>a,button,video,audio{display:block;margin:6px}</style>
        <a id=zip href="/f/plain.zip">Plain zip</a><a id=att href="/attach">Attachment</a><a id=redir href="/redir">Redirect</a>
        <a id=blank target=_blank href="/f/blank.zip">Blank</a><a id=dl download href="/f/attr.zip">Download attribute</a>
        <a id=odd href="/f/thing.qqq">Odd</a><a id=bare href="/f/noending">No ending</a><a id=pic download href="/f/pic.jpg">Picture</a>
        <a id=two href="/f/two.zip">Two</a><a id=three href="/f/three.zip">Three</a><a id=cached href="/cached/c.zip">Cached</a>
        <a id=drip href="/drip/drip.zip">Drip</a><a id=slow href="/late/late.zip">Late</a><a id=html href="/other">Other page</a><a id=cross href="${cross}/f/cross.zip">Cross</a>
        <a id=blob download="b.zip">Blob</a><a id=data download="d.zip" href="data:application/zip,xx">Data</a>
        <a id=evil href="/f/%3Cimg%20src=x%20onerror=alert(1)%3E.zip"><b>&lt;img src=x onerror="document.title='owned'"&gt;</b></a>
        <form id=f method=post action="/post"><button id=post>Post</button></form>
        <form id=g method=post action="/post303"><button id=post303>Post then get</button></form>
        <video id=v src="/a.wav" width=400 height=220 controls></video><video id=b width=400 height=220></video><audio id=a src="/a.wav" controls></audio>
        <script>blob.href=URL.createObjectURL(new Blob(['hello']));b.src=URL.createObjectURL(new MediaSource());</script>`,
      { 'set-cookie': ['sid=s3cret; HttpOnly; Path=/; SameSite=Lax', 'only=files; Path=/f', 'part=p1; Secure; HttpOnly; SameSite=None; Path=/; Partitioned'] });
    }
    if (p === '/ytembed') return html('<title>Blog</title><body style="margin:0"><iframe width=800 height=450 style="border:0" allow="autoplay; encrypted-media; fullscreen" src="https://www.youtube.com/embed/aqz-KE-bpKQ"></iframe>');
    if (p === '/other') return html('<title>Other</title><a href="/f/x.zip">x</a>');
    if (p === '/frame') return html(`<title>Frame</title><iframe id=fr width=600 height=500 src="/page"></iframe>`);
    if (p === '/swpage') return html('<title>SW</title><a id=made href="/made/up.zip">made</a><script>navigator.serviceWorker.register("/sw.js").then(()=>navigator.serviceWorker.ready).then(()=>{document.title="ready"})</script>');
    if (p === '/sw.js') { res.writeHead(200, { 'content-type': 'text/javascript' }); return res.end('self.addEventListener("activate",e=>e.waitUntil(clients.claim()));self.addEventListener("fetch",e=>{if(e.request.url.includes("/made/"))e.respondWith(new Response("made here",{headers:{"content-type":"application/octet-stream","content-disposition":"attachment; filename=up.zip"}}))})'); }
    if (p === '/a.wav') { res.writeHead(200, { 'content-type': 'audio/wav', 'content-length': wav.length }); return res.end(wav); }
    if (p === '/attach') return file({ 'content-disposition': 'attachment; filename="report.xyz"' });
    if (p === '/redir') { res.writeHead(302, { location: '/f/redirected.zip' }); return res.end(); }
    if (p === '/post303') { res.writeHead(303, { location: '/f/after-post.zip' }); return res.end(); }
    if (p === '/post') return file({ 'content-disposition': 'attachment; filename="posted.zip"' });
    if (p.startsWith('/cached/')) return file({ 'cache-control': 'max-age=3600' });
    if (p.startsWith('/late/')) { setTimeout(file, 2500); return undefined; }
    if (p.startsWith('/drip/')) {
      res.writeHead(200, { 'content-type': 'application/octet-stream', 'content-length': 40 * 20000 });
      let n = 0;
      const t = setInterval(() => { res.write(Buffer.alloc(20000)); if ((n += 1) === 40) { clearInterval(t); res.end(); } }, 500);
      res.on('close', () => clearInterval(t));
      return undefined;
    }
    if (p.startsWith('/f/')) return file();
    res.writeHead(404); return res.end();
  });
  await new Promise((r) => { server.listen(0, '127.0.0.1', r); });
  return { base: `http://127.0.0.1:${server.address().port}`, port: server.address().port, close: () => { server.closeAllConnections(); server.close(); } };
}

// ---- Browser ----
export class Browser {
  static async start({ ext = EXT, args = [], visible = false } = {}) {
    const b = new Browser();
    b.profile = join(ROOT, `profile-${process.pid}`);
    rmSync(b.profile, { recursive: true, force: true });
    rmSync(DOWNLOADS, { recursive: true, force: true });
    mkdirSync(join(b.profile, 'Default'), { recursive: true });
    mkdirSync(DOWNLOADS, { recursive: true });
    // Set in the profile, not over CDP: CDP's download control would replace the real one.
    writeFileSync(join(b.profile, 'Default', 'Preferences'), JSON.stringify({ download: { default_directory: DOWNLOADS, prompt_for_download: false }, extensions: { ui: { developer_mode: true } } }));
    b.proc = spawn(CHROMIUM, [...(visible ? ['--window-position=80,80'] : ['--headless=new']), `--user-data-dir=${b.profile}`, '--remote-debugging-port=0', '--no-first-run', '--no-default-browser-check',
      '--disable-component-update', '--disable-background-networking', '--disable-sync', '--window-size=1100,900', `--disable-extensions-except=${ext}`, `--load-extension=${ext}`, ...args, 'about:blank'], { stdio: 'ignore', windowsHide: !visible });
    const portFile = join(b.profile, 'DevToolsActivePort');
    const [port, path] = await until('devtools port', () => existsSync(portFile) && statSync(portFile).size > 10 && readFileSync(portFile, 'utf8').trim().split('\n'), 20000);
    b.ws = new WebSocket(`ws://127.0.0.1:${port}${path}`);
    b.n = 0; b.wait = new Map(); b.errors = [];
    await new Promise((ok, bad) => { b.ws.onopen = ok; b.ws.onerror = bad; });
    b.ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.id) { const w = b.wait.get(m.id); b.wait.delete(m.id); if (m.error) w.bad(new Error(`${w.method}: ${m.error.message}`)); else w.ok(m.result); return; }
      if (m.method === 'Runtime.exceptionThrown') b.errors.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
      if (m.method === 'Runtime.consoleAPICalled') b.errors.push(`console: ${m.params.args.map((a) => a.value ?? a.description).join(' ')}`);
      if (m.method === 'Log.entryAdded' && m.params.entry.level === 'error' && /chrome-extension|lastError/.test(JSON.stringify(m.params.entry))) b.errors.push(m.params.entry.text);
    };
    return b;
  }
  cmd(method, params = {}, sessionId = undefined) {
    this.n += 1; const id = this.n;
    this.ws.send(JSON.stringify({ id, method, params, sessionId }));
    return new Promise((ok, bad) => { this.wait.set(id, { ok, bad, method }); });
  }
  targets() { return this.cmd('Target.getTargets').then((r) => r.targetInfos); }
  async attach(targetId) {
    const { sessionId } = await this.cmd('Target.attachToTarget', { targetId, flatten: true });
    const t = new Tab(this, targetId, sessionId);
    await t.cmd('Runtime.enable'); await t.cmd('Log.enable').catch(() => {});
    return t;
  }
  async open(url, params = {}) {
    const { targetId } = await this.cmd('Target.createTarget', { url, ...params });
    const t = await this.attach(targetId);
    await t.cmd('Page.enable');
    await until(`load ${url}`, () => t.eval('document.readyState==="complete" && location.href!=="about:blank"').catch(() => false));
    return t;
  }
  worker() { return this.targets().then((ts) => ts.find((t) => t.type === 'service_worker' && t.url.includes(ID))); }
  async stop() {
    if (this.stopped) return;
    this.stopped = true;
    const done = () => this.proc.exitCode !== null || this.proc.signalCode !== null;
    // Its answer may never come: the connection closes with the browser.
    this.cmd('Browser.close').catch(() => {});
    await until('browser closed', done, 8000).catch(() => {});
    if (!done()) spawnSync('taskkill', ['/PID', String(this.proc.pid), '/T', '/F']);
    await sleep(300);
    // Windows may hold a file for a moment longer; the folder is only scratch.
    try { rmSync(this.profile, { recursive: true, force: true, maxRetries: 10, retryDelay: 300 }); } catch { /* left behind */ }
  }
}
export class Tab {
  constructor(b, id, session) { this.b = b; this.id = id; this.session = session; }
  cmd(m, p) { return this.b.cmd(m, p, this.session); }
  async eval(expression, userGesture = false) {
    const r = await this.cmd('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true, userGesture });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  }
  async at(selector) {
    return this.eval(`(()=>{const e=document.querySelector(${JSON.stringify(selector)});e.scrollIntoView({block:'center'});const r=e.getBoundingClientRect();return{x:r.x+Math.min(r.width/2,60),y:r.y+r.height/2}})()`);
  }
  move(x, y) { return this.cmd('Input.dispatchMouseEvent', { type: 'mouseMoved', x, y }); }
  async clickAt(x, y, modifiers = 0) {
    const p = { x, y, modifiers, button: 'left', clickCount: 1 };
    await this.cmd('Input.dispatchMouseEvent', { ...p, type: 'mousePressed' });
    await this.cmd('Input.dispatchMouseEvent', { ...p, type: 'mouseReleased' });
  }
  async click(selector, modifiers = 0) { const { x, y } = await this.at(selector); await this.clickAt(x, y, modifiers); }
  async shot(file, clip) {
    const { data } = await this.cmd('Page.captureScreenshot', { format: 'png', ...(clip ? { clip: { scale: 1, ...clip } } : {}) });
    writeFileSync(file, Buffer.from(data, 'base64'));
  }
  size(width, height, dark = false) {
    return Promise.all([this.cmd('Emulation.setDeviceMetricsOverride', { width, height, deviceScaleFactor: 1, mobile: false }),
      this.cmd('Emulation.setEmulatedMedia', { features: [{ name: 'prefers-color-scheme', value: dark ? 'dark' : 'light' }] })]);
  }
  close() { return this.b.cmd('Target.closeTarget', { targetId: this.id }).catch(() => {}); }
}
