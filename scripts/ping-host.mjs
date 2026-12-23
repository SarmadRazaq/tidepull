// Asks the installed browser helper whether it reaches the app, the way a browser does.
import { spawn } from 'node:child_process';
import { join } from 'node:path';
const p = spawn(join(process.env.LOCALAPPDATA, 'Programs', 'Tidepull', 'tidepull-host.exe'),
  ['chrome-extension://clpjlmjhljigfionkipgjlipjngpiggg/'], { stdio: ['pipe', 'pipe', 'inherit'] });
const body = Buffer.from(JSON.stringify({ v: 1, type: 'ping' }));
const size = Buffer.alloc(4);
size.writeUInt32LE(body.length);
let got = Buffer.alloc(0);
p.stdout.on('data', (d) => { got = Buffer.concat([got, d]); if (got.length > 4) { console.log('helper answered:', got.subarray(4).toString()); p.stdin.end(); } });
p.on('close', () => { if (!got.length) console.log('no answer'); });
p.stdin.write(Buffer.concat([size, body]));
