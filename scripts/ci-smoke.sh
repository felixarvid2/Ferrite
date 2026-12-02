#!/usr/bin/env bash
# CI smoke test of the real browser: starts the release build under Xvfb,
# loads a page, opens a tab with Ctrl+T (.claude/skills/ferrite-e2e/scripts/smoke.sh).
# Installs the tools it needs on a GitHub Ubuntu runner. Needs network access
# (it loads https://example.com) and a built target/release/ferrite.
#
#   scripts/ci-smoke.sh [screenshot.png]
set -euo pipefail
cd "$(dirname "$0")/.."
SHOT="${1:-$PWD/smoke.png}"
[ -x target/release/ferrite ] || { echo "build first: cargo build --release" >&2; exit 2; }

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

export FERRITE_BIN="$PWD/target/release/ferrite"
export LD_LIBRARY_PATH="${LD_LIBRARY_PATH:-$HOME/.local/share/cef}"
if .claude/skills/ferrite-e2e/scripts/smoke.sh --shot "$SHOT"; then exit 0; fi
# Diagnostics: run the browser once more with Chromium's own logging.
echo "---- ferrite with --enable-logging=stderr (20 s) ----"
Xvfb :89 -screen 0 1280x800x24 >/dev/null 2>&1 & XP=$!
sleep 1
DISPLAY=:89 FERRITE_DATA_DIR="$(mktemp -d)" RUST_LOG=debug timeout 20 "$FERRITE_BIN" --no-sandbox \
  --enable-logging=stderr --v=0 about:blank 2>&1 | tail -80 || true
kill $XP 2>/dev/null || true
exit 1
