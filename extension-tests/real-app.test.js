// The add-on, the real tidepull-host.exe and the real app. Start it with hidden-desktop.ps1.
// Needs copies of both programs and a tidepull-host.dev.json with its own data_dir in LAB\real.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import * as L from './lab.js';

const REAL = join(L.ROOT, 'real');
const ps = (...a) => execFileSync('powershell', ['-NoProfile', '-ExecutionPolicy', 'Bypass', ...a], { encoding: 'utf8', windowsHide: true }).trim();
const pids = () => ps('-Command', `Get-Process Tidepull -ErrorAction SilentlyContinue | Where-Object Path -eq '${join(REAL, 'Tidepull.exe')}' | ForEach-Object Id; exit 0`).split(/\s+/).filter(Boolean).map(Number);
const windows = (pid, png = '') => ps('-File', join(L.here, 'windows.ps1'), '-ProcessId', String(pid), ...(png ? ['-Png', png] : [])).split(/\r?\n/).filter(Boolean);

assert.deepEqual(pids(), [], 'no copy left over');
const site = await L.startSite();
const json = join(REAL, 'com.tidepull.host.json');
writeFileSync(json, JSON.stringify({ name: 'com.tidepull.host', description: 'test', path: join(REAL, 'tidepull-host.exe'), type: 'stdio', allowed_origins: [`chrome-extension://${L.ID}/`] }));
await L.registerHost(json);
process.on('exit', L.unregisterHost);
const b = await L.Browser.start();
let code = 0;
try {
  await L.until('worker', () => b.worker());
  const ctl = await b.open(`chrome-extension://${L.ID}/pages/options.html`);
  const list = () => ctl.eval('chrome.downloads.search({}).then(a=>a.map(d=>[d.url,d.state]))');
  const t = await b.open(`${site.base}/page`);
  const gone = async (what) => { await L.sleep(500); await L.until(what, async () => (await list()).length === 0, 15000); };

  let start = Date.now();
  await t.click('#zip');
  await gone('cold start');
  console.log(`ok    app started from cold and took the download in ${Date.now() - start} ms`);
  const [pid] = pids();
  await L.sleep(1500);
  console.log('      windows:', windows(pid, join(L.ROOT, 'shots', 'app.png')));
  const hit = L.hits.filter((h) => h.path === '/f/plain.zip');
  console.log('      requests for the file:', hit);
  assert.deepEqual(L.files(), []);

  start = Date.now();
  await t.click('#att');
  await gone('warm');
  console.log(`ok    second download with the app running: ${Date.now() - start} ms`);
  assert.equal(pids().length, 1);
  await L.sleep(1500);
  console.log('      windows:', windows(pid, join(L.ROOT, 'shots', 'app2.png')));

  spawnSync('taskkill', ['/PID', String(pid), '/F']);
  await L.sleep(800);
  await t.click('#odd'); await t.click('#bare');
  await gone('two at once, cold');
  assert.equal(pids().length, 1, 'one app');
  await L.sleep(1500);
  console.log('ok    two at once from cold, one app; windows:', windows(pids()[0]));
  assert.deepEqual(L.files(), []);
  assert.deepEqual(b.errors, []);
  await b.stop();
  assert.equal(pids().length, 1);
  console.log('ok    the app stays when the browser closes');
} catch (e) { code = 1; console.log('FAIL ', e); } finally {
  for (const p of pids()) spawnSync('taskkill', ['/PID', String(p), '/F']);
  await b.stop();
  L.unregisterHost();
  site.close();
}
process.exit(code);
