#!/usr/bin/env bash
# Makes the folder of the add-on for Firefox: the same files as for the other browsers, with
# Firefox's own manifest. Usage: scripts/firefox-addon.sh <new folder>
#
# Firefox installs only add-ons that Mozilla has signed. With an account at addons.mozilla.org
# and its API keys:
#   npx web-ext sign --source-dir <new folder> --channel unlisted \
#       --api-key <JWT issuer> --api-secret <JWT secret>
# The signed .xpi goes into the setup program with FIREFOX_XPI=<file> scripts/build-release.sh
set -euo pipefail
cd "$(dirname "$0")/.."
out="${1:?usage: scripts/firefox-addon.sh <new folder>}"
[ ! -e "$out" ] || { echo "$out is already there" >&2; exit 1; }
mkdir -p "$out"
cp -r extension/. "$out/"
mv "$out/manifest.firefox.json" "$out/manifest.json"
rm -f "$out/README.md"
echo "$out"
