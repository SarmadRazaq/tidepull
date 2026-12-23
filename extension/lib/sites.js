// What the add-on knows about particular sites. A plain script, because content scripts cannot
// be modules: content.js finds it as a global, lib/rules.js imports it for that global.
globalThis.tidepullSites = (() => {
  'use strict';

  // Services that offer their videos or music only encrypted. Tidepull does not work round that,
  // so it shows no button there instead of one that fails.
  const PROTECTED_SITES = [
    'netflix.com', 'primevideo.com', 'disneyplus.com', 'hulu.com', 'max.com', 'hbomax.com',
    'peacocktv.com', 'paramountplus.com', 'crunchyroll.com', 'tv.apple.com', 'music.apple.com',
    'music.amazon.com', 'spotify.com', 'tidal.com', 'deezer.com',
  ];

  const under = (host, site) => host === site || host.endsWith(`.${site}`);
  const isProtected = (host) => PROTECTED_SITES.some((s) => under(host, s));
  const isYouTube = (host) => ['youtube.com', 'youtube-nocookie.com', 'youtu.be'].some((s) => under(host, s));

  /** The address of one YouTube video in its plain form, or null for anything else. */
  function youTubeVideo(address) {
    let u;
    try { u = new URL(address); } catch { return null; }
    if (!/^https?:$/.test(u.protocol) || !isYouTube(u.hostname)) return null;
    const [, first, second] = u.pathname.split('/');
    const id = under(u.hostname, 'youtu.be') ? first
      : first === 'watch' ? u.searchParams.get('v')
        : first === 'shorts' || first === 'embed' ? second : null;
    // Two words that stand where an ID would and are just as long.
    if (!/^[\w-]{11}$/.test(id ?? '') || id === 'videoseries' || id === 'live_stream') return null;
    return `https://www.youtube.com/watch?v=${id}`;
  }

  const isPlaylist = (path) => /\.(m3u8|mpd)(\/|$)/i.test(path);

  return Object.freeze({ PROTECTED_SITES, under, isProtected, isYouTube, youTubeVideo, isPlaylist });
})();
