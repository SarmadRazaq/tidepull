// Visible: does the app's window come in front of the browser? Shows windows for some seconds.
// The browser must be the window in front when the link is clicked, or the result says nothing.
import { spawn, spawnSync, execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import * as L from './lab.js';
const REAL = join(L.ROOT, 'real');
const pids = () => execFileSync('powershell', ['-NoProfile', '-Command', `Get-Process Tidepull -ErrorAction SilentlyContinue | Where-Object Path -eq '${join(REAL, 'Tidepull.exe')}' | ForEach-Object Id; exit 0`], { encoding: 'utf8' }).split(/\s+/).filter(Boolean);
const json = join(REAL, 'com.tidepull.host.json');
writeFileSync(json, JSON.stringify({ name: 'com.tidepull.host', description: 'test', path: join(REAL, 'tidepull-host.exe'), type: 'stdio', allowed_origins: [`chrome-extension://${L.ID}/`] }));
const site = await L.startSite();
await L.registerHost(json);
process.on('exit', L.unregisterHost);
const b = await L.Browser.start({ visible: true });
try {
  await L.until('worker', () => b.worker());
  const t = await b.open(`${site.base}/page`);
  const log = [];
  const watch = spawn('powershell', ['-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', join(L.here, 'front.ps1'), '16'], { stdio: ['ignore', 'pipe', 'inherit'], windowsHide: true });
  watch.stdout.on('data', (d) => { process.stdout.write(d); log.push(...String(d).split(/\r?\n/).filter(Boolean)); });
  const front = () => log.at(-1) ?? '';
  await L.until('watcher', front, 8000);
  await t.cmd('Page.bringToFront');
  await L.until('the browser in front', () => front().includes('chromium'), 5000);
  const n = log.length;
  t.click('#zip').catch(() => {});
  console.log('clicked');
  const ok = await L.until('app in front', () => log.slice(n).some((l) => l.includes('Tidepull.exe')), 6000).catch(() => false);
  console.log(ok ? 'ok    the app came in front of the browser' : 'FAIL  the app did not come in front');
  console.log('app running:', pids(), 'requests:', L.hits.map((h) => h.path).join(' '));
  watch.kill();
} finally {
  for (const p of pids()) spawnSync('taskkill', ['/PID', p, '/F']);
  await b.stop(); L.unregisterHost(); site.close();
}
process.exit(0);
