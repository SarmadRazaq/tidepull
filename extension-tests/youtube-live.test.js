// Loads two real YouTube pages in the test browser, signed out, and presses the button. The fake
// host answers, so nothing is downloaded. Stops if YouTube asks for proof of being a person.
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import * as L from './lab.js';
const ID = 'aqz-KE-bpKQ';
const WANT = `https://www.youtube.com/watch?v=${ID}`;
const SHOTS = join(L.ROOT, 'shots');
mkdirSync(SHOTS, { recursive: true });
L.setMode({ kind: 'ok' });
const site = await L.startSite();
await L.useFakeHost();
process.on('exit', L.unregisterHost);
const b = await L.Browser.start({ args: ['--mute-audio', '--window-size=1400,950'] });
const sent = () => L.hostLog().filter((l) => l.got?.type === 'video').map((l) => l.got.page);
let failed = 0;
const say = (ok, what) => { if (!ok) failed += 1; console.log(`${ok ? 'ok   ' : 'FAIL '} ${what}`); };
const button = async (t) => {
  await t.cmd('DOM.enable');
  const { nodes } = await t.cmd('DOM.getFlattenedDocument', { depth: -1, pierce: true });
  const h = nodes.find((n) => n.nodeName === 'DIV' && n.shadowRoots?.[0]?.shadowRootType === 'closed' && n.attributes?.includes('popover'));
  if (!h) return null;
  const { model } = await t.cmd('DOM.getBoxModel', { backendNodeId: h.backendNodeId });
  return { x: model.border[0], y: model.border[1], w: model.width, h: model.height };
};
const tryPage = async (t, name, point) => {
  const wall = await t.eval(`/not a bot|unusual traffic/i.test(document.body.innerText) || location.hostname.startsWith('consent.') || /sorry/.test(location.pathname)`);
  if (wall) { await t.shot(join(SHOTS, `youtube-${name}-wall.png`)); console.log(`STOP  ${name}: YouTube shows a check or consent page`); throw new Error('stop'); }
  const p = await t.eval(point);
  if (!p) { say(false, `${name}: no player`); return; }
  let h = null;
  // Advertisements hide the button; give them time to pass.
  for (let i = 0; i < 45 && !h; i += 1) { await t.move(p.x + (i % 2) * 20, p.y); await L.sleep(1000); h = await button(t); }
  await t.shot(join(SHOTS, `youtube-${name}.png`));
  say(Boolean(h), `${name}: button ${JSON.stringify(h)}`);
  if (!h) { console.log(await t.eval(`JSON.stringify([...document.querySelectorAll('video')].map(v=>[v.currentSrc.slice(0,30),v.duration,!!v.mediaKeys,v.closest('.html5-video-player')?.className]))`)); return; }
  const n = sent().length;
  await t.clickAt(h.x + 60, h.y + h.h / 2);
  await L.until('message', () => sent().length > n, 6000).catch(() => {});
  const page = sent()[n];
  say(page?.url === WANT, `${name}: host received ${JSON.stringify(page)}`);
  await L.sleep(2800);
};
const middle = `(()=>{const v=document.querySelector('#movie_player, .html5-video-player');if(!v)return null;const r=v.getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2}})()`;
try {
  await L.until('worker', () => b.worker());
  // Not waited for as a whole: YouTube goes on loading for long.
  const { targetId } = await b.cmd('Target.createTarget', { url: WANT });
  let t = await b.attach(targetId);
  await L.until('player', () => t.eval(`Boolean(document.querySelector('#movie_player video'))`).catch(() => false), 40000);
  await L.sleep(4000);
  const declined = await t.eval(`(()=>{const x=[...document.querySelectorAll('button')].find(e=>/^reject all$/i.test(e.innerText.trim())||/reject/i.test(e.getAttribute('aria-label')??''));x?.click();return Boolean(x)})()`);
  console.log(`      cookies ${declined ? 'declined' : 'not asked about'}`);
  await L.sleep(2000);
  await tryPage(t, 'watch', middle);
  const p = await t.eval(middle);
  await t.clickAt(p.x, p.y);
  await L.sleep(3000);
  console.log(`      playing: ${await t.eval(`!document.querySelector('#movie_player video').paused`)}`);
  await tryPage(t, 'playing', middle);
  await t.eval(`document.querySelector('.ytp-size-button')?.click()`); await L.sleep(1500);
  await tryPage(t, 'theatre', middle);
  await t.eval(`document.querySelector('.ytp-fullscreen-button')?.click()`, true); await L.sleep(2000);
  console.log(`      full screen: ${await t.eval('document.fullscreenElement?.tagName')}`);
  await tryPage(t, 'fullscreen', middle);
  await t.close();
  // As on somebody's blog: the frame is on another site than the page.
  t = await b.open(`${site.base}/ytembed`);
  await L.sleep(6000);
  await t.move(400, 200); await L.sleep(300); await t.move(420, 210); await L.sleep(800);
  await t.shot(join(SHOTS, 'youtube-embed-before.png'));
  await t.clickAt(320, 180); await L.sleep(4000);
  const f = (await b.targets()).find((x) => x.type === 'iframe' && x.url.includes('/embed/'));
  if (!f) say(false, 'embed: no frame');
  else {
    const e = await b.attach(f.targetId);
    const words = await e.eval('document.body.innerText.slice(0,300)');
    if (/not a bot/i.test(words)) { console.log('STOP  embed: YouTube asks for proof'); throw new Error('stop'); }
    let h = null;
    for (let i = 0; i < 45 && !h; i += 1) { await t.move(320 + (i % 2) * 20, 190); await L.sleep(1000); h = await button(e); }
    await t.shot(join(SHOTS, 'youtube-embed.png'));
    say(Boolean(h), `embed: button ${JSON.stringify(h)} ${h ? '' : words}`);
    if (h) {
      const o = await t.eval(`(()=>{const r=document.querySelector('iframe').getBoundingClientRect();return{x:r.x,y:r.y}})()`);
      const n = sent().length;
      await t.clickAt(o.x + h.x + 60, o.y + h.y + h.h / 2);
      await L.until('message', () => sent().length > n, 6000).catch(() => {});
      say(sent()[n]?.url === WANT, `embed: host received ${JSON.stringify(sent()[n])}`);
    }
  }
} catch (e) { if (e.message !== 'stop') { failed += 1; console.log('FAIL ', e); } } finally {
  await b.stop(); L.unregisterHost(); site.close();
}
process.exit(failed ? 1 : 0);
