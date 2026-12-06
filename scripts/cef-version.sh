#!/usr/bin/env bash
# Which CEF (Chromium) binary Ferrite ships, and a check that a CEF directory
# or bundle really is that build.
#
#   scripts/cef-version.sh                  print the CEF version to install
#   scripts/cef-version.sh --check DIR [LIB]
#       fail unless DIR (a CEF directory from setup-cef.sh) holds that version
#       and DIR/libcef.so (or LIB, e.g. the bundled copy) is its Chromium
#
# Normally the version is the one the cef crate was generated from (the build
# metadata of cef-dll-sys in Cargo.lock, e.g. 158.0.0+158.0.6 -> 158.0.6).
# cef-rs publishes new crates some days after CEF ships a Chromium security
# release, so OVERRIDE below may name a newer CEF of the same branch. It is used
# only while it is newer than the crate's version with the same major, and only
# if its headers equal the crate's apart from the version strings (INCLUDE_SHA,
# checked by setup-cef.sh): same API and ABI, so the crate's bindings fit it.
# Once a cef crate with that CEF or newer is out, the override is ignored and
# can be removed. How to set one: docs/ENGINE_UPDATES.md.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

OVERRIDE="158.0.7+g8900448+chromium-158.0.8127.108"
# include_sha of the crate's CEF headers (158.0.6), see include_sha below.
INCLUDE_SHA="c99c6164ecdf26834e76d50fc27dfef04bf47e483b057024868e3f6568b9f1e0"

crate_version() { # 158.0.0+158.0.6 -> 158.0.6
  awk '/^name = "cef-dll-sys"$/ {getline; gsub(/"/, "", $3); print $3; exit}' "$ROOT/Cargo.lock" | sed 's/^[^+]*+//'
}

# sha256 of a CEF include/ tree without the version strings (cef_version.h and
# the "last updated" dates in cef_api_versions.h).
include_sha() {
  (cd "$1/include" && find . -type f ! -name cef_version.h | LC_ALL=C sort | while read -r f; do
    echo "== $f"; sed -E 's#^// (Next|Experimental) version last updated .*##' "$f"
  done | sha256sum | cut -d' ' -f1)
}

newer() { # is $1 > $2 (x.y.z)
  [ "$1" != "$2" ] && [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -1)" = "$1" ]
}

expected() {
  local crate o
  crate="$(crate_version)"
  [ -n "$crate" ] || { echo "cef-dll-sys not found in Cargo.lock" >&2; exit 1; }
  o="${OVERRIDE%%+*}"
  if [ -n "$OVERRIDE" ] && [ "${o%%.*}" = "${crate%%.*}" ] && newer "$o" "$crate"; then
    echo "$OVERRIDE"
  else
    [ -n "$OVERRIDE" ] && echo "cef-version.sh: ignoring OVERRIDE $OVERRIDE (the cef crate has CEF $crate); remove it" >&2
    echo "$crate"
  fi
}

case "${1:-}" in
  "") expected ;;
  --crate) crate_version ;;
  --include-sha) include_sha "$2" ;;
  --override-sha) [ "$(expected)" = "$OVERRIDE" ] && echo "$INCLUDE_SHA" || true ;;
  --check)
    dir="$2"; lib="${3:-$2/libcef.so}"
    want="$(expected)"
    # setup-cef.sh keeps the real name here when it relabels archive.json.
    json="$dir/archive.real.json"; [ -f "$json" ] || json="$dir/archive.json"
    name="$(grep -oP '"name": *"\K[^"]+' "$json")"
    if ! [[ "$name" =~ ^cef_binary_([0-9.]+)\+g[0-9a-f]+\+chromium-([0-9.]+)_linux(64|arm64)_minimal ]]; then
      echo "$dir is not a standard CEF build ($name): version check skipped"; exit 0
    fi
    have="${BASH_REMATCH[1]}"; chromium="${BASH_REMATCH[2]}"
    if [ "$have" != "${want%%+*}" ]; then
      echo "$dir has CEF $have, expected ${want%%+*}: run scripts/setup-cef.sh" >&2; exit 1
    fi
    if ! grep -aqF "$chromium" "$lib"; then
      echo "$lib is not Chromium $chromium" >&2; exit 1
    fi
    echo "CEF $have (Chromium $chromium) in $lib"
    ;;
  *) sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'; exit 2 ;;
esac
