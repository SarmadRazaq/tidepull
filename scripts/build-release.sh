#!/usr/bin/env bash
# Builds dist/Tidepull-Setup.exe and dist/SHA256SUMS.txt. Run in Git Bash; needs cargo and
# yt-dlp.exe in tools/ (version and checksum: scripts/yt-dlp-licence.txt).
# Overrides, for trying it out: CARGO_TARGET_DIR, DIST, YTDLP.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$(pwd -W 2>/dev/null || pwd)
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$root/target}"
dist="${DIST:-$root/dist}"
# Git Bash would turn options such as /S into paths.
export MSYS2_ARG_CONV_EXCL='*' MSYS_NO_PATHCONV=1

version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version *= *"\(.*\)"/\1/p' Cargo.toml)
[ -n "$version" ] || { echo "no version in Cargo.toml" >&2; exit 1; }
icon="$root/assets/tidepull.ico"
[ -f "$icon" ] || { echo "$icon is missing" >&2; exit 1; }
[ -f extension/manifest.json ] || { echo "extension/manifest.json is missing" >&2; exit 1; }

# A program of its own that goes along (docs/VIDEO.md); this very file and no other.
ytdlp="${YTDLP:-$root/tools/yt-dlp.exe}"
ytdlp_sha=4ecf269cf8d492df9a1e5c8b52658a2b531bb18cb7739045229707fa3d8c76b6
[ -f "$ytdlp" ] || { echo "$ytdlp is missing" >&2; exit 1; }
grep -q "$ytdlp_sha" scripts/yt-dlp-licence.txt || { echo "scripts/yt-dlp-licence.txt is about another yt-dlp" >&2; exit 1; }

echo "== dependencies (CONTRIBUTING.md)"
tree=$(cargo tree --workspace --locked --target x86_64-pc-windows-gnu -e normal,build,dev --prefix none)
if grep -E '^(windows-link|getrandom|cc|ring|aws-lc-sys|openssl-sys) ' <<<"$tree"; then
    echo "these need tools this project does without" >&2
    exit 1
fi

echo "== build $version"
cargo build --release --locked -p dm-app -p dm-host -p dm-setup
out="$CARGO_TARGET_DIR/release"
tools="$out/setup-tools.exe"

work="$CARGO_TARGET_DIR/setup-stage"
rm -rf "$work"
mkdir -p "$work/files" "$dist"
cp "$out/tidepull.exe" "$work/files/Tidepull.exe"
cp "$out/tidepull-host.exe" "$work/files/tidepull-host.exe"
cp "$out/tidepull-setup.exe" "$work/files/Uninstall.exe"
cp "$out/tidepull-setup.exe" "$work/stub.exe"
cp -r extension "$work/files/extension"
# Everything as it is, except the notes for developers.
rm -f "$work/files/extension/README.md" "$work/files/extension/manifest.firefox.json"
# The add-on for Firefox, signed by Mozilla (see scripts/firefox-addon.sh). Without it setup does
# not offer Firefox.
if [ -n "${FIREFOX_XPI:-}" ]; then
    unzip -p "$FIREFOX_XPI" manifest.json | grep -q "\"version\": *\"$version\"" || {
        echo "$FIREFOX_XPI is not the add-on of version $version" >&2
        exit 1
    }
    unzip -l "$FIREFOX_XPI" | grep -q 'META-INF/mozilla.rsa' || {
        echo "$FIREFOX_XPI is not signed by Mozilla" >&2
        exit 1
    }
    cp "$FIREFOX_XPI" "$work/files/tidepull-firefox.xpi"
else
    echo "no FIREFOX_XPI: this setup will not offer Firefox"
fi
if find "$work/files/extension" -name '.*' -o -name node_modules -o -name '*.test.*' | grep .; then
    echo "these do not belong in the add-on" >&2
    exit 1
fi

cp LICENSE "$work/files/LICENSE.txt"
cp THIRD-PARTY-LICENSES.txt "$work/files/"
mkdir "$work/files/tools"
cp "$ytdlp" "$work/files/tools/yt-dlp.exe"
cp scripts/yt-dlp-licence.txt "$work/files/tools/yt-dlp-licence.txt"
# The copy is what gets packed, so the copy is checked.
sha256sum --check --status <<<"$ytdlp_sha *$work/files/tools/yt-dlp.exe" || {
    echo "$ytdlp is not the expected file" >&2
    exit 1
}

echo "== icon and version"
"$tools" stamp "$work/files/Tidepull.exe" "$icon" "$version" "Tidepull" Tidepull.exe
"$tools" stamp "$work/files/tidepull-host.exe" "$icon" "$version" "Tidepull browser link" tidepull-host.exe
"$tools" stamp "$work/files/Uninstall.exe" "$icon" "$version" "Uninstall Tidepull" Uninstall.exe
"$tools" stamp "$work/stub.exe" "$icon" "$version" "Tidepull Setup" Tidepull-Setup.exe
"$tools" check "$work/files/Tidepull.exe" "$version"
"$tools" check "$work/files/Uninstall.exe" "$version" imports
# The app still starts and closes, on a desktop nobody sees and with an empty data folder.
"$tools" try "$work/files/Tidepull.exe" "$work/data"
code=0
"$work/files/tidepull-host.exe" </dev/null >/dev/null 2>&1 || code=$?
[ "$code" -lt 126 ] || { echo "tidepull-host.exe does not run ($code)" >&2; exit 1; }

echo "== pack"
setup="$work/Tidepull-Setup.exe"
"$tools" pack "$work/stub.exe" "$work/files" "$version" "$setup"
"$tools" check "$setup" "$version" imports

echo "== try it in a scratch folder"
try="$work/try"
mkdir -p "$try"
test_args=(/S /TESTMODE "/TESTREG=Software\\TidepullTest\\release-$$" "/TESTROOT=$(sed 's|/|\\|g' <<<"$try")")
log="$(sed 's|/|\\|g' <<<"$try")\\log.txt"
"$setup" "${test_args[@]}" "/LOG=$log" || { cat "$try/log.txt" >&2; exit 1; }
for f in $(cd "$work/files" && find . -type f | sed 's| |?|g'); do
    cmp "$work/files/"$f "$try/programs/Tidepull/"$f
done
rm "$try/log.txt"
"$try/programs/Tidepull/Uninstall.exe" "${test_args[@]}" "/LOG=$log"
for _ in $(seq 120); do
    grep -q '^exit code' "$try/log.txt" 2>/dev/null && break
    sleep 0.5
done
grep -q '^exit code 0' "$try/log.txt" || { cat "$try/log.txt" >&2; exit 1; }
[ ! -e "$try/programs/Tidepull" ] || { echo "uninstalling left files" >&2; exit 1; }
reg.exe delete "HKCU\\Software\\TidepullTest\\release-$$" /f >/dev/null 2>&1 || true
[ -n "$(reg.exe query "HKCU\\Software\\TidepullTest" 2>/dev/null)" ] || reg.exe delete "HKCU\\Software\\TidepullTest" /f >/dev/null 2>&1 || true

cp "$setup" "$dist/Tidepull-Setup.exe.new"
mv -f "$dist/Tidepull-Setup.exe.new" "$dist/Tidepull-Setup.exe"
"$tools" sums "$dist/SHA256SUMS.txt" "$dist/Tidepull-Setup.exe"
echo "== done"
cat "$dist/SHA256SUMS.txt"
