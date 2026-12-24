# Tidepull browser add-on

Hands downloads from Chrome, Edge, Brave, Opera, Vivaldi and other Chromium browsers (version 120 or
later), and from Firefox (140 or later), to the Tidepull app, which shows its own window. Plain JavaScript, no build step, no libraries. The message
format is in `docs/BROWSER.md`.

## Try it

1. Install the Tidepull app, which registers `tidepull-host.exe` with the browser.
2. Open the browser's extensions page, switch on Developer mode, choose "Load unpacked" and pick
   this folder. The ID must be `clpjlmjhljigfionkipgjlipjngpiggg`; the app accepts no other.
3. Reload pages that were open before. Until then they have no video button, keys or link list.

## Firefox

The same files with `manifest.firefox.json` as the manifest; `scripts/firefox-addon.sh <folder>`
puts them together.

- To try it: `about:debugging` > This Firefox > Load Temporary Add-on, and pick the `manifest.json`
  in that folder. It is gone when Firefox closes.
- To keep it, Mozilla has to sign it, which needs an account at addons.mozilla.org. The script's
  first lines show the command. `FIREFOX_XPI=<signed file> scripts/build-release.sh` then puts it
  into the setup program, which offers Firefox only if it has that file.
- Firefox cannot hold a download until the app has answered. The add-on pauses it, asks the app,
  and then removes it from Firefox or lets it go on. If the server cannot continue a file, Firefox
  starts it again from the beginning. A file that is complete before it can be paused stays in
  Firefox, and so does every download while the app is known to be away.
- A click with Alt held does nothing in Firefox itself, so choose another key there for "leave this
  one to the browser".
- It tells Firefox what it passes on: addresses of files and pages (`browsingActivity`) and the
  cookies for them (`authenticationInfo`), to the app on the same computer only.

## Permissions

| Permission | Why |
|---|---|
| `downloads` | See a download start, hold it, and cancel it once the app has taken it |
| `nativeMessaging` | Talk to the Tidepull app on this computer |
| `cookies` | Give the app the cookies for the file's own address, so downloads behind a sign-in work |
| `webRequest` | Watch only: see whether a download came from a POST or was marked as an attachment, and which playlists (`.m3u8`, `.mpd`) a video player asked for. Nothing is blocked or changed |
| `contextMenus` | The two right-click entries |
| `storage` | Settings, and in memory the state of downloads being handed over |
| Access to all http and https sites | Downloads can come from any site. Cookies, `webRequest`, the keys, the link list and the video button all need it |

The add-on contacts no server. It never writes addresses or cookies to a log or to disk.

## How a download is taken over

- Chrome asks add-ons for a file name before it finishes a download or shows "Save as". The add-on
  answers only after the app has replied. On `ok` it cancels and erases the browser's download;
  on anything else the download goes on.
- It waits 12 seconds for the app. Chrome itself stops waiting after 15, also when the add-on's
  worker has been stopped, so a download cannot get stuck.
- If the app says `ok` after those 12 seconds, a browser download that is still running is stopped.
- Every type of file is taken. A list of types and a smallest size can be set on the settings page.
- These stay in the browser: POST (also when it redirects to a GET), `blob:`, `data:`, files made by
  a page's service worker, downloads started by other add-ons, and private windows unless
  the add-on is allowed there on the browser's own settings page. So do pages stored with "Save page as".

## Videos

- A player whose source is a plain file gets "Download with Tidepull", which sends that file's address.
- A player that gets its video in pieces (YouTube and similar sites) gets "Download this video". It
  sends the address of the video's page, its title and up to five playlist addresses that this
  document asked for. No cookies. The app then asks for a quality.
- The button shows on hover, also in full screen, in the first corner where the player has no control
  of its own. For players it misses, the toolbar popup has "Download this page's video".
- No button for encrypted (DRM) media, live broadcasts, YouTube advertisements, and on services that offer
  only encrypted media (`PROTECTED_SITES` in `lib/sites.js`). Nothing is worked around.
- The playlists are put in order by what the player does: the one asked for last before the current
  video started comes first, then any asked for since. Earlier videos and adverts are left out. If
  the player tells nothing, and in the toolbar popup, the newest comes first.
- After a change of address, also of only the part after `#`, an older playlist is used only if it was
  asked for at most 10 seconds before, or if the player simply goes on with the same video.
- The button appears once the browser confirms that it can be seen, and follows the player. While it is covered
  or changed by the page it is hidden and takes no click; then it comes back by itself.
- Playlist addresses are kept in memory only, per document. They go when the tab closes or goes to another
  site, or when a new page in it asks for its first playlist.

## Files

- `background.js` service worker; `content.js` runs in pages; `pages/` popup, settings, link list
- `lib/rules.js` all decisions, without browser calls; `lib/native.js` the link to the app;
  `lib/sites.js` what is known about particular sites; `lib/browser.js` cookies, sending, opening the list
- Tests are in `extension-tests/`: `node --test rules.test.js`, `node browser.test.js` and, with
  `TIDEPULL_FIREFOX` naming a `firefox.exe`, `node firefox.test.js`;
  `node live-any.test.js` tries real sites and needs the internet
