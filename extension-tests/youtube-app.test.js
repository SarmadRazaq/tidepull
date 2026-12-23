// The whole way on real YouTube: button, real host, real app, real yt-dlp, finished file. Loads one
// page and one small film. Run with hidden-desktop.ps1; needs LAB\real as real-app.test.js does,
// and tools\yt-dlp.exe there.
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import * as L from './lab.js';
const REAL = join(L.ROOT, 'real');
const OUT = join(REAL, 'films');
const WANT = 'https://www.youtube.com/watch?v=aqz-KE-bpKQ';
rmSync(OUT, { recursive: true, force: true }); mkdirSync(OUT, { recursive: true });
const ps = (...a) => execFileSync('powershell', ['-NoProfile', '-ExecutionPolicy', 'Bypass', ...a], { encoding: 'utf8', windowsHide: true }).trim();
const pids = () => ps('-Command', `Get-Process Tidepull -ErrorAction SilentlyContinue | Where-Object Path -eq '${join(REAL, 'Tidepull.exe')}' | ForEach-Object Id; exit 0`).split(/\s+/).filter(Boolean);
const json = join(REAL, 'com.tidepull.host.json');
writeFileSync(json, JSON.stringify({ name: 'com.tidepull.host', description: 'test', path: join(REAL, 'tidepull-host.exe'), type: 'stdio', allowed_origins: [`chrome-extension://${L.ID}/`] }));
await L.registerHost(json);
process.on('exit', L.unregisterHost);
const b = await L.Browser.start({ visible: Boolean(process.env.VISIBLE), args: ['--mute-audio', '--window-size=1400,950'] });
let code = 1;
try {
  await L.until('worker', () => b.worker());
  const { targetId } = await b.cmd('Target.createTarget', { url: WANT });
  const t = await b.attach(targetId);
  await L.until('player', () => t.eval(`Boolean(document.querySelector('#movie_player video'))`).catch(() => false), 40000);
  await L.sleep(3000);
  if (await t.eval(`/not a bot|unusual traffic/i.test(document.body.innerText)`)) throw new Error('YouTube asks for proof');
  const p = await t.eval(`(()=>{const r=document.querySelector('#movie_player').getBoundingClientRect();return{x:r.x+r.width/2,y:r.y+r.height/2}})()`);
  await t.cmd('DOM.enable');
  let h = null;
  for (let i = 0; i < 40 && !h; i += 1) {
    await t.move(p.x + (i % 2) * 20, p.y); await L.sleep(800);
    const { nodes } = await t.cmd('DOM.getFlattenedDocument', { depth: -1, pierce: true });
    const n = nodes.find((x) => x.nodeName === 'DIV' && x.shadowRoots?.[0]?.shadowRootType === 'closed' && x.attributes?.includes('popover'));
    if (!n) continue;
    // Until it can take a click it is there but invisible; a person could not aim at it yet.
    const { object } = await t.cmd('DOM.resolveNode', { backendNodeId: n.backendNodeId });
    const look = (await t.cmd('Runtime.callFunctionOn', { objectId: object.objectId, returnByValue: true, functionDeclaration: 'function(){const s=getComputedStyle(this);return [s.opacity,s.pointerEvents,s.visibility].join()}' })).result.value;
    console.log('button', i, look);
    if (look !== '1,auto,visible') continue;
    h = (await t.cmd('DOM.getBoxModel', { backendNodeId: n.backendNodeId })).model;
  }
  if (!h) throw new Error('no button');
  let at = Date.now();
  await t.clickAt(h.border[0] + 60, h.border[1] + h.height / 2);
  const pid = await L.until('app', () => pids()[0], 15000);
  console.log(`clicked; app ${pid} after ${Date.now() - at} ms`);
  // End, Up: the smallest picture, just above "sound only".
  console.log('window:', ps('-File', join(L.here, 'video-window.ps1'), '-ProcessId', pid, '-Dir', OUT, '-Keys', '35,38', '-Png', join(L.ROOT, 'shots', 'youtube-window.png')), `${Date.now() - at} ms`);
  at = Date.now();
  const done = await L.until('finished file', () => { const f = readdirSync(OUT).filter((x) => /\.mp4$/.test(x)); return f.length && statSync(join(OUT, f[0])).size > 1e6 && f; }, 90000);
  await L.sleep(1500);
  console.log(`file after ${Date.now() - at} ms:`, readdirSync(OUT).map((f) => `${f} ${statSync(join(OUT, f)).size}`));
  console.log(execFileSync('ffprobe', ['-v', 'error', '-show_entries', 'stream=codec_name,height:format=duration', '-of', 'compact', join(OUT, done[0])], { encoding: 'utf8' }));
  console.log(ps('-File', join(L.here, 'windows.ps1'), '-ProcessId', pid, '-Png', join(L.ROOT, 'shots', 'youtube-done.png')));
  code = 0;
} catch (e) { console.log('FAIL ', e); } finally {
  for (const p of pids()) spawnSync('taskkill', ['/PID', p, '/T', '/F']);
  await b.stop(); L.unregisterHost();
}
process.exit(code);
