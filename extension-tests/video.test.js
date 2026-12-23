// "Download this video": local pages that imitate YouTube, streaming sites, frames, protected and
// hostile pages. The real sites are never contacted: their names lead to this computer.
// Usage: node video.test.js [part of a test name]
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:https';
import { join } from 'node:path';
import * as L from './lab.js';

const only = process.argv[2] ?? '';
const SHOTS = join(L.ROOT, 'shots');
mkdirSync(SHOTS, { recursive: true });
const A = 'aaaaaaaaaaA'; const B = 'bbbbbbbbbbB'; const C = 'ccccccccccC'; const D = 'ddddddddddD';
const watch = (id) => `https://www.youtube.com/watch?v=${id}`;

// ---- Pages ----
const MSE = (sel, more = '') => `<script>for(const v of document.querySelectorAll('${sel}')){v.src=URL.createObjectURL(new MediaSource())}${more}</script>`;
const STYLE = '<style>body{margin:0;font:14px sans-serif}video{display:block;background:#345}.html5-video-player{position:relative;overflow:hidden}.ytp-chrome-bottom{position:absolute;bottom:0;left:0;right:0;height:48px;background:#0008}.ytp-chrome-top{position:absolute;top:0;left:0;right:0}</style>';
const player = (id, { w = 800, h = 450, cls = '', top = '', link = id } = {}) => `<div class="html5-video-player ${cls}" style="width:${w}px;height:${h}px"><video width=${w} height=${h}></video>
  <div class=ytp-chrome-top>${top || `<a class=ytp-title-link hidden href="/watch?v=${link}">t</a>`}</div><div class=ytp-chrome-bottom><button>Play</button></div></div>`;
const TOP = (id) => `<a class=ytp-title-link style="position:absolute;left:10px;top:10px;width:500px;height:40px;color:#fff" href="https://www.youtube.com/watch?v=${id}">A long title</a><button class=ytp-share style="position:absolute;right:10px;top:10px;width:120px;height:40px">Share</button>`;
const PREVIEW = (id, href) => `<ytd-video-preview style="display:block;position:relative;width:360px;height:200px"><div id=inline-preview-player class="html5-video-player ytp-inline-preview-mode" style="width:360px;height:200px"><video class=pv width=360 height=200></video></div>
  <a id=media-container-link style="position:absolute;inset:0" ${href ?? `href="/watch?v=${id}&pp=x"`}></a></ytd-video-preview>`;

const pages = {
  'www.youtube.com': (u) => {
    const v = u.searchParams.get('v') ?? '';
    if (u.pathname === '/watch') {
      const ad = u.searchParams.get('ad') ? 'ad-showing' : '';
      return `${STYLE}<title>${v} - YouTube</title><div style="height:56px">masthead</div><div id=movie_player_box>${player(v, { cls: ad, w: u.searchParams.get('theatre') ? 1080 : 800 })}</div>${PREVIEW(C)}<div id=nolink>${PREVIEW(C, 'data-x')}</div>
        <script>function go(id){history.pushState({},'','/watch?v='+id);document.title=id+' - YouTube'}</script>${MSE('video')}`;
    }
    if (u.pathname.startsWith('/shorts/')) return `${STYLE}<title>Short</title><div id=shorts-player class=html5-video-player style="width:400px;height:700px"><video width=400 height=700></video></div>${MSE('video')}`;
    if (u.pathname.startsWith('/embed/')) return `${STYLE}<title>Embedded - YouTube</title>${player(A, { w: 640, h: 360, top: TOP(u.searchParams.get('now') ?? u.pathname.split('/')[2]) })}${MSE('video')}`;
    return `${STYLE}<title>YouTube</title><ytd-miniplayer style="display:block">${player(D, { w: 400, h: 225 })}</ytd-miniplayer><div id=lonely><video width=400 height=225></video></div>${MSE('video')}`;
  },
  'www.netflix.com': () => `${STYLE}<title>Film</title><video width=640 height=360></video>${MSE('video')}`,
  'stream.test': (u) => {
    const p = u.pathname;
    if (p === '/player') return `${STYLE}<title>A film\n&amp; more</title><video id=m width=640 height=360></video><video id=tiny width=150 height=80></video>${MSE('video', "fetch('/low/720p.m3u8').then(()=>fetch('/hls/master.m3u8?k=1')).then(()=>fetch('/gone.m3u8')).then(()=>{document.body.dataset.done=1});")}`;
    if (p === '/frames') return `${STYLE}<title>Outer</title><p>text</p><iframe id=f width=700 height=420 src="https://stream.test/player?in=frame"></iframe><iframe id=y width=700 height=400 src="https://www.youtube.com/embed/${B}"></iframe>`;
    if (p === '/hlsfile') return `${STYLE}<title>H</title><video id=m width=640 height=360 src="/hls/native.m3u8"></video>`;
    if (p === '/keys') return `${STYLE}<title>K</title><video id=m width=640 height=360></video><video id=n width=640 height=360></video>${MSE('video', "navigator.requestMediaKeySystemAccess('org.w3.clearkey',[{initDataTypes:['cenc'],videoCapabilities:[{contentType:'video/mp4;codecs=\"avc1.42E01E\"'}]}]).then(a=>a.createMediaKeys()).then(k=>m.setMediaKeys(k)).then(()=>{document.body.dataset.done=1},e=>{document.body.dataset.done=String(e)});")}`;
    if (p === '/camera') return `${STYLE}<title>C</title><canvas id=c></canvas><video id=m width=640 height=360></video><script>onload=()=>{c.getContext("2d").fillRect(0,0,9,9);m.srcObject=c.captureStream(5)}</script>`;
    if (p === '/shadow') return `${STYLE}<title>S</title><x-player id=x style="display:block;width:640px;height:360px"></x-player><script>const r=x.attachShadow({mode:'open'});r.innerHTML='<video width=640 height=360></video><div style="position:absolute;inset:0 auto auto 0;width:640px;height:360px"></div>';r.querySelector('video').src=URL.createObjectURL(new MediaSource())</script>`;
    if (p === '/through') return `${STYLE}<title>T</title><div style="position:relative;width:640px;height:360px"><video id=m style="pointer-events:none" width=640 height=360></video><div style="position:absolute;inset:0"></div></div>${MSE('video')}`;
    if (p === '/hidden') return `${STYLE}<title>Z</title><div style="position:relative;width:640px;height:360px"><video id=m width=640 height=360 style="opacity:0;pointer-events:none"></video><div style="position:absolute;inset:0;background:#fff">Article</div></div>${MSE('video')}`;
    if (p === '/switch') return `${STYLE}<title>Player</title><video id=m width=640 height=360 muted></video><script>
      // Silent MP3 frames, so that the player really gets a length.
      const frames=new Uint8Array(417*80);for(let i=0;i<80;i++)frames.set([0xff,0xfb,0x90,0],i*417);
      window.start=async(sec)=>{const s=new MediaSource();const open=new Promise(r=>s.onsourceopen=r);m.src=URL.createObjectURL(s);await open;const b=s.addSourceBuffer('audio/mpeg');
        const known=new Promise(r=>m.addEventListener('loadedmetadata',r,{once:true}));b.appendBuffer(frames);await new Promise(r=>b.onupdateend=r);s.duration=sec;await known;await new Promise(r=>setTimeout(r,150));return m.duration};
      window.list=(p)=>fetch(p).then(()=>new Promise(r=>setTimeout(r,60)));
      window.play=async(p,sec)=>{await list(p);return start(sec)}</script>`;
    if (p === '/full') return `${STYLE}<title>F</title><div id=box style="width:640px;height:360px"><video id=m width=640 height=360></video></div>${MSE('video')}`;
    // Still settling when the mouse comes: for a while nothing can be hit, and then everything moves.
    if (p === '/late') return `${STYLE}<style>::view-transition-group(root){animation-duration:1.5s}</style><title>Late</title><div id=top style="height:20px"></div><video id=m width=640 height=360></video><script>
      let on=false;const how='${u.searchParams.get('how')}';
      const later=()=>{document.getElementById('top').style.height='60px';m.width=600};
      addEventListener('pointermove',()=>{if(on)return;on=true;setTimeout(()=>{if(how==='inert'){document.documentElement.inert=true;setTimeout(()=>{document.documentElement.inert=false;later()},1500)}else document.startViewTransition(()=>{}).finished.then(later)},20)})</script>${MSE('video')}`;
    if (p === '/hostile') return `${STYLE}<title>${'x'.repeat(900)}</title><video id=m width=640 height=360></video><script>const o=EventTarget.prototype.addEventListener;history.pushState({},'','/hostile?now=https://www.youtube.com/watch?v=${A}');
      window.attack=()=>{for(const t of ['pointermove','click'])m.dispatchEvent(new MouseEvent(t,{bubbles:true,clientX:300,clientY:200}));for(const e of document.documentElement.children)if(e.tagName==='DIV'){e.click();e.dispatchEvent(new MouseEvent('click',{bubbles:true,composed:true}))}window.postMessage({type:'video',url:'https://www.youtube.com/watch?v=${A}'},'*')}</script>${MSE('video')}`;
    return null;
  },
};
const key = join(L.ROOT, 'test-key.pem'); const cert = join(L.ROOT, 'test-cert.pem');
if (!existsSync(cert)) {
  const openssl = ['C:\\Program Files\\Git\\usr\\bin\\openssl.exe', 'C:\\Program Files\\Git\\mingw64\\bin\\openssl.exe'].find((p) => existsSync(p)) ?? 'openssl';
  // Its own settings file: Git's is not found outside its shell.
  const conf = join(L.ROOT, 'openssl.cnf');
  writeFileSync(conf, '[req]\ndistinguished_name=dn\n[dn]\n');
  execFileSync(openssl, ['req', '-config', conf, '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '30', '-subj', '/CN=tidepull-test', '-keyout', key, '-out', cert], { stdio: 'ignore' });
}
const server = createServer({ key: readFileSync(key), cert: readFileSync(cert) }, (req, res) => {
  const u = new URL(req.url, `https://${req.headers.host}`);
  const body = pages[u.hostname]?.(u);
  if (body) { res.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'set-cookie': 'login=s3cret; Path=/' }); res.end(`<!doctype html>${body}`); return; }
  if (/\.m3u8$/.test(u.pathname) && u.pathname !== '/gone.m3u8') { res.writeHead(200, { 'content-type': 'application/vnd.apple.mpegurl' }); res.end('#EXTM3U\n'); return; }
  res.writeHead(404); res.end();
});
await new Promise((r) => { server.listen(0, '127.0.0.1', r); });
const names = Object.keys(pages).concat('www.youtube-nocookie.com');
const rules = [...names.map((n) => `MAP ${n} 127.0.0.1:${server.address().port}`), 'MAP * ~NOTFOUND', 'EXCLUDE 127.0.0.1'].join(',');

// ---- Browser ----
L.setMode({ kind: 'ok' });
await L.useFakeHost();
process.on('exit', L.unregisterHost);
for (const s of ['SIGINT', 'SIGTERM']) process.on(s, () => process.exit(1));
const b = await L.Browser.start({ args: [`--host-resolver-rules=${rules}`, '--ignore-certificate-errors', '--disable-quic'] });
await L.until('worker', () => b.worker());
const ctl = await b.open(`chrome-extension://${L.ID}/pages/options.html`);
const set = (o) => ctl.eval(`chrome.storage.local.set({settings:${JSON.stringify(o)}})`).then(() => L.sleep(250));
const sent = () => L.hostLog().filter((l) => l.got?.type === 'video').map((l) => l.got);
const adds = () => L.adds().length;
let t;
const visit = async (url) => { if (t) await t.close(); t = await b.open(url); await L.sleep(250); return t; };

/** Our button wherever it is, with its words, seen through the closed shadow root by the debugger. */
export async function look(tab = t) {
  const { root } = await tab.cmd('DOM.getDocument', { depth: -1, pierce: true });
  const text = (n) => (n.nodeName === 'STYLE' ? '' : (n.nodeValue ?? '') + (n.children ?? []).map(text).join(''));
  const find = (n) => {
    if (n.nodeName === 'DIV' && n.shadowRoots?.[0]?.shadowRootType === 'closed') return n;
    for (const c of [...(n.children ?? []), ...(n.contentDocument ? [n.contentDocument] : [])]) { const r = find(c); if (r) return r; }
    return null;
  };
  const h = find(root);
  if (!h) return null;
  const { model } = await tab.cmd('DOM.getBoxModel', { backendNodeId: h.backendNodeId });
  const [x, y] = model.border;
  // While it waits to be seen it is in the page, but lets the mouse through.
  const ready = /pointer-events: auto/.test(h.attributes[h.attributes.indexOf('style') + 1]);
  return { ready, x, y, w: model.width, h: model.height, text: text(h.shadowRoots[0]).trim() };
}
const wiggle = async (x, y) => { await t.move(x - 15, y); await L.sleep(130); await t.move(x, y); await L.sleep(130); await t.move(x + 3, y); await L.sleep(250); };
const hover = async (sel, dy = 0) => {
  const r = await t.eval(`(()=>{const e=document.querySelector(${JSON.stringify(sel)});e.scrollIntoView({block:'nearest'});const r=e.getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2}})()`);
  await wiggle(r.x, r.y + dy);
  return look();
};
const away = async () => { await t.move(1040, 5); await L.sleep(130); await t.move(1045, 8); await L.sleep(900); };
const press = async (h) => {
  const n = sent().length;
  await L.sleep(400);
  await t.clickAt(h.x + 50, h.y + h.h / 2);
  await L.until('video message', () => sent().length > n, 5000);
  const m = sent().at(-1);
  await L.sleep(2700);
  assert.equal(sent().length, n + 1, 'sent once');
  return m.page;
};
const tests = [];
const test = (name, fn) => tests.push([name, fn]);

test('YouTube watch page: right address, title, no streams or cookies', async () => {
  await visit(`${watch(A)}&list=PL123&index=2&t=30s`);
  const h = await hover('#movie_player_box video');
  assert.match(h.text, /^Download this video/);
  await t.shot(join(SHOTS, 'video-youtube-like.png'));
  const page = await press(h);
  assert.deepEqual(Object.keys(page).sort(), ['title', 'url', 'user_agent']);
  assert.equal(page.url, watch(A));
  assert.equal(page.title, `${A} - YouTube`);
  assert.ok(!JSON.stringify(L.hostLog().at(-2)).includes('s3cret'));
});
test('YouTube: page changed without loading, address read at the click', async () => {
  await visit(watch(A));
  const h = await hover('#movie_player_box video');
  await t.eval(`go('${B}')`);
  const page = await press(h);
  assert.deepEqual([page.url, page.title], [watch(B), `${B} - YouTube`]);
});
test('YouTube: closed for one video, back for the next', async () => {
  await visit(watch(A));
  const h = await hover('#movie_player_box video');
  await t.clickAt(h.x + h.w - 12, h.y + h.h / 2); await L.sleep(200);
  assert.equal(await look(), null);
  assert.equal(await hover('#movie_player_box video'), null);
  await t.eval(`go('${B}')`);
  assert.ok(await hover('#movie_player_box video'));
});
test('YouTube before the start: the video is parked out of sight', async () => {
  await visit(watch(A));
  await t.eval(`(()=>{const v=document.querySelector('#movie_player_box video');v.removeAttribute('src');v.load();v.style.cssText='position:absolute;top:-450px'})()`);
  const h = await hover('#movie_player_box .html5-video-player');
  assert.ok(h.y > 56);
  assert.equal((await press(h)).url, watch(A));
});
test('YouTube theatre mode and shorts', async () => {
  await visit(`${watch(A)}&theatre=1`);
  assert.equal((await press(await hover('#movie_player_box video'))).url, watch(A));
  await visit(`https://www.youtube.com/shorts/${B}`);
  assert.equal((await press(await hover('video'))).url, watch(B));
});
test('YouTube: not during an advertisement', async () => {
  await visit(`${watch(A)}&ad=1`);
  assert.equal(await hover('#movie_player_box video'), null);
  await t.eval(`document.querySelector('.ad-showing').classList.remove('ad-showing')`);
  assert.ok(await hover('#movie_player_box video'));
});
test('YouTube previews: their own video, or no button', async () => {
  await visit(watch(A));
  const page = await press(await hover('.pv'));
  assert.equal(page.url, watch(C));
  assert.equal(page.title, undefined, 'not the title of the page\'s video');
  await away();
  assert.equal(await hover('#nolink .pv'), null);
  await visit('https://www.youtube.com/');
  assert.equal((await press(await hover('ytd-miniplayer video'))).url, watch(D));
  await away();
  assert.equal(await hover('#lonely video'), null);
});
test('YouTube embed: address, clear of title and share, follows its list', async () => {
  await visit(`https://www.youtube.com/embed/${A}`);
  const h = await hover('video');
  const over = await t.eval(`[...document.querySelectorAll('.ytp-title-link,.ytp-share')].some(e=>{const r=e.getBoundingClientRect();return r.left<${h.x + h.w}&&r.right>${h.x}&&r.top<${h.y + h.h}&&r.bottom>${h.y}})`);
  assert.equal(over, false);
  assert.equal((await press(h)).url, watch(A));
  await visit(`https://www.youtube.com/embed/${A}?list=PL1&now=${D}`);
  assert.equal((await press(await hover('video'))).url, watch(D));
  await visit(`https://www.youtube.com/embed/videoseries?list=PL1&now=${C}`);
  assert.equal((await press(await hover('video'))).url, watch(C));
});
test('streaming site: page address, master playlist first, failed ones left out', async () => {
  await visit('https://stream.test/player?id=5#part');
  await L.until('lists', () => t.eval('document.body.dataset.done==="1"'));
  const page = await press(await hover('#m'));
  assert.equal(page.url, 'https://stream.test/player?id=5');
  assert.equal(page.title, 'A film & more');
  assert.deepEqual(page.streams, ['https://stream.test/hls/master.m3u8?k=1', 'https://stream.test/low/720p.m3u8']);
  await away();
  assert.equal(await hover('#tiny'), null, 'too small to be a player');
});
test('streams survive a stopped worker and go when the page moves on', async () => {
  await visit('https://stream.test/player?id=6');
  await L.until('lists', () => t.eval('document.body.dataset.done==="1"'));
  await L.sleep(300);
  const w = await b.worker();
  await b.cmd('Target.closeTarget', { targetId: w.targetId });
  // Another event may start a new one at once; the old one is gone all the same.
  await L.until('worker stopped', async () => (await b.worker())?.targetId !== w.targetId);
  assert.equal((await press(await hover('#m'))).streams.length, 2);
  // Lists asked for just before a change may be the new video's, so this has to be a while later.
  await L.sleep(10_500);
  await t.eval(`history.pushState({},'','/player?id=7')`);
  await L.sleep(400);
  const page = await press(await hover('#m'));
  assert.equal(page.url, 'https://stream.test/player?id=7');
  assert.equal(page.streams, undefined);
  await t.close(); t = null;
  await L.until('forgotten', () => ctl.eval(`chrome.storage.session.get('streams').then(s=>!s.streams.docs.length)`));
});
test('stream of the video that plays: advert, next video, fetched ahead, address changes', async () => {
  await visit('https://stream.test/switch');
  const streams = async () => (await press(await hover('#m'))).streams?.map((x) => new URL(x).pathname);
  assert.equal(await t.eval("play('/advert.m3u8',15)"), 15);
  await t.eval("play('/one.m3u8',600)");
  assert.deepEqual(await streams(), ['/one.m3u8'], 'after the advert');
  await t.eval("play('/two.m3u8',700).then(()=>list('/ahead.m3u8'))");
  assert.deepEqual(await streams(), ['/two.m3u8', '/ahead.m3u8'], 'same address, other video');
  await t.eval("location.hash='comments';0");
  assert.equal((await streams())[0], '/two.m3u8', 'only a jump within the page');
  await t.eval("list('/three.m3u8').then(()=>{history.pushState({},'','/switch?v=3');return start(800)})");
  assert.deepEqual(await streams(), ['/three.m3u8'], 'list before the address');
  await t.eval("history.pushState({},'','/switch?v=4');start(900)");
  assert.equal(await streams(), undefined, 'a video without a list sends none');
});
test('frames: the frame\'s own address and streams', async () => {
  await visit('https://stream.test/frames');
  await L.sleep(800);
  const frame = async (id) => {
    const r = await t.eval(`(()=>{const r=document.getElementById('${id}').getBoundingClientRect();return{x:r.x,y:r.y}})()`);
    await wiggle(r.x + 300, r.y + 200);
    await L.sleep(400);
    return r;
  };
  let n = sent().length;
  let r = await frame('f');
  // 640 wide inside the frame, button in the right corner.
  await t.clickAt(r.x + 2 + 640 - 8 - 100, r.y + 2 + 8 + 14);
  await L.until('frame video', () => sent().length > n);
  assert.equal(sent().at(-1).page.url, 'https://stream.test/player?in=frame');
  assert.equal(sent().at(-1).page.streams.length, 2);
  await t.eval('scrollTo(0,400)'); await L.sleep(2800);
  n = sent().length;
  r = await frame('y');
  await t.clickAt(r.x + 2 + 640 - 8 - 100, r.y + 2 + 68 + 14);
  await L.until('embedded video', () => sent().length > n);
  assert.equal(sent().at(-1).page.url, watch(B));
});
test('a playlist as plain source', async () => {
  await visit('https://stream.test/hlsfile');
  const n = adds();
  const h = await hover('#m');
  assert.match(h.text, /^Download this video/);
  assert.equal((await press(h)).url, 'https://stream.test/hlsfile');
  assert.equal(adds(), n);
});
test('protected: service, keys set, encrypted event, camera, live', async () => {
  await visit('https://www.netflix.com/watch/1');
  assert.equal(await hover('video'), null);
  await visit('https://stream.test/keys');
  await L.until('keys', () => t.eval('document.body.dataset.done'));
  assert.equal(await t.eval('document.body.dataset.done'), '1');
  assert.equal(await hover('#m'), null);
  await away();
  assert.ok(await hover('#n'));
  await t.eval(`n.dispatchEvent(new Event('encrypted'))`);
  assert.equal(await look(), null, 'goes at once');
  assert.equal(await hover('#n'), null);
  await visit('https://stream.test/camera');
  assert.equal(await hover('#m'), null);
  await visit('https://stream.test/player');
  await t.eval(`(async()=>{const s=new MediaSource();m.src=URL.createObjectURL(s);await new Promise(r=>s.onsourceopen=r);s.addSourceBuffer('video/mp4;codecs="avc1.42E01E"');s.duration=Infinity;Object.defineProperty(m,'x',{value:s})})()`);
  if (await t.eval('m.duration===Infinity')) assert.equal(await hover('#m'), null);
});
test('players in shadow trees, with the mouse going through, and hidden ones', async () => {
  await visit('https://stream.test/shadow');
  assert.equal((await press(await hover('#x'))).url, 'https://stream.test/shadow');
  await visit('https://stream.test/through');
  assert.ok(await hover('#m'));
  await visit('https://stream.test/hidden');
  assert.equal(await hover('#m'), null);
});
test('full screen: works in a player, none on a bare video', async () => {
  for (const what of ['box', 'm']) {
    await visit('https://stream.test/full');
    await t.eval(`${what}.requestFullscreen().then(()=>1)`, true);
    await L.sleep(600);
    await wiggle(300, 200);
    const h = await look();
    // Nothing can be put into, or clicked over, a bare video that fills the screen.
    if (what === 'm') { assert.equal(h, null); continue; }
    assert.ok(h);
    await t.shot(join(SHOTS, 'video-fullscreen.png'));
    const page = await press(h);
    assert.equal(page.url, 'https://stream.test/full');
    await t.eval('document.exitFullscreen().catch(()=>0)').catch(() => {});
  }
});
test('hostile page: cannot press it, sees nothing, long title cut', async () => {
  await visit('https://stream.test/hostile');
  const n = sent().length;
  await t.eval('attack();0');
  const h = await hover('#m');
  await L.sleep(500);
  await t.eval('attack();0');
  await L.sleep(700);
  assert.equal(sent().length, n);
  assert.equal(await t.eval(`[...document.documentElement.children].some(e=>e.shadowRoot)`), false);
  const page = await press(h);
  assert.ok(page.url.startsWith('https://stream.test/hostile?now='));
  assert.equal(page.title.length, 300);
});
for (const how of ['transition', 'inert']) {
  test(`page that settles late (${how}): the first click on the button arrives`, async () => {
    await visit(`https://stream.test/late?how=${how}`);
    await wiggle(300, 200);
    const h = await L.until('button', async () => { const x = await look(); return x?.ready && x; }, 5000);
    const n = sent().length;
    await t.clickAt(h.x + 50, h.y + h.h / 2);
    await L.until('first click', () => sent().length > n, 1500);
    await L.sleep(2700);
  });
}
test('the button follows a player that moves, and a refused click does not remove it', async () => {
  await visit('https://stream.test/hostile');
  const a = await hover('#m');
  await t.eval("document.body.style.paddingTop='90px';0");
  await L.sleep(500);
  const c = await look();
  assert.ok(c.ready && Math.abs(c.y - a.y - 90) < 2, 'moved along');
  // Changed by the page in the very moment of the click.
  const n = sent().length;
  await t.eval("addEventListener('pointerdown',()=>{[...document.documentElement.children].find(e=>e.popover).style.setProperty('opacity','0.01','important')},{capture:true,once:true});0");
  await t.clickAt(c.x + 50, c.y + c.h / 2);
  await L.sleep(500);
  assert.equal(sent().length, n);
  const d = await look();
  assert.ok(d?.ready, 'back by itself');
  await press(d);
});
test('a button that appears under the pointer takes no click at once', async () => {
  await visit('https://stream.test/hostile');
  const h = await hover('#m');
  await away();
  assert.equal(await look(), null, 'gone');
  const n = sent().length;
  await t.eval("window.hit=0;addEventListener('click',e=>{if(e.target.popover)window.hit||=Date.now()},true);0");
  await t.move(h.x + 40, h.y + 10);
  for (let i = 0; i < 60 && sent().length === n; i += 1) { await t.clickAt(h.x + 45, h.y + 10); await L.sleep(40); }
  const took = Date.now() - await t.eval('window.hit');
  assert.equal(sent().length, n + 1);
  assert.ok(took >= 330 && took < 2000, `${took} ms`);
  await L.sleep(2700);
});
test('hostile page: a button changed or covered takes no click', async () => {
  await visit('https://stream.test/hostile');
  await t.eval("{const s=document.createElement('style');s.textContent='html>div,div{opacity:0!important;transform:scale(9)!important;filter:blur(9px)!important;clip-path:inset(50%)!important;visibility:hidden!important;pointer-events:none!important;zoom:3!important;translate:90px!important}';document.head.append(s)}0");
  const h = await hover('#m');
  assert.ok(h.w > 120 && h.w < 260, 'page styles do not reach it');
  await t.shot(join(SHOTS, 'video-hostile-styles.png'));
  assert.ok((await press(h)).url);
  const mine = '[...document.documentElement.children].find(e=>e.popover)';
  const attacks = {
    opacity: `${mine}.style.setProperty('opacity','0.01','important');0`,
    transform: `${mine}.style.setProperty('transform','scale(3)','important');0`,
    filter: `${mine}.style.setProperty('filter','opacity(0)','important');0`,
    clip: `${mine}.style.setProperty('clip-path','inset(0 90% 0 0)','important');0`,
    // Lets the mouse through, so only being looked at tells.
    cover: "{const c=document.createElement('div');c.id='cover';c.popover='manual';c.style.cssText='all:initial!important;position:fixed!important;inset:0!important;width:100%!important;height:100%!important;background:#fff!important;pointer-events:none!important;display:block!important';document.body.append(c);c.showPopover()}0",
  };
  for (const [name, js] of Object.entries(attacks)) {
    await visit('https://stream.test/hostile');
    const g = await hover('#m');
    await L.sleep(700);
    const n = sent().length;
    // Again in every frame: a single change would be put right.
    await t.eval(name === 'cover' ? js : `{const f=()=>{try{${js}}catch{}requestAnimationFrame(f)};f()}0`);
    await L.sleep(300);
    await t.clickAt(g.x + 50, g.y + g.h / 2);
    await L.sleep(500);
    assert.equal(sent().length, n, name);
  }
});
test('settings: off, button off, excluded site', async () => {
  for (const s of [{ enabled: false }, { mediaButton: false }, { excludedSites: ['stream.test'] }]) {
    await set(s);
    await visit('https://stream.test/player');
    assert.equal(await hover('#m'), null, JSON.stringify(s));
  }
});
test('no app: the button says so', async () => {
  await visit(watch(A));
  L.setMode({ kind: 'refuse', error: 'not_installed' });
  const h = await hover('#movie_player_box video');
  await L.sleep(400);
  await t.clickAt(h.x + 50, h.y + h.h / 2);
  await L.until('words', async () => (await look())?.text.startsWith('Tidepull is not answering'));
});
test('toolbar popup: this page\'s video', async () => {
  const popup = async () => {
    await b.cmd('Target.activateTarget', { targetId: t.id });
    const before = (await b.targets()).map((x) => x.targetId);
    if (!await b.worker()) await ctl.eval('chrome.storage.local.set({wake:Date.now()})');
    const w = await b.attach((await L.until('worker', () => b.worker())).targetId);
    await w.eval('chrome.action.openPopup()');
    const found = await L.until('popup', async () => (await b.targets()).find((x) => !before.includes(x.targetId) && /popup\.html/.test(x.url)));
    const p = await b.attach(found.targetId);
    await L.until('ready', () => p.eval('document.documentElement?.dataset.ready==="1"'));
    return p;
  };
  await visit('https://stream.test/frames');
  await L.sleep(800);
  let p = await popup();
  await L.sleep(400);
  await p.shot(join(SHOTS, 'popup.png'));
  let n = sent().length;
  await p.eval('video.click()').catch(() => {});
  await L.until('sent', () => sent().length > n);
  assert.equal(sent().at(-1).page.url, 'https://stream.test/frames');
  assert.equal(sent().at(-1).page.streams.length, 2, 'from the frame');
  await L.until('closed', async () => !(await b.targets()).some((x) => /popup\.html/.test(x.url)));
  await visit(watch(A));
  p = await popup();
  n = sent().length;
  await p.eval('video.click()').catch(() => {});
  await L.until('sent', () => sent().length > n);
  assert.equal(sent().at(-1).page.url, watch(A));
  for (const url of ['https://www.youtube.com/', 'https://www.netflix.com/watch/1']) {
    await visit(url);
    p = await popup();
    assert.equal(await p.eval('video.disabled'), true, url);
    await p.eval('window.close()').catch(() => {});
    await L.sleep(300);
  }
});

let passed = 0; let failed = 0;
try {
  for (const [name, fn] of tests) {
    if (!name.includes(only)) continue;
    L.setMode({ kind: 'ok' });
    await set({});
    try { await fn(); passed += 1; console.log(`ok    ${name}`); } catch (e) { failed += 1; console.log(`FAIL  ${name}\n${e.stack}`); }
  }
  const bad = [...new Set(b.errors)].filter((e) => !/MediaSource|play\(\)/.test(e));
  if (bad.length) { failed += 1; console.log('FAIL  errors in the add-on or page:', bad); }
} finally {
  await b.stop();
  L.unregisterHost();
  server.closeAllConnections(); server.close();
}
console.log(`\n${passed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
