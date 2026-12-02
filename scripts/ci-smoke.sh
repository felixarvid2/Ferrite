#!/usr/bin/env bash
# CI smoke test of the real browser: builds the release bundle (dist/ferrite,
# the same layout the packages ship), starts it under Xvfb, loads a page and
# opens a tab with Ctrl+T (.claude/skills/ferrite-e2e/scripts/smoke.sh).
# Installs the tools it needs on a GitHub Ubuntu runner. Needs network access
# (it loads https://example.com) and CEF in $CEF_PATH (scripts/setup-cef.sh).
#
#   scripts/ci-smoke.sh [screenshot.png]
set -euo pipefail
cd "$(dirname "$0")/.."
SHOT="${1:-$PWD/smoke.png}"
export CEF_PATH="${CEF_PATH:-$HOME/.local/share/cef}"
scripts/bundle.sh >/dev/null

missing=""
for t in Xvfb:xvfb openbox:openbox xdotool:xdotool import:imagemagick; do
  command -v "${t%%:*}" >/dev/null || missing="$missing ${t#*:}"
done
if [ -n "$missing" ]; then
  APT="-o Acquire::Retries=3 -o Acquire::http::Timeout=30 -o Acquire::https::Timeout=30"
  sudo apt-get $APT update -q >/dev/null || true
  sudo apt-get $APT install -y -q --no-install-recommends $missing
fi
if ! node -e "require('playwright')" 2>/dev/null && ! [ -d "$(npm root -g)/playwright" ]; then
  # Only the client library: the scripts attach to Ferrite's own Chromium over CDP.
  PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 npm install -g --silent playwright@1
fi

export FERRITE_BIN="$PWD/dist/ferrite/ferrite"
if .claude/skills/ferrite-e2e/scripts/smoke.sh --shot "$SHOT"; then exit 0; fi
# Diagnostics: run the browser once more with Chromium's own logging.
echo "---- environment ----"; env | grep -E '^(LANG|LC_|LANGUAGE)' || true
ls "$(dirname "$FERRITE_BIN")" | tr '\n' ' '; echo; ls "$(dirname "$FERRITE_BIN")/locales" | wc -l
echo "---- ferrite with --enable-logging=stderr (20 s) ----"
Xvfb :89 -screen 0 1280x800x24 >/dev/null 2>&1 & XP=$!
sleep 1
DISPLAY=:89 FERRITE_DATA_DIR="$(mktemp -d)" RUST_LOG=debug timeout 20 "$FERRITE_BIN" --no-sandbox \
  --enable-logging=stderr --v=0 about:blank 2>&1 | tail -80 || true
kill $XP 2>/dev/null || true
exit 1
