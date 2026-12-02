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
.claude/skills/ferrite-e2e/scripts/smoke.sh --shot "$SHOT"
