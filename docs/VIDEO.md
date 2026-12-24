# Videos from streaming sites

The site's player gets its video in pieces, so there is no file to hand over. The add-on sends the
page's address, the app asks for a quality, and the engine runs `yt-dlp.exe`, then joins picture
and sound (`join.rs`; yt-dlp never gets ffmpeg), as one ordinary entry of the list. Types: `dm-api`, `Video*`.

Measured on 2026-12-23 with yt-dlp 2026.12.12: qualities known after about 5 s; stop, resume and
join work. `yt-dlp.exe` starts itself a second time: killing only the first process leaves the other
writing, and the next start then damages the file. So the whole tree must end together.

## Limits, on purpose
- No DRM: formats with `has_drm` are dropped, nothing is worked around, and the add-on shows no
  button for protected media or on services that only have such media.
- No live streams. One video at a time, never a playlist.
- No cookies or logins go to yt-dlp. Videos that need them give `SignIn`.

## Add-on -> host -> app
`{"v":1,"type":"video","page":{"url","title","streams":[...],"user_agent"}}`; `url` required, at most
5 streams, all http/https, 16 KB each; title 300 characters. Replies as for `add`. The host treats it as `add`.
- The button shows on a player whose source is a blob/MediaSource or a playlist; plain files keep `add`.
- `url` is the page of that very video. YouTube: only watch, shorts, embed and youtu.be, rebuilt to
  `https://www.youtube.com/watch?v=ID`; previews in lists use their own link or show no button.
  Player in a frame: the frame's address. Else the page's address.
- `streams`: .m3u8/.mpd requests of the same tab and frame, seen by webRequest since the page loaded.

## App
"Download a video" window, in front like "New download": title, length, quality list with sizes, Save as,
category, Start / Later / Cancel. "Looking for qualities..." with Cancel meanwhile. Plain words for each
`VideoError`; `Outdated` offers the update. Options has the tool's state and an "Update" button.
Undecided windows at exit: lost is acceptable, nothing was cancelled in the browser.

## Engine
- Programs: `yt-dlp.exe` from `tools\` beside Tidepull.exe only. `ffmpeg.exe`: `tools\`, then
  absolute PATH folders, links resolved. Node for YouTube's scripts: `%ProgramFiles%\nodejs\node.exe`
  if present. Never the current folder. A path for each can be given for tests.
- A job object with kill-on-close holds the tree, the process put in it before it runs. Stop, delete,
  exit and a crash of Tidepull end all of it, and the next start waits until it is gone. No windows.
- Address, title, proxy login and the like never on the command line or in a log: yt-dlp reads them
  from stdin (`--config-locations -` or `--batch-file -`; check quoting with hostile addresses).
- Always: `--ignore-config --no-plugin-dirs --no-playlist --no-cache-dir --no-update`, no exec, UTF-8,
  progress by `--progress-template`; a clean environment without PYTHON* and the like.
- Works in the download's own temp folder; the finished file goes to its place by the engine's usual
  careful move (no overwriting, numbered names). Page and streams in the state sealed by DPAPI.
- Choices: one per height, best first. Up to 1080p prefer H.264 + AAC in MP4, above that the best in
  MP4 or MKV; plain https before playlists; then sound only (M4A). Without ffmpeg only formats that need
  no joining or that `mux.rs` can join. Default: the best up to 1080p.
- Joining: with `ffmpeg.exe` if there is one, else with `mux.rs`, so that no PC needs another program
  for YouTube. It makes an MP4 of H.264, AV1 or VP9 (also from WebM) and AAC; it cannot do playlists (HLS),
  whose pieces may be TS. Compared on 2026-12-24 with ffmpeg 9.0.2 on a film of 635 s (formats 135, 299,
  303 and 400 with 140): every packet and all times are the same; for AV1, ffmpeg leaves out a 2-byte
  marker per picture. To repeat: `given_files` in `mux.rs`.
- Resume: the same format ids; if they are gone, start again at the same height.
- Status: Connecting, Downloading (bytes over all parts, never going back), Assembling, Complete. The
  usual retries, queues, schedule, speed limit (`-r`), proxy.
