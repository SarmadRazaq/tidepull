import { StreamLog, hostMatches, normaliseSite, videoPage } from '../lib/rules.js';
import { explain, request } from '../lib/native.js';
import { loadSettings, openPicker, saveSettings } from '../lib/browser.js';

const $ = (id) => document.getElementById(id);
/** For players that show no button. Also used to know whether this page can have a video at all. */
async function pageVideo() {
  const { streams } = await chrome.storage.session.get('streams');
  return videoPage({
    sender: tab?.url, title: tab?.title, streams: new StreamLog(streams).ofTab(tab?.id), userAgent: navigator.userAgent,
  });
}

let settings = await loadSettings();
const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
const site = /^https?:/.test(tab?.url ?? '') ? normaliseSite(tab.url) : '';

function show(tone, headline, advice = '') {
  $('headline').className = tone;
  $('headline').textContent = headline;
  $('advice').textContent = advice;
  $('advice').hidden = !advice;
}

function showResult(reply) {
  if (reply.ok) {
    chrome.storage.session.set({ problem: '' });
    show('ok', reply.version ? `Connected to Tidepull ${reply.version}` : 'Connected to Tidepull');
  } else show('bad', ...explain(reply.error));
}

const page = await pageVideo();

function paint() {
  $('enabled').checked = settings.enabled;
  $('site').disabled = !site || !settings.enabled;
  $('site').checked = Boolean(site) && !settings.excludedSites.some((s) => hostMatches(site, s));
  $('siteLabel').textContent = site ? `On ${site}` : 'This page is not a web site';
  $('links').disabled = !site;
  $('video').disabled = !page;
  $('video').title = page ? '' : 'Open the page of one video first. Services with protected videos are not supported.';
}

$('enabled').addEventListener('change', async (e) => {
  settings = await saveSettings({ enabled: e.target.checked });
  paint();
});
$('site').addEventListener('change', async (e) => {
  // Turning a site on again also removes a wider entry that covers it.
  const rest = settings.excludedSites.filter((s) => !hostMatches(site, s));
  settings = await saveSettings({ excludedSites: e.target.checked ? rest : [...rest, site] });
  paint();
});
$('open').addEventListener('click', async () => {
  $('open').disabled = true;
  const reply = await request({ type: 'open' });
  $('open').disabled = false;
  if (reply.ok) window.close();
  else showResult(reply);
});
$('video').addEventListener('click', async () => {
  $('video').disabled = true;
  const now = await pageVideo();
  const reply = now ? await request({ type: 'video', page: now }) : { ok: false, error: 'bad_request' };
  $('video').disabled = false;
  if (reply.ok) window.close();
  else showResult(reply);
});
$('links').addEventListener('click', async () => {
  await openPicker(tab);
  window.close();
});
$('settings').addEventListener('click', async () => {
  await chrome.runtime.openOptionsPage();
  window.close();
});

paint();
document.documentElement.dataset.ready = '1';
showResult(await request({ type: 'ping' }));
