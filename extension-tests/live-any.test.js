// Real sites, needs the internet: downloads whose first address the browser changes by itself.
import assert from 'node:assert/strict';
import * as L from './lab.js';

L.setMode({ kind: 'ok' });
const site = await L.startSite();
await L.useFakeHost();
process.on('exit', L.unregisterHost);
const b = await L.Browser.start();
let failed = 0;
try {
  await L.until('worker', () => b.worker());
  const t = await b.open(`${site.base}/page`);
  await L.sleep(500);
  for (const url of [
    'http://github.com/octocat/Hello-World/archive/refs/heads/master.zip', // http to https by the browser
    'https://github.com/git/git/archive/refs/tags/v2.0.0.tar.gz',
    'https://www.python.org/ftp/python/3.12.0/Python-3.12.0.tgz.asc',
  ]) {
    const n = L.adds().length; const f = L.files().length;
    await t.eval(`(()=>{const a=document.createElement('a');a.href=${JSON.stringify(url)};a.id='live';document.getElementById('live')?.remove();document.body.prepend(a);a.textContent='live'})()`);
    await t.click('#live');
    try {
      await L.until('handed over', () => L.adds().length > n, 15000);
      await L.sleep(500);
      assert.equal(L.adds().length, n + 1);
      assert.equal(L.files().length, f);
      console.log('ok   ', url, '->', L.adds().at(-1).items[0].url);
    } catch (e) { failed += 1; console.log('FAIL ', url, e.message); }
  }
} finally { await (b.stop ?? b.close)?.call(b); site.close(); }
process.exit(failed ? 1 : 0);
