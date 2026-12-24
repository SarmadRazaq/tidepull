// Talks to tidepull-host.exe. One port per request: an open port also keeps the service
// worker alive until the answer is in.
import { MAX_MESSAGE_BYTES } from './rules.js';

export const HOST = 'com.tidepull.host';

// Chrome stops waiting for a held download's file name after 15 seconds, so we give up a little
// earlier. That still leaves room for the app to start from cold on a slow disk.
export const ADD_TIMEOUT = 12_000;
const LATE_WINDOW = 30_000;

const HOST_CODES = ['bad_request', 'not_installed', 'no_answer', 'closing', 'refused'];

function connectError(text = '') {
  // The second wording of each is Firefox's.
  if (/not found|no such native application/i.test(text)) return 'host_missing';
  if (/forbidden|not permitted/i.test(text)) return 'host_forbidden';
  return 'host_failed';
}

function readReply(m) {
  if (!m || typeof m !== 'object' || m.v !== 1 || typeof m.ok !== 'boolean') return { ok: false, error: 'bad_reply' };
  if (m.ok) return { ok: true, version: typeof m.version === 'string' ? m.version.slice(0, 32) : '' };
  return { ok: false, error: HOST_CODES.includes(m.error) ? m.error : 'refused' };
}

/**
 * Sends one request and always resolves, to {ok:true,version} or {ok:false,error}.
 * `onLate` is called if the app says ok after we stopped waiting.
 */
export function request(body, { timeout = ADD_TIMEOUT, onLate } = {}) {
  return new Promise((resolve) => {
    const message = { v: 1, ...body };
    if (new TextEncoder().encode(JSON.stringify(message)).length > MAX_MESSAGE_BYTES) {
      resolve({ ok: false, error: 'too_big' });
      return;
    }
    let port;
    let timedOut = false;
    let timer;
    const finish = (result) => { clearTimeout(timer); resolve(result); };
    try {
      port = chrome.runtime.connectNative(HOST);
    } catch (e) {
      resolve({ ok: false, error: connectError(e?.message) });
      return;
    }
    port.onMessage.addListener((m) => {
      const reply = readReply(m);
      port.disconnect();
      if (timedOut) {
        clearTimeout(timer);
        if (reply.ok) onLate?.();
      } else finish(reply);
    });
    port.onDisconnect.addListener((p) => {
      // Firefox puts the reason on the port.
      const text = chrome.runtime.lastError?.message ?? p?.error?.message;
      finish({ ok: false, error: connectError(text) });
    });
    timer = setTimeout(() => {
      timedOut = true;
      resolve({ ok: false, error: 'timeout' });
      if (onLate) timer = setTimeout(() => port.disconnect(), LATE_WINDOW);
      else port.disconnect();
    }, timeout);
    try {
      port.postMessage(message);
    } catch {
      finish({ ok: false, error: 'host_failed' });
    }
  });
}

/** Plain words for every way it can fail: [headline, what to do]. */
export function explain(error) {
  switch (error) {
    case 'host_missing':
    case 'not_installed':
      return ['The Tidepull app was not found', 'Install Tidepull on this computer, then try again. Until then your browser downloads files itself.'];
    case 'host_forbidden':
      return ['The app does not accept this add-on', 'Use the add-on that came with your copy of Tidepull, or install Tidepull again.'];
    case 'closing':
      return ['Tidepull is closing', 'Wait a moment and try again.'];
    case 'timeout':
    case 'no_answer':
      return ['Tidepull did not answer', 'Open the app and try again. Your browser downloads files itself meanwhile.'];
    case 'refused':
      return ['Tidepull did not take the download', 'Check the app for a message.'];
    default:
      return ['Could not talk to Tidepull', 'Start the app again. If that does not help, install it again.'];
  }
}
