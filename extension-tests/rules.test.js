import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import * as R from '../extension/lib/rules.js';

const U = 'https://files.example.com/a/setup.zip';
const seen = (over = {}) => {
  const log = new R.RequestLog();
  log.note({ requestId: '1', url: U, method: 'GET', tabId: 7, type: 'main_frame', responseHeaders: [], ...over });
  return log.find(over.url ?? U, over.url ?? U);
};
const item = (over = {}) => ({ id: 1, url: U, finalUrl: U, filename: 'setup.zip', state: 'in_progress', totalBytes: 5e6, fileSize: 5e6, referrer: 'https://www.example.org/page', ...over });
const S = (over = {}) => R.normaliseSettings({ allTypes: false, ...over });
const ALL = R.normaliseSettings({});
const why = (i, r, h, s) => { const d = R.decide(i, r, h, s); return `${d.take ? 'take' : 'leave'}:${d.why}`; };

test('takes a listed type and leaves others', () => {
  assert.equal(why(item(), seen(), null, S()), 'take:type');
  const page = 'https://a.test/page.html';
  assert.equal(why(item({ url: page, finalUrl: page, filename: 'page.html' }), seen({ url: page }), null, S()), 'leave:type');
});
test('by default every type is taken, but not a page being saved', () => {
  for (const filename of ['x.xyz', 'noext', 'photo.jpg', 'notes.txt', 'data.json']) assert.equal(why(item({ url: 'https://a.test/get', finalUrl: 'https://a.test/get', filename }), seen({ url: 'https://a.test/get' }), null, ALL), 'take:all');
  const page = item({ filename: 'p.html', mime: 'text/html' });
  assert.equal(why(page, seen(), null, ALL), 'leave:page');
  assert.equal(why(page, seen({ type: 'other' }), null, ALL), 'take:all');
  assert.equal(why(item(), seen({ method: 'POST' }), null, ALL), 'leave:method');
  assert.equal(why(item(), seen(), 'bypass', ALL), 'leave:bypass');
  assert.equal(R.normaliseSettings({ types: ['zip'], enabled: true }).allTypes, true);
});
test('a redirect made by the browser itself keeps the first address', () => {
  const log = new R.RequestLog();
  const http = U.replace('https', 'http');
  log.note({ requestId: '1', url: http, method: 'GET', type: 'main_frame' });
  log.note({ requestId: '1', url: U, method: 'GET', type: 'main_frame', responseHeaders: [] });
  assert.ok(log.find(http, U));
  const quiet = new R.RequestLog();
  quiet.note({ requestId: '1', url: U, method: 'GET' });
  assert.ok(quiet.find(http, U));
  assert.equal(quiet.find('http://files.example.com/other', U), null);
  quiet.note({ requestId: '2', url: http, method: 'GET' });
  assert.equal(quiet.find(U, http), null);
});
test('the name from the browser beats the address', () => {
  const url = 'https://a.test/get.zip';
  assert.equal(why(item({ url, finalUrl: url, filename: 'notes.txt' }), seen({ url }), null, S()), 'leave:type');
  const bare = 'https://a.test/get';
  assert.equal(why(item({ url: bare, finalUrl: bare, filename: 'x.7z' }), seen({ url: bare }), null, S()), 'take:type');
});
test('attachments of any type, unless switched off', () => {
  const rec = seen({ responseHeaders: [{ name: 'Content-Disposition', value: 'attachment; filename=x.xyz' }] });
  const i = item({ filename: 'x.xyz' });
  assert.equal(why(i, rec, null, S()), 'take:attachment');
  assert.equal(why(i, rec, null, S({ attachments: false })), 'leave:type');
  assert.ok(!R.isAttachment('inline; filename="attachment"'));
  assert.ok(R.isAttachment('ATTACHMENT'));
});
test('POST, unseen, blob, data and other extensions stay', () => {
  assert.equal(why(item(), seen({ method: 'POST' }), 'force', S()), 'leave:method');
  assert.equal(why(item(), null, 'force', S()), 'leave:unseen');
  assert.equal(why(item({ url: 'blob:https://a.test/1' }), seen(), null, S()), 'leave:scheme');
  assert.equal(why(item({ url: 'data:text/plain,x' }), seen(), null, S()), 'leave:scheme');
  assert.equal(why(item({ byExtensionId: 'x' }), seen(), 'force', S()), 'leave:extension');
});
test('a POST that redirects to a GET still counts as a POST', () => {
  const log = new R.RequestLog();
  log.note({ requestId: '5', url: 'https://a.test/form', method: 'POST' });
  log.note({ requestId: '5', url: U, method: 'GET' });
  assert.equal(log.find('https://a.test/form', U).safe, false);
});
test('request log: newest wins, both ends must match, old and excess ones go', () => {
  const log = new R.RequestLog(2, 1000);
  log.note({ requestId: '1', url: U, method: 'POST' }, 0);
  log.note({ requestId: '2', url: U, method: 'GET' }, 10);
  assert.equal(log.find(`${U}#x`, U, 20).safe, true);
  assert.equal(log.find(U, 'https://b.test/', 20), null);
  assert.equal(log.find(U, U, 5000), null);
  log.note({ requestId: '3', url: 'https://b.test/', method: 'GET' }, 30);
  assert.equal(log.map.size, 2);
});
test('off, bypass, excluded site and size', () => {
  assert.equal(why(item(), seen(), null, S({ enabled: false })), 'leave:off');
  assert.equal(why(item(), seen(), 'force', S({ enabled: false })), 'leave:off');
  assert.equal(why(item(), seen(), 'bypass', S()), 'leave:bypass');
  for (const site of ['example.com', 'example.org']) assert.equal(why(item(), seen(), null, S({ excludedSites: [site] })), 'leave:site');
  assert.equal(why(item(), seen({ initiator: 'https://shop.test' }), null, S({ excludedSites: ['shop.test'] })), 'leave:site');
  assert.equal(why(item(), seen(), 'force', S({ excludedSites: ['example.com'] })), 'take:force');
  assert.equal(why(item(), seen(), null, S({ minSizeKb: 10_000 })), 'leave:small');
  assert.equal(why(item({ totalBytes: -1, fileSize: -1 }), seen(), null, S({ minSizeKb: 10_000 })), 'take:type');
});
test('site matching is by whole labels', () => {
  assert.ok(R.hostMatches('a.example.com', 'example.com'));
  assert.ok(!R.hostMatches('notexample.com', 'example.com'));
  assert.ok(!R.hostMatches('', 'example.com'));
  assert.deepEqual(R.parseSites('https://www.Ex.com/p, *.b.org\nftp://x.y bad host* müller.de b.org'), ['www.ex.com', 'b.org', 'bad', 'xn--mller-kva.de']);
});
test('settings from storage are repaired', () => {
  const s = S({ enabled: 'yes', types: ['.ZIP', '*.7z', '<b>', 'zip'], minSizeKb: -4, bypassKey: 'alt', forceKey: 'alt', excludedSites: 5 });
  assert.deepEqual([s.enabled, s.types, s.minSizeKb, s.forceKey, s.excludedSites], [true, ['zip', '7z'], 0, 'none', []]);
  assert.deepEqual(R.normaliseSettings(null), { ...R.DEFAULTS });
  assert.deepEqual(S({ types: [] }).types, []);
});
test('addresses', () => {
  assert.equal(R.webUrl('https://a.test/x#y'), 'https://a.test/x');
  for (const bad of ['javascript:alert(1)', 'file:///c:/x', 'blob:https://a/1', '', null, {}, `https://a/${'x'.repeat(17000)}`]) assert.equal(R.webUrl(bad), null);
  assert.equal(R.urlExtension('https://a.test/b%2Ezip?x=.exe'), 'zip');
  assert.equal(R.urlExtension('https://a.test/%zz.rar'), 'rar');
  assert.equal(R.baseName('C:\\x\\y\u0001.zip'), 'y.zip');
  assert.equal(R.baseName('..'), '');
});
test('click hints: by address for minutes, by tab for seconds, cleared by a plain click', () => {
  const h = new R.ClickHints();
  h.set(7, 'bypass', U, 0);
  assert.equal(h.find({ url: U }, null, 60_000), 'bypass');
  assert.equal(h.find({ url: 'https://b.test/' }, { tabId: 7 }, 5000), 'bypass');
  assert.equal(h.find({ url: 'https://b.test/' }, { tabId: 7 }, 11_000), null);
  assert.equal(h.find({ url: 'https://b.test/' }, { tabId: 8 }, 5000), null);
  h.set(7, 'clear');
  assert.equal(h.find({ url: U }, null, 1), null);
});
test('referer follows the default policy', () => {
  assert.equal(R.refererFor('https://u:p@a.test/x?q#h', 'https://a.test/f'), 'https://a.test/x?q');
  assert.equal(R.refererFor('https://a.test/x', 'https://b.test/f'), 'https://a.test/');
  assert.equal(R.refererFor('https://a.test/x', 'http://a.test/f'), undefined);
  assert.equal(R.refererFor('file:///x', 'http://a.test/f'), undefined);
});
test('menu target', () => {
  const link = 'https://a.test/page'; const src = 'https://a.test/p.jpg'; const zip = 'https://a.test/a.zip';
  const t = R.DEFAULTS.types;
  assert.equal(R.menuTarget({ linkUrl: zip }, t), zip);
  assert.equal(R.menuTarget({ linkUrl: zip, srcUrl: src, mediaType: 'image' }, t), zip);
  assert.equal(R.menuTarget({ linkUrl: link, srcUrl: src, mediaType: 'image' }, t), src);
  assert.equal(R.menuTarget({ srcUrl: 'blob:https://a.test/1', mediaType: 'video' }, t), null);
  assert.equal(R.menuTarget({ linkUrl: 'javascript:1' }, t), null);
});
test('cookies: partitions and dangerous characters', () => {
  const part = (topLevelSite, x) => ({ topLevelSite, hasCrossSiteAncestor: x });
  const jar = [
    { name: 'a', value: '1' }, { name: '', value: 'bare' }, { name: 'x', value: 'y\r\nZ: 1' },
    { name: 'own', value: '1', partitionKey: part('https://example.com', false) },
    { name: 'frame', value: '1', partitionKey: part('https://top.test', true) },
    { name: 'wrong', value: '1', partitionKey: part('https://ple.com', false) },
  ];
  assert.equal(R.cookieHeader(jar, U, U), 'a=1; bare; own=1');
  assert.equal(R.cookieHeader(jar, U, 'https://www.top.test/'), 'a=1; bare; frame=1');
  assert.equal(R.cookieHeader(jar, U, 'http://www.top.test/'), 'a=1; bare');
});
test('an item the app would refuse is cleaned or dropped', () => {
  assert.equal(R.cleanItem({ url: 'ftp://a/' }), null);
  assert.equal(R.cleanItem(null), null);
  const big = 'x'.repeat(33_000);
  assert.deepEqual(R.cleanItem({
    url: U, referer: 'about:blank', user_agent: 'a\u0085b', size: -1, mime: 5, file_name: '',
    cookies: [{ url: U, header: big }, { url: 'about:blank', header: 'a=b' }, { url: U, header: 'a=b\r\nX: y' }, { url: U, header: '' }, null, { url: U, header: 'ok=1' }],
  }), { url: U, cookies: [{ url: U, header: 'ok=1' }] });
  const full = { url: U, referer: 'https://a.test/', user_agent: 'UA', file_name: 'a', mime: 'b/c', size: 5 };
  assert.deepEqual(R.cleanItem(full), full);
});
test('batches keep to count and bytes', () => {
  assert.deepEqual(R.batches(Array(1201).fill({ url: 'u' })).map((b) => b.length), [500, 500, 201]);
  const big = Array(5).fill({ url: 'é'.repeat(200) });
  for (const b of R.batches(big, 500, 900)) assert.ok(new TextEncoder().encode(JSON.stringify(b)).length <= 902);
  assert.throws(() => R.batches([{ url: 'x'.repeat(100) }], 5, 50), RangeError);
});
test('links from pages are checked', () => {
  assert.deepEqual(R.cleanLinks([null, 5, { url: 'javascript:1' }, { url: 'http://a/#1', text: 3 }, { url: 'http://a/#2', text: ' x \n y ' }]), [{ url: 'http://a/', text: 'x y' }]);
  assert.deepEqual(R.cleanLinks('x'), []);
  assert.equal(R.cleanLinks(Array.from({ length: 5000 }, (_, i) => ({ url: `http://a/${i}` }))).length, R.MAX_LINKS);
});
test('rate limit', () => {
  const l = new R.RateLimit(2, 100);
  assert.deepEqual([l.allow(1, 0), l.allow(1, 1), l.allow(1, 2), l.allow(2, 2), l.allow(1, 150)], [true, true, false, true, true]);
});
test('no file uses risky calls', () => {
  const src = (f) => readFileSync(new URL(`../extension/${f}`, import.meta.url), 'utf8');
  for (const f of ['background.js', 'content.js', 'lib/sites.js', 'lib/rules.js', 'lib/native.js', 'lib/browser.js', 'pages/popup.js', 'pages/options.js', 'pages/links.js']) {
    assert.doesNotMatch(src(f), /innerHTML|outerHTML|insertAdjacentHTML|document\.write|eval\(|new Function|console\.|fetch\(|XMLHttpRequest|importScripts/, f);
  }
});

test('YouTube addresses', () => {
  const want = 'https://www.youtube.com/watch?v=aqz-KE-bpKQ';
  for (const a of ['https://www.youtube.com/watch?v=aqz-KE-bpKQ&list=PL1&index=3&t=9s#x', 'https://m.youtube.com/watch?app=desktop&v=aqz-KE-bpKQ',
    'https://www.youtube.com/shorts/aqz-KE-bpKQ?feature=share', 'https://www.youtube-nocookie.com/embed/aqz-KE-bpKQ?autoplay=1', 'https://youtu.be/aqz-KE-bpKQ?si=1']) assert.equal(R.youTubeVideo(a), want, a);
  for (const a of ['https://www.youtube.com/', 'https://www.youtube.com/watch', 'https://www.youtube.com/watch?v=short', 'https://www.youtube.com/watch?v=aqz-KE-bpKQ%0a--exec',
    'https://www.youtube.com/embed/videoseries?list=PL1', 'https://www.youtube.com/embed/live_stream?channel=x', 'https://www.youtube.com/live/aqz-KE-bpKQ', 'https://www.youtube.com/@x/aqz-KE-bpKQ',
    'https://notyoutube.com/watch?v=aqz-KE-bpKQ', 'https://youtube.com.evil.test/watch?v=aqz-KE-bpKQ', 'javascript:youtube.com/watch?v=aqz-KE-bpKQ', '', null]) assert.equal(R.youTubeVideo(a), null, String(a));
});
test('protected services', () => {
  for (const h of ['www.netflix.com', 'www.disneyplus.com', 'tv.apple.com', 'open.spotify.com']) assert.ok(R.isProtected(h), h);
  for (const h of ['www.youtube.com', 'vimeo.com', 'www.apple.com', 'notnetflix.com', 'www.twitch.tv']) assert.ok(!R.isProtected(h), h);
});
test('video message: the address belongs to the sender', () => {
  const v = (sender, claimed, more) => R.videoPage({ sender, claimed, userAgent: 'UA', ...more });
  assert.deepEqual(v('https://a.test/v/1', 'https://a.test/v/2#x'), { url: 'https://a.test/v/2', user_agent: 'UA' });
  assert.equal(v('https://a.test/v/1', 'https://b.test/').url, 'https://a.test/v/1');
  assert.equal(v('https://a.test/v/1', 'https://www.youtube.com/watch?v=aqz-KE-bpKQ').url, 'https://a.test/v/1');
  assert.equal(v('https://a.test/v/1', 'javascript:1').url, 'https://a.test/v/1');
  assert.equal(v('https://www.youtube.com/', 'https://a.test/'), null);
  assert.equal(v('https://www.youtube.com/', undefined), null);
  assert.equal(v('https://www.youtube.com/', 'https://www.youtube.com/watch?v=aqz-KE-bpKQ&pp=1').url, 'https://www.youtube.com/watch?v=aqz-KE-bpKQ');
  assert.equal(v('https://www.netflix.com/watch/1', 'https://www.netflix.com/watch/1'), null);
  assert.equal(v('chrome://settings/', undefined), null);
});
test('video message: title and streams are cleaned', () => {
  const p = R.videoPage({ sender: 'https://a.test/', title: `  a\u0000b\n${'\u{1F600}'.repeat(400)}`, userAgent: 'a\nb', streams: ['ftp://x/', 5, ...Array.from({ length: 9 }, (_, i) => `https://a.test/${i}.m3u8`)] });
  assert.equal([...p.title].length, 300);
  assert.ok(p.title.startsWith('a b \u{1F600}'));
  assert.equal(p.user_agent, undefined);
  assert.equal(p.streams.length, 5);
  assert.equal(R.videoPage({ sender: 'https://a.test/', title: { x: 1 } }).title, undefined);
  assert.equal(R.videoPage({ sender: 'https://a.test/', title: 'a\ud800b' }).title, 'a b');
});
const C = 'https://c.test';
const log = (rows, more = {}) => {
  const s = new R.StreamLog();
  for (const [path, timeStamp, over] of rows) s.note({ url: C + path, tabId: 1, frameId: 0, documentId: 'A', statusCode: 200, timeStamp, ...over });
  if (more.moved) s.moved(1, 'https://a.test/#next', more.moved);
  return s;
};
const got = (s, marks) => s.ofDocument('A', marks).map((u) => u.slice(C.length));
/** [time, duration, after a load?] for each time the player got a new length. */
const player = (settled, load = 0) => ({ settled, load, pending: false });
const SEC = 1000;

test('stream log: per document, bounded, survives saving', () => {
  const s = log([['/720p.m3u8', 1], ['/x.m3u8?t=1', 2], ['/hls/master.m3u8', 3], ['/frame.mpd', 4, { documentId: 'B', frameId: 4 }]]);
  const bad = { url: C + '/e.m3u8', tabId: 1, frameId: 0, documentId: 'A', statusCode: 200, timeStamp: 5 };
  for (const o of [{ url: C + '/page?u=a.m3u8' }, { statusCode: 404 }, { documentId: undefined }, { tabId: -1 }]) assert.ok(!s.note({ ...bad, ...o }));
  assert.deepEqual(got(s), ['/hls/master.m3u8', '/x.m3u8?t=1', '/720p.m3u8']);
  assert.deepEqual(s.ofDocument('B'), [C + '/frame.mpd']);
  assert.deepEqual(s.ofDocument(undefined), []);
  const again = new R.StreamLog(JSON.parse(JSON.stringify(s)));
  assert.deepEqual(again.ofTab(1), [C + '/hls/master.m3u8', C + '/x.m3u8?t=1', C + '/720p.m3u8', C + '/frame.mpd']);
  assert.ok(again.moved(1, 'https://a.test/v', 60_000));
  assert.ok(!again.moved(1, 'https://a.test/v', 60_001));
  assert.deepEqual(again.ofTab(1), []);
  assert.ok(s.drop(1));
  assert.deepEqual(s.toJSON(), { docs: [], pages: [] });
  const big = new R.StreamLog({ docs: [{ id: 'old', urls: ['x'] }] }, { docs: 3, perDoc: 2, chars: 300 });
  for (let d = 0; d < 9; d += 1) for (let i = 0; i < 9; i += 1) big.note({ ...bad, tabId: d, url: C + '/' + i + '.m3u8', documentId: String(d), timeStamp: d * 10 + i });
  assert.equal(big.docs.length, 3);
  assert.equal(big.docs[0].lists.length, 2);
  big.note({ ...bad, url: C + '/' + 'x'.repeat(290) + '.m3u8', documentId: 'L' });
  assert.equal(big.docs.length, 1);
});
test('streams, nothing known of the player: newest first, never lost to the limit', () => {
  assert.deepEqual(got(log([['/preroll.m3u8', 1], ['/one.m3u8', 2], ['/two.m3u8', 3]])), ['/two.m3u8', '/one.m3u8', '/preroll.m3u8']);
  assert.equal(got(log([['/ad/master.m3u8', 1], ['/film.m3u8', 9 * SEC]]))[0], '/film.m3u8', 'a good name does not beat a newer list');
  const eight = got(log(Array.from({ length: 8 }, (_, i) => ['/v' + i + '/master.m3u8', i * SEC])));
  assert.deepEqual([eight.length, eight[0]], [5, '/v7/master.m3u8']);
  // A quality of the same film is not a newer film.
  assert.equal(got(log([['/film/index.m3u8', 1], ['/film/720p/index.m3u8', 2], ['/film/1080p.m3u8', 60 * SEC]]))[0], '/film/index.m3u8');
  // Watched again: asked for again, so newest again.
  assert.equal(got(log([['/one.m3u8', 1], ['/two.m3u8', 2 * SEC], ['/one.m3u8', 9 * SEC]]))[0], '/one.m3u8');
});
test('streams follow the player: after an advert, on one address', () => {
  const s = log([['/ad.m3u8', 1 * SEC], ['/one.m3u8', 20 * SEC], ['/two.m3u8', 60 * SEC]]);
  const marks = player([[2 * SEC, 15, true], [21 * SEC, 600, true], [61 * SEC, 700, true]]);
  assert.deepEqual(got(s, marks), ['/two.m3u8'], 'earlier videos are not even a second choice');
  // The film was asked for before the advert played, and starts after it without a new request.
  assert.equal(got(log([['/film.m3u8', 1 * SEC], ['/ad.m3u8', 2 * SEC]]), player([[3 * SEC, 15, true], [20 * SEC, 600, true]]))[0], '/film.m3u8');
  // The advert's list came first, and the film's while it was starting.
  assert.equal(got(log([['/ad.m3u8', 1 * SEC], ['/film.m3u8', 2 * SEC]]), player([[3 * SEC, 15, true], [20 * SEC, 600, true]]))[0], '/film.m3u8');
  // Film, advert in the middle, film again from what the player kept.
  assert.equal(got(log([['/film.m3u8', 1 * SEC], ['/ad.m3u8', 50 * SEC]]), player([[2 * SEC, 600, true], [51 * SEC, 15, true], [70 * SEC, 600, true]]))[0], '/film.m3u8');
});
test('streams follow the player: the next video, only fetched ahead, comes second', () => {
  assert.deepEqual(got(log([['/one.m3u8', 1 * SEC], ['/next.m3u8', 90 * SEC]]), player([[2 * SEC, 600, true]])), ['/one.m3u8', '/next.m3u8']);
  // Then it plays, minutes later.
  assert.deepEqual(got(log([['/one.m3u8', 1 * SEC], ['/next.m3u8', 90 * SEC]]), player([[2 * SEC, 600, true], [400 * SEC, 500, true]])), ['/next.m3u8']);
});
test('streams follow the player: one source used on, small corrections, unnamed qualities', () => {
  assert.equal(got(log([['/one.m3u8', 1 * SEC], ['/two.m3u8', 60 * SEC]]), player([[2 * SEC, 600, true], [61 * SEC, 700, false]]))[0], '/two.m3u8');
  assert.equal(got(log([['/one.m3u8', 1 * SEC], ['/next.m3u8', 60 * SEC]]), player([[2 * SEC, 600, true], [90 * SEC, 602, false]]))[0], '/one.m3u8');
  assert.deepEqual(got(log([['/film/index.m3u8', 1000], ['/film/index_1.m3u8', 1200], ['/film/index_2.m3u8', 1300]]), player([[1500, 600, true]]))[0], '/film/index.m3u8');
  // A better quality of film one, asked for late, is not film two.
  assert.equal(got(log([['/one/a.m3u8', 1 * SEC], ['/one/hi/a.m3u8', 40 * SEC], ['/two/a.m3u8', 60 * SEC]]), player([[2 * SEC, 600, true], [61 * SEC, 700, true]]))[0], '/two/a.m3u8');
});
test('streams: the player is loading something new', () => {
  const s = log([['/one.m3u8', 1 * SEC], ['/two.m3u8', 60 * SEC]]);
  assert.deepEqual(got(s, { settled: [[2 * SEC, 600, true]], load: 60 * SEC, pending: true }), ['/two.m3u8']);
  assert.deepEqual(got(log([['/one.m3u8', 1 * SEC]]), { settled: [[2 * SEC, 600, true]], load: 60 * SEC, pending: true }), []);
});
test('streams and address changes', () => {
  const one = ['/one.m3u8', 1 * SEC]; const first = [2 * SEC, 600, true];
  // Only the address says that something changed: what is older is gone, also after a change of "#".
  assert.deepEqual(got(log([one], { moved: 50 * SEC })), []);
  // Asked for just before the change, started just after it (finding 9).
  assert.deepEqual(got(log([one, ['/two.m3u8', 49 * SEC]], { moved: 50 * SEC }), player([first, [51 * SEC, 700, true]])), ['/two.m3u8']);
  // The same before it has started.
  assert.deepEqual(got(log([one, ['/two.m3u8', 49 * SEC]], { moved: 50 * SEC }), { settled: [first], load: 50 * SEC, pending: true }), ['/two.m3u8']);
  // The new video came without a list we can see: nothing of the old one.
  assert.deepEqual(got(log([one, ['/one/720p.m3u8', 45 * SEC]], { moved: 50 * SEC }), player([first, [51 * SEC, 700, true]])), []);
  // "#comments": the player goes on with the same video.
  assert.deepEqual(got(log([one], { moved: 50 * SEC }), player([first])), ['/one.m3u8']);
});
test('stream log: another site or a new page forgets the old one', () => {
  const s = log([['/one.m3u8', 1]]);
  s.moved(1, 'https://a.test/v', 2);
  s.moved(1, 'https://b.test/', 3);
  assert.deepEqual(s.docs, []);
  const p = log([['/one.m3u8', 1], ['/two.m3u8', 2, { documentId: 'B' }]]);
  assert.deepEqual(p.docs.map((d) => d.id), ['B']);
});
test('streams: nonsense from a page is harmless', () => {
  const s = log([['/one.m3u8', 1 * SEC]]);
  for (const m of [5, 'x', {}, { settled: 'x' }, { settled: [null, [1], ['a', 'b'], [NaN, 1]] }, { settled: [[1e400, 5, true]] }, { pending: 'yes', load: {} }]) assert.ok(got(s, m).length <= 5);
});

test('a download with one address only is matched to the request that started or ended there', () => {
  const log = new R.RequestLog();
  log.note({ requestId: '1', url: 'https://a.test/get', method: 'GET', type: 'main_frame', tabId: 3 }, 1000);
  log.note({ requestId: '1', url: 'https://cdn.test/file.zip', method: 'GET', type: 'main_frame', tabId: 3, responseHeaders: [] }, 1001);
  log.note({ requestId: '2', url: 'https://a.test/form', method: 'POST', type: 'main_frame', tabId: 3, responseHeaders: [] }, 1002);
  assert.equal(log.findEither('https://a.test/get', 1100).urls.length, 2);
  assert.equal(log.findEither('https://cdn.test/file.zip', 1100).tabId, 3);
  assert.equal(log.findEither('https://a.test/form', 1100).safe, false);
  assert.equal(log.findEither('https://other.test/', 1100), null);
  assert.equal(log.findEither('https://a.test/get', 1000 + 200_000), null);
});

test('the manifest for Firefox differs from the other one only where Firefox needs it', async () => {
  const { readFileSync } = await import('node:fs');
  const read = (n) => JSON.parse(readFileSync(new URL(`../extension/${n}`, import.meta.url), 'utf8'));
  const chrome = read('manifest.json');
  const firefox = read('manifest.firefox.json');
  const { browser_specific_settings: own, background, ...rest } = firefox;
  const { key, minimum_chrome_version: min, background: worker, ...same } = chrome;
  assert.deepEqual(rest, same);
  assert.ok(key && min);
  assert.deepEqual(background, { scripts: [worker.service_worker], type: worker.type });
  assert.match(own.gecko.id, /^[a-z0-9-._]*@[a-z0-9-._]+$/);
  assert.deepEqual(own.gecko.data_collection_permissions.required, ['browsingActivity', 'authenticationInfo']);
});
