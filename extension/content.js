// Runs in every page. It only reports what the user clicked and, when asked by the add-on,
// the page's links. It never acts on events a page made up (isTrusted).
(() => {
  'use strict';

  const sites = globalThis.tidepullSites;
  const { under } = sites;

  let settings = null;
  const read = (raw) => {
    const s = raw && typeof raw === 'object' ? raw : {};
    settings = {
      enabled: s.enabled !== false,
      bypassKey: typeof s.bypassKey === 'string' ? s.bypassKey : 'alt',
      forceKey: typeof s.forceKey === 'string' ? s.forceKey : 'ctrl+alt',
      mediaButton: s.mediaButton !== false,
      excludedSites: Array.isArray(s.excludedSites) ? s.excludedSites : [],
    };
    if (!buttonAllowed()) hideButton();
  };
  chrome.storage.local.get('settings').then((r) => read(r.settings), () => {});
  chrome.storage.onChanged.addListener((c, area) => {
    if (area === 'local' && c.settings) read(c.settings.newValue);
  });

  /** Resolves to null when the add-on was updated or removed under this page. */
  const send = async (message) => {
    try {
      return await chrome.runtime.sendMessage(message);
    } catch {
      return null;
    }
  };

  const http = (value) => {
    try {
      const u = new URL(value, document.baseURI);
      return u.protocol === 'http:' || u.protocol === 'https:' ? u : null;
    } catch {
      return null;
    }
  };

  // ---- Keys held while clicking ----

  const held = (e) => [e.ctrlKey && 'ctrl', e.altKey && 'alt', e.shiftKey && 'shift'].filter(Boolean).join('+') || 'none';
  let hintUntil = 0;

  addEventListener('click', (e) => {
    if (!e.isTrusted || !settings?.enabled || e.button !== 0) return;
    const keys = held(e);
    const mode = keys === 'none' ? null
      : keys === settings.bypassKey ? 'bypass'
        : keys === settings.forceKey ? 'force' : null;
    if (!mode) {
      // A plain click must not inherit the keys of the one before it.
      if (Date.now() < hintUntil) { hintUntil = 0; send({ type: 'hint', mode: 'clear' }); }
      return;
    }
    const link = e.composedPath().find((n) => n instanceof Element && n.matches('a[href], area[href]'));
    const url = link ? http(link.href) : null;
    const samePage = url && url.hash && url.href.split('#')[0] === location.href.split('#')[0];
    if (mode === 'force' && url && !samePage) {
      e.preventDefault();
      e.stopImmediatePropagation();
      send({ type: 'force', url: url.href });
      return;
    }
    hintUntil = Date.now() + 120_000;
    send({ type: 'hint', mode, url: url ? url.href : undefined });
  }, true);

  // ---- Links for the list ----

  chrome.runtime.onMessage.addListener((message, sender, respond) => {
    if (sender.id !== chrome.runtime.id || sender.tab || message?.type !== 'collect') return;
    const links = [];
    for (const a of document.querySelectorAll('a[href], area[href]')) {
      const url = http(a.href);
      if (!url) continue;
      links.push({ url: url.href, text: (a.textContent || a.getAttribute('title') || a.getAttribute('alt') || '').trim().slice(0, 200) });
      if (links.length >= 20_000) break;
    }
    respond({ links, pageUrl: location.href });
  });

  // ---- Button on videos and sound ----

  const hosts = [location.hostname, ...[...(location.ancestorOrigins ?? [])].map((o) => http(o)?.hostname ?? '')];
  const protectedSite = hosts.some((h) => sites.isProtected(h));
  const onYouTube = sites.isYouTube(location.hostname);
  const encrypted = new WeakSet();
  /** Player to the address its button was closed for. Sites use one player for many videos. */
  const dismissed = new WeakMap();
  for (const type of ['encrypted', 'waitingforkey']) {
    addEventListener(type, (e) => { encrypted.add(e.target); if (e.target === target) hideButton(); }, true);
  }
  addEventListener('emptied', (e) => { encrypted.delete(e.target); }, true);

  /** Player to what it did when, so that the add-on can tell which playlist is the one it shows. */
  const marks = new WeakMap();
  function mark(e) {
    const el = e.target;
    if (!(el instanceof HTMLMediaElement)) return;
    let m = marks.get(el);
    if (!m) marks.set(el, m = { settled: [], load: 0, pending: false });
    if (e.type !== 'durationchange') {
      m.load = Date.now();
      m.pending = true;
    } else if (Number.isFinite(el.duration) && el.duration > 0) {
      m.settled.push([Date.now(), el.duration, m.pending]);
      if (m.settled.length > 30) m.settled.shift();
      m.pending = false;
    }
  }
  const watched = new WeakSet();
  /** These events do not leave a shadow tree, so one with a player in it is watched by itself. */
  function watch(tree) {
    if (watched.has(tree)) return;
    watched.add(tree);
    for (const type of ['loadstart', 'emptied', 'durationchange']) tree.addEventListener(type, mark, true);
  }
  watch(window);

  function buttonAllowed() {
    return Boolean(settings?.enabled && settings.mediaButton && !protectedSite
      && !hosts.some((h) => settings.excludedSites.some((s) => under(h, s))));
  }

  /** The video a YouTube player shows, or null if that is not certain or it is an advertisement. */
  function youTubeAddress(el) {
    const player = el.closest('.html5-video-player');
    if (player?.matches('.ad-showing, .ad-interrupting') || player?.querySelector('.ytp-time-display.ytp-live')) return null;
    const linked = (box) => {
      for (const a of box?.querySelectorAll('a.ytp-title-link[href], a[href*="/watch?"], a[href*="/shorts/"]') ?? []) {
        const url = sites.youTubeVideo(a.href);
        if (url) return url;
      }
      return null;
    };
    // Previews in lists, the small player and a channel's own video are not the page's video.
    const lists = 'ytd-video-preview, [class*="inline-preview"], [id*="inline-preview"], ytd-miniplayer, ytd-channel-video-player-renderer';
    let other = el.closest(lists);
    if (other) {
      // The link may be in an outer one of several nested boxes.
      for (; other; other = other.parentElement?.closest(lists)) {
        const url = linked(other);
        if (url) return url;
      }
      return null;
    }
    const here = sites.youTubeVideo(location.href);
    // An embedded list moves on to other videos while its address stays the same.
    if (location.pathname.startsWith('/embed/')) return linked(player) ?? here;
    return here ?? linked(player);
  }

  /** The part of the page that is the player. YouTube keeps the video itself out of sight until it starts. */
  const areaOf = (el) => (onYouTube && el.closest('.html5-video-player')) || el;

  /** What can be had from a player: {type:'media'} for a plain file, {type:'video'} for a streamed one. */
  function offer(el) {
    if (el.mediaKeys || encrypted.has(el)) return null;
    let found = null;
    const src = el.currentSrc || el.src;
    const stream = el.srcObject;
    // A camera, a call or a live broadcast is not a video to download.
    if (stream instanceof MediaStream || el.duration === Infinity) return null;
    const isVideo = el instanceof HTMLVideoElement;
    if (onYouTube) {
      const url = isVideo ? youTubeAddress(el) : null;
      if (url) found = { type: 'video', url };
    } else {
      const url = src && http(src);
      if (url && !sites.isPlaylist(url.pathname)) {
        // Other kinds of playlists, which neither the browser nor the app can use.
        if (!/\.(m3u|ism|f4m)(\/|$)/i.test(url.pathname)) found = { type: 'media', url: url.href };
      } else if (isVideo && (url || stream || src.startsWith('blob:'))) {
        found = { type: 'video', url: location.href };
      }
    }
    return found && dismissed.get(el) !== found.url ? found : null;
  }

  let host = null;
  let button = null;
  let label = null;
  let target = null;
  let spot = null;
  let hideTimer = 0;
  let busy = false;
  /** Where the button was put, and whether the browser says it can be seen there: null if not known yet. */
  let placed = null;
  let seen = null;
  let seer = null;
  /** Shown only while it can be used. Until then it is in the page, but unseen, and lets the mouse through. */
  let bar = null;
  let ready = false;
  let waitingSince = 0;
  let ticker = 0;
  /** When the button last came up under the resting pointer, and where the pointer is. */
  let surprise = 0;
  let pointer = { x: -1, y: -1 };

  /** The page can reach the outer element, so everything that could hide or move it is set and checked. */
  const PINNED = {
    display: 'block', position: 'fixed', visibility: 'visible', opacity: '1', 'z-index': '2147483647',
    transform: 'none', translate: 'none', rotate: 'none', scale: 'none', perspective: 'none', 'offset-path': 'none', zoom: '1',
    filter: 'none', 'backdrop-filter': 'none', 'mix-blend-mode': 'normal', 'clip-path': 'none', clip: 'auto', 'mask-image': 'none',
    'content-visibility': 'visible', contain: 'none', 'overflow-x': 'visible', 'overflow-y': 'visible',
    'animation-name': 'none', 'transition-duration': '0s',
  };
  const SIZES = {
    right: 'auto', bottom: 'auto', margin: '0', padding: '0', border: '0', width: 'auto', height: 'auto',
    'min-width': '0', 'min-height': '0', 'max-width': 'none', 'max-height': 'none',
  };
  function pin() {
    host.style.setProperty('all', 'initial', 'important');
    for (const [k, v] of Object.entries({ ...PINNED, ...SIZES })) host.style.setProperty(k, v, 'important');
    host.style.setProperty('pointer-events', ready ? 'auto' : 'none', 'important');
  }

  /** Is the button as it was made and where it was put? */
  function intact() {
    if (!host.isConnected || !placed) return false;
    const is = getComputedStyle(host);
    if (is.pointerEvents !== (ready ? 'auto' : 'none')) return false;
    if (Object.entries(PINNED).some(([k, v]) => is.getPropertyValue(k) !== v)) return false;
    const r = host.getBoundingClientRect();
    return ['left', 'top', 'width', 'height'].every((k) => Math.abs(r[k] - placed[k]) < 2)
      && r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight;
  }

  /** Would a click there reach it? Not while the page is inert or in a view transition, for example. */
  function reachable() {
    if (!ready) host.style.setProperty('pointer-events', 'auto', 'important');
    const hit = root(host).elementFromPoint(placed.left + placed.width / 2, placed.top + placed.height / 2);
    if (!ready) host.style.setProperty('pointer-events', 'none', 'important');
    return hit === host;
  }

  const usable = () => seen === true && intact() && reachable();

  const underPointer = () => pointer.x >= placed.left && pointer.x <= placed.right && pointer.y >= placed.top && pointer.y <= placed.bottom;

  function reveal(on) {
    if (on && !ready && underPointer()) surprise = Date.now();
    if (!on && ready) waitingSince = Date.now();
    ready = on;
    bar.classList.toggle('waiting', !on);
    host.style.setProperty('pointer-events', on ? 'auto' : 'none', 'important');
  }

  /** Ask the browser afresh whether the button can be seen. */
  function lookAgain() {
    seen = null;
    reveal(false);
    seer.disconnect();
    seer.observe(host);
  }

  function attach(home) {
    waitingSince = Date.now();
    spot = null;
    host.removeAttribute('class');
    pin();
    home.append(host);
    // As a popover it is drawn above everything else on the page.
    host.popover = 'manual';
    try { host.showPopover(); } catch { /* still a fixed element on top of the page */ }
    lookAgain();
  }

  /** Put right what the page changed. */
  function mend() {
    pin();
    place();
    if (target) lookAgain();
  }

  /** Pages move and cover things at any time, above all while they load. */
  function tick() {
    if (!target || busy) return;
    if (!host.isConnected) { hideButton(); return; }
    if (!intact()) { mend(); return; }
    // Something newer may be on top: go there again.
    if (!ready && Date.now() - waitingSince > 1000) attach(host.parentNode);
    place();
    if (target && ready !== usable()) reveal(!ready);
  }

  const TEXT = { media: 'Download with Tidepull', video: 'Download this video' };
  const CSS = `
    :host { all: initial; }
    .bar { display: inline-flex; align-items: stretch; font: 600 13px/1 "Segoe UI", system-ui, sans-serif;
      background: #0b4f5c; color: #fff; border-radius: 6px; box-shadow: 0 1px 6px rgb(0 0 0 / .45); overflow: hidden; }
    button { all: unset; box-sizing: border-box; cursor: pointer; padding: 8px 10px; white-space: nowrap; }
    button:hover { background: #08707f; }
    button:focus-visible { outline: 2px solid #fff; outline-offset: -3px; border-radius: 6px; }
    .waiting { visibility: hidden; }
    .close { padding: 8px 9px; border-left: 1px solid rgb(255 255 255 / .3); }
    @media (forced-colors: active) { .bar { border: 1px solid ButtonText; } }`;

  function build() {
    host = document.createElement('div');
    const root = host.attachShadow({ mode: 'closed' });
    const style = document.createElement('style');
    style.textContent = CSS;
    bar = document.createElement('div');
    bar.className = 'bar waiting';
    button = document.createElement('button');
    button.type = 'button';
    label = document.createElement('span');
    label.setAttribute('role', 'status');
    button.append(label);
    const close = document.createElement('button');
    close.type = 'button';
    close.className = 'close';
    close.textContent = '\u00d7';
    close.title = 'Hide for this video';
    close.setAttribute('aria-label', 'Hide this button');
    bar.append(button, close);
    root.append(style, bar);
    // Notices also a cover that lets the mouse through.
    seer = new IntersectionObserver((all) => {
      const last = all.at(-1);
      // Firefox cannot tell whether something covers the button, only whether it is in view;
      // reachable() still notices a cover that takes the click.
      seen = typeof last.isVisible === 'boolean' && 'trackVisibility' in seer ? last.isVisible : last.isIntersecting;
      if (!target || busy) return;
      place();
      if (target) reveal(usable());
    }, { trackVisibility: true, delay: 100 });

    // The page must not see these clicks, or its player would react to them.
    for (const type of ['click', 'dblclick', 'mousedown', 'mouseup', 'pointerdown', 'pointerup', 'touchstart', 'touchend', 'keydown', 'keyup']) {
      root.addEventListener(type, (e) => e.stopPropagation());
    }
    button.addEventListener('click', (e) => {
      // A page could slide a video under the pointer just before a click.
      if (!e.isTrusted || busy || Date.now() - surprise < 350) return;
      // It stays, and shows again as soon as it can be seen.
      if (!ready || !usable()) { mend(); return; }
      onDownload();
    });
    close.addEventListener('click', (e) => {
      if (!e.isTrusted) return;
      const now = target && offer(target);
      if (now) dismissed.set(target, now.url);
      hideButton();
    });
  }

  async function onDownload() {
    // Asked again now: the site may have gone on to another video since the button appeared.
    const now = target && offer(target);
    if (!now) { hideButton(); return; }
    busy = true;
    label.textContent = 'Sending...';
    // The page's title belongs to the page's own video, not to a preview in it.
    const own = now.type === 'video' && (!onYouTube || now.url === sites.youTubeVideo(location.href));
    const reply = await send({ ...now, ...(own && { title: document.title }), ...(now.type === 'video' && { marks: marks.get(target) }) });
    label.textContent = reply?.ok ? 'Sent to Tidepull'
      : reply ? 'Tidepull is not answering' : 'Reload this page first';
    setTimeout(() => {
      busy = false;
      hideButton();
    }, 2500);
  }

  /** Is something to click on there, such as a title or a menu of the player? */
  function taken(x, y, w, h, size) {
    for (const px of [x + 2, x + w / 2, x + w - 2]) {
      for (const py of [y + 2, y + h - 2]) {
        for (const el of root(target).elementsFromPoint(px, py)) {
          if (el === target || el === host) continue;
          const c = el.closest('a, button, input, select, [role="button"], [role="slider"], [role="link"]');
          if (!c || c.contains(target)) continue;
          const r = c.getBoundingClientRect();
          // One big link or "play" area over the whole video does not count.
          if (r.width * r.height < size / 2) return true;
        }
      }
    }
    return false;
  }

  function place() {
    const r = areaOf(target).getBoundingClientRect();
    if (!target.isConnected || r.width < 120 || r.height < 24 || r.bottom < 0 || r.top > innerHeight) { hideButton(); return; }
    const w = host.offsetWidth;
    const h = host.offsetHeight;
    const left = Math.max(4, r.left + 8);
    const right = Math.max(4, Math.min(r.right, innerWidth) - w - 8);
    const top = Math.max(4, r.top + 8);
    // Sound players are too low to cover, so the button sits above them.
    const spots = r.height <= 90 ? [[right, Math.max(4, r.top - h - 4)]]
      : [[right, top], [left, top], [right, top + 60], [left, top + 60], [right, top + 110]];
    // Chosen once it can be used, so that the button does not jump while the player's controls come and go.
    if (!ready || spot === null || spot >= spots.length) {
      spot = Math.max(0, spots.findIndex(([x, y]) => y + h < r.bottom - 50 && !taken(x, y, w, h, r.width * r.height)));
    }
    const [x, y] = spots[spot];
    host.style.setProperty('left', `${x}px`, 'important');
    host.style.setProperty('top', `${y}px`, 'important');
    const before = placed;
    placed = host.getBoundingClientRect();
    if (ready && before && (before.x !== placed.x || before.y !== placed.y) && underPointer()) surprise = Date.now();
  }

  function showButton(el, type) {
    if (!host) build();
    clearTimeout(hideTimer);
    hideTimer = 0;
    if (busy) return;
    // In full screen only what is inside the filling element can be clicked. A bare video cannot hold
    // anything, so there is no button on one that fills the screen by itself.
    const full = root(el).fullscreenElement ?? document.fullscreenElement;
    const home = full ?? document.documentElement;
    if (full instanceof HTMLMediaElement || (full && !full.contains(el) && !full.shadowRoot)) return;
    if (target !== el || !host.isConnected) {
      target = el;
      placed = null;
      attach(home);
      clearInterval(ticker);
      ticker = setInterval(tick, 150);
    }
    label.textContent = TEXT[type];
    place();
  }

  function hideButton() {
    clearTimeout(hideTimer);
    hideTimer = 0;
    if (busy) return;
    target = null;
    clearInterval(ticker);
    seer?.disconnect();
    host?.remove();
  }
  // It has to be put on top again, and elsewhere. The next move of the mouse does that.
  addEventListener('fullscreenchange', () => { if (!busy) hideButton(); }, true);

  /** The document or open shadow tree an element is in. */
  const root = (el) => {
    const n = el.getRootNode();
    return n instanceof ShadowRoot ? n : document;
  };

  /** Can the person see this player at that point? */
  function visibleAt(video, tree, x, y) {
    const el = areaOf(video);
    const r = el.getBoundingClientRect();
    if (x < r.left || x > r.right || y < r.top || y > r.bottom) return false;
    const stack = tree.elementsFromPoint(x, y);
    if (stack.includes(el)) return true;
    // Some players let the mouse through their video; then a near relative must be on top.
    if (getComputedStyle(el).pointerEvents !== 'none' || !el.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return false;
    let box = el.parentElement;
    for (let i = 0; box && i < 5; i += 1, box = box.parentElement) {
      const b = box.getBoundingClientRect();
      if (b.width * b.height > r.width * r.height * 1.5) return false;
      if (box.contains(stack[0])) return true;
    }
    return false;
  }

  function blankOver({ clientX: x, clientY: y }) {
    const r = areaOf(target).getBoundingClientRect();
    return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
      && document.elementsFromPoint(x, y).every((el) => el === document.documentElement);
  }

  /** The player under the pointer, also inside open shadow trees. */
  function playerAt(e) {
    let tree = e.composedPath()[0]?.getRootNode?.();
    while (tree) {
      const inShadow = tree instanceof ShadowRoot;
      if (inShadow || tree === document) {
        if (inShadow) watch(tree);
        for (const el of tree.querySelectorAll('video, audio')) {
          const r = areaOf(el).getBoundingClientRect();
          const big = r.width >= 200 && r.height >= 110;
          const o = visibleAt(el, tree, e.clientX, e.clientY) && offer(el);
          if (o && (o.type === 'media' || big)) return { el, type: o.type };
        }
      }
      tree = inShadow ? tree.host.getRootNode() : null;
    }
    return null;
  }

  const videos = document.getElementsByTagName('video');
  const sounds = document.getElementsByTagName('audio');
  let last = 0;

  addEventListener('pointermove', (e) => {
    if (!e.isTrusted) return;
    pointer = { x: e.clientX, y: e.clientY };
    if (e.timeStamp - last < 100) return;
    if (!videos.length && !sounds.length && !e.target?.shadowRoot) return;
    last = e.timeStamp;
    if (e.target === host) { clearTimeout(hideTimer); hideTimer = 0; return; }
    if (!buttonAllowed()) return;
    const found = playerAt(e);
    if (found) showButton(found.el, found.type);
    // Nothing at all to hit where the player is: the page is not ready, and the mouse has not left.
    else if (target && blankOver(e)) return;
    else if (target && !hideTimer) hideTimer = setTimeout(hideButton, 700);
  }, { capture: true, passive: true });
  addEventListener('scroll', () => { if (target) place(); }, { capture: true, passive: true });
})();
