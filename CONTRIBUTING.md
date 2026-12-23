# Contributing

Bug reports and pull requests are welcome. For a larger change, please open an issue first.

In a bug report, give the Tidepull and Windows versions, what you did and what happened. Leave out
private addresses, cookies and logins.

## Before a pull request

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

The tests use a local server and temporary folders. The installer's tests need a few GB of free space and
can take many minutes while an antivirus program looks at each new file.

Add a test for a bug you fix. Anything that starts the app in a test must pass `--no-shell`, so that it
cannot open files or shut down the PC.

For the add-on, in `extension-tests` with Node.js 22 or later:

```sh
node --test rules.test.js
npx playwright install chromium
node browser.test.js
```

The browser tests start a Chromium of their own and leave your browsers alone.

## Dependencies

Tidepull builds with the `x86_64-pc-windows-gnu` toolchain and without a C compiler. Newer versions of `windows-sys`,
`schannel` and `native-tls` use raw-dylib imports, which need extra tools with that toolchain. That is why their
versions are pinned in `Cargo.toml`, and why `scripts/build-release.sh` refuses crates such as `windows-link`,
`getrandom`, `cc`, `ring` and `openssl-sys`.

After changing `Cargo.lock`, run `node scripts/third-party-licences.mjs`.

## The installer

Put the `yt-dlp.exe` named in `scripts/yt-dlp-licence.txt` into a folder `tools`, then run this in Git Bash:

```sh
bash scripts/build-release.sh
```

It makes `dist/Tidepull-Setup.exe` and tries it out in a scratch folder.
