<p align="center"><img src="assets/icon-128.png" width="96" alt=""></p>
<h1 align="center">Tidepull</h1>
<p align="center">A free download manager for Windows, written in Rust.</p>

Tidepull downloads a file in several parts at once, picks up where it stopped after an interruption,
and takes over downloads from Chrome, Edge, Brave, Opera and Vivaldi. It is a small native Windows program, with no
Electron and no web view.

![The main window with a list of sample downloads](docs/images/main.png)

## Features

- **Several connections per file**, up to 32. When one part finishes early, it helps with another.
- **Resume** after a pause, a lost connection, a crash or a restart.
- **Expired links:** *Get a new link* continues the same file from a fresh address.
- **Browser add-on** for Chrome, Edge, Brave, Opera and Vivaldi that hands downloads to the app, and
  one for Firefox. Firefox only takes add-ons that Mozilla has signed, so the installer offers Firefox
  only when it was built with the signed file ([extension/README.md](extension/README.md)).
- **Videos** from YouTube and other streaming sites, with a choice of quality, through
  [yt-dlp](https://github.com/yt-dlp/yt-dlp).
- **Queues, a schedule, speed limits, categories** and lists of links.
- **Shut down the PC when finished**, with a 60-second countdown you can cancel.
- **Private:** no account, no analytics, no server of its own.

<p align="center"><img src="docs/images/progress.png" width="600" alt="A download in four parts, 23% done"></p>

## Install

1. Download `Tidepull-Setup.exe` from the [latest release](https://github.com/SarmadRazaq/tidepull/releases/latest)
   and run it. It needs no administrator rights.
2. Add the browser add-on, which is not in the Chrome Web Store: in Tidepull, open
   **Menu > Options > Browsers** and follow the steps there.

The installer is not signed, so Windows may show a "Windows protected your PC" warning. You can compare
the file with `SHA256SUMS.txt` in the release, or build it yourself.

Tidepull needs 64-bit Windows and has only been tried on Windows 11. Videos from YouTube need
nothing else. A few other sites send picture and sound in a way that needs [ffmpeg](https://ffmpeg.org/).

## Limits

- No FTP, no torrents and no site grabber.
- Basic logins only; Digest is not supported. Some proxies refuse plain `http://`.
- No DRM-protected video and no live streams. Only download what you may save.
- If a server gives no version information (ETag or Last-Modified), Tidepull may not notice that a file
  changed between two sessions. Compare checksums for important files.
- After a crash, up to about 5 seconds of data is downloaded again.

## Build

You need [Rust](https://rustup.rs/) 1.100 or later with the GNU toolchain. Visual Studio and a C compiler are
not needed.

```sh
rustup toolchain install stable-x86_64-pc-windows-gnu
cargo +stable-x86_64-pc-windows-gnu build --release
```

This makes `target/release/tidepull.exe`. Start it with `--mock` to see the window with sample data.
[CONTRIBUTING.md](CONTRIBUTING.md) covers the tests and the installer.

## How it is put together

| Folder | Purpose |
|---|---|
| `crates/dm-engine` | Downloading, resuming, queues, limits and storage |
| `crates/dm-app` | The windows, drawn with the plain Win32 API |
| `crates/dm-api` | The interface between the two |
| `crates/dm-host` | Passes downloads from the add-on to the app ([docs/BROWSER.md](docs/BROWSER.md)) |
| `crates/dm-setup` | Installer and uninstaller |
| `crates/dm-testserver` | A local server that misbehaves on purpose, for tests |
| `extension` | The browser add-on, in plain JavaScript |

Videos are described in [docs/VIDEO.md](docs/VIDEO.md). Settings and unfinished downloads are kept in
`%LOCALAPPDATA%\Tidepull`; cookies and logins there are encrypted with Windows' own data protection.

## Licence

[MIT](LICENSE). The libraries it uses are listed in [THIRD-PARTY-LICENSES.txt](THIRD-PARTY-LICENSES.txt). The installer
also carries an unchanged `yt-dlp.exe`, a separate program under the GPL version 3 or later; see
[scripts/yt-dlp-licence.txt](scripts/yt-dlp-licence.txt).

Tidepull is not connected with any other download manager, with yt-dlp, or with the other projects of
the same name.
