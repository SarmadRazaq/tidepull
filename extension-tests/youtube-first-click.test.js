// Usage: node youtube-first-click.test.js [ms to wait before the mouse comes]
// One load of a real YouTube page in a window that can be seen: the first click, right after the
// button appears, must arrive. The fake host answers, so nothing is downloaded.
import { join } from 'node:path';
import * as L from './lab.js';
L.setMode({ kind: 'ok' });
const sent = () => L.hostLog().filter((l) => l.got?.type === 'video').map((l) => l.got.page.url);
const before = sent().length;
await L.useFakeHost();
process.on('exit', L.unregisterHost);
const b = await L.Browser.start({ visible: true, args: ['--mute-audio', '--window-size=1400,950'] });
let code = 1;
try {
  await L.until('worker', () => b.worker());
  const { targetId } = await b.cmd('Target.createTarget', { url: 'https://www.youtube.com/watch?v=aqz-KE-bpKQ' });
  const t = await b.attach(targetId);
  await L.until('player', () => t.eval(`Boolean(document.querySelector('#movie_player video'))`).catch(() => false), 40000);
  if (await t.eval(`/not a bot|unusual traffic/i.test(document.body.innerText)||location.hostname.startsWith('consent.')`)) throw new Error('YouTube shows a check');
  await L.sleep(Number(process.argv[2] ?? 3000));
  const look = () => t.eval(`(()=>{const h=[...document.querySelectorAll('div[popover]')].find(e=>e.style.zIndex==='2147483647');
    const p=document.querySelector('#movie_player').getBoundingClientRect(),r=h?.getBoundingClientRect(),d=document;
    return{t:performance.now()|0,px:p.x+p.width/2,py:p.y+p.height/2,ready:h?.style.pointerEvents==='auto',x:r?.x,y:r?.y,w:r?.width,h:r?.height,iw:innerWidth,dpr:devicePixelRatio,
      state:d.visibilityState,ad:!!d.querySelector('.ad-showing'),inert:d.documentElement.inert||!!d.querySelector('body[inert],ytd-app[inert]'),modal:d.querySelectorAll('dialog:modal').length,transition:!!d.activeViewTransition,
      over:r&&d.elementsFromPoint(r.x+20,r.y+10).slice(0,3).map(e=>e.tagName).join()}})()`);
  let i; let was = '';
  const end = Date.now() + 60000;
  for (let k = 0; Date.now() < end; k += 1) {
    i = await look();
    const now = JSON.stringify({ ...i, t: 0, px: 0, py: 0 });
    if (i.x !== undefined && now !== was) console.log(JSON.stringify(i));
    was = now;
    if (i.ready) break;
    await t.move(i.px + (k % 9) * 7, i.py);
    await L.sleep(40);
  }
  if (!i.ready) throw new Error('no button');
  await t.clickAt(i.x + 60, i.y + i.h / 2);
  await L.sleep(1200);
  const got = sent().slice(before);
  await t.shot(join(L.ROOT, 'shots', 'youtube-first-click.png'));
  code = got.length === 1 ? 0 : 1;
  console.log(code ? 'FAIL ' : 'ok   ', 'first click arrived:', got);
} catch (e) { console.log('FAIL ', e.message); } finally { await b.stop(); L.unregisterHost(); }
process.exit(code);
