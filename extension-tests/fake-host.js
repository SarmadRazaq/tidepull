// Stands in for tidepull-host.exe. How it answers comes from mode.json beside the log.
import { appendFileSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

const dir = process.env.TIDEPULL_FAKE_DIR;
const log = (o) => appendFileSync(join(dir, 'host.jsonl'), `${JSON.stringify({ t: Date.now(), ...o })}\n`);
let buf = Buffer.alloc(0);
const reply = (o) => {
  const b = Buffer.from(JSON.stringify(o));
  const n = Buffer.alloc(4);
  n.writeUInt32LE(b.length);
  process.stdout.write(Buffer.concat([n, b]));
};
process.stdin.on('data', (d) => {
  buf = Buffer.concat([buf, d]);
  while (buf.length >= 4 && buf.length >= 4 + buf.readUInt32LE(0)) {
    const n = buf.readUInt32LE(0);
    const m = JSON.parse(buf.subarray(4, 4 + n));
    buf = buf.subarray(4 + n);
    const mode = JSON.parse(readFileSync(join(dir, 'mode.json'), 'utf8'));
    log({ got: m, bytes: n, origin: process.argv[2] });
    if (mode.kind === 'die') process.exit(1);
    if (mode.kind === 'silent') return;
    const out = mode.kind === 'refuse' ? { v: 1, ok: false, error: mode.error ?? 'refused' }
      : mode.kind === 'junk' ? { hello: 'x' } : { v: 1, ok: true, version: '0.3.1' };
    setTimeout(() => { log({ replied: out.ok }); reply(out); }, mode.delay ?? 0);
  }
});
process.stdin.on('end', () => process.exit(0));
