import { DEFAULTS, KEY_CHOICES, parseSites, parseTypes } from '../lib/rules.js';
import { loadSettings, saveSettings } from '../lib/browser.js';

const $ = (id) => document.getElementById(id);
const KEY_NAMES = { none: 'Off', alt: 'Alt', ctrl: 'Ctrl', shift: 'Shift', 'ctrl+alt': 'Ctrl + Alt', 'ctrl+shift': 'Ctrl + Shift', 'alt+shift': 'Alt + Shift' };
let timer;

for (const id of ['bypassKey', 'forceKey']) {
  for (const k of KEY_CHOICES) $(id).append(new Option(KEY_NAMES[k], k));
}

function paint(s) {
  for (const id of ['enabled', 'mediaButton', 'allTypes', 'attachments']) $(id).checked = s[id];
  for (const id of ['types', 'resetTypes', 'attachments']) $(id).disabled = s.allTypes;
  $('types').value = s.types.join(' ');
  $('excludedSites').value = s.excludedSites.join('\n');
  $('minSizeKb').value = s.minSizeKb;
  $('bypassKey').value = s.bypassKey;
  $('forceKey').value = s.forceKey;
}

async function save(change) {
  const s = await saveSettings(change);
  paint(s);
  $('saved').textContent = 'Saved';
  clearTimeout(timer);
  timer = setTimeout(() => { $('saved').textContent = ''; }, 2000);
}

for (const id of ['enabled', 'mediaButton', 'allTypes', 'attachments']) {
  $(id).addEventListener('change', (e) => save({ [id]: e.target.checked }));
}
$('types').addEventListener('change', (e) => save({ types: parseTypes(e.target.value) }));
$('resetTypes').addEventListener('click', () => save({ types: [...DEFAULTS.types] }));
$('excludedSites').addEventListener('change', (e) => save({ excludedSites: parseSites(e.target.value) }));
$('minSizeKb').addEventListener('change', (e) => save({ minSizeKb: Math.max(0, Math.floor(Number(e.target.value) || 0)) }));
for (const id of ['bypassKey', 'forceKey']) {
  $(id).addEventListener('change', () => {
    const clash = $('bypassKey').value === $('forceKey').value && $('forceKey').value !== 'none';
    $('keyNote').hidden = !clash;
    if (!clash) save({ bypassKey: $('bypassKey').value, forceKey: $('forceKey').value });
  });
}

paint(await loadSettings());
// The popup may change the same settings while this page is open.
chrome.storage.onChanged.addListener(async (c, area) => {
  if (area === 'local' && c.settings && !document.hasFocus()) paint(await loadSettings());
});
$('private').textContent = await chrome.extension.isAllowedIncognitoAccess()
  ? 'Tidepull may work in private windows. Files you download there also appear in the app\'s list.'
  : 'Tidepull does nothing in private windows. You can change that on the browser\'s own page for this add-on.';
document.documentElement.dataset.ready = '1';
