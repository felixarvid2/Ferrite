#!/usr/bin/env bash
# Look for security updates and apply them to the working tree:
#   - a newer `cef` crate on crates.io (= a newer Chromium with its security fixes);
#   - Rust crates with a RustSec advisory (`cargo audit`), in the desktop
#     workspace and in android/rust, updated within their semver range.
# If anything changed, the patch version goes up (Cargo.toml and
# android/gradle.properties) and the release notes get a "Security update"
# section. Nothing is committed.
#
#   scripts/security-update.sh [--force]     (--force: bump even without findings)
#
# Writes changed=true|false and version=<new version> to $GITHUB_OUTPUT when
# set, and a Markdown summary to security-update.md.
set -euo pipefail
cd "$(dirname "$0")/.."
case "${1:-}" in ""|--force) ;; *) sed -n "2,14p" "$0" | sed "s/^# \{0,1\}//"; exit 2;; esac
FORCE=0; [ "${1:-}" = --force ] && FORCE=1
command -v cargo-audit >/dev/null || { echo "cargo-audit missing (cargo install cargo-audit)" >&2; exit 2; }
command -v jq >/dev/null || { echo "jq missing" >&2; exit 2; }
UA="ferrite-security-updates (https://github.com/felixarvid2/Ferrite)"
notes=()

# ---- Chromium (CEF) ----------------------------------------------------------
pin="$(grep -oP 'cef = \{ version = "=\K[^"]+' app/Cargo.toml)"
full="$(curl -fsS -A "$UA" https://crates.io/api/v1/crates/cef | jq -r '.crate.max_stable_version')"
latest="${full%%+*}"
newer="$(printf '%s\n%s\n' "$pin" "$latest" | sort -V | tail -1)"
if [ -n "$latest" ] && [ "$latest" != "$pin" ] && [ "$newer" = "$latest" ]; then
  sed -i "s/cef = { version = \"=$pin\"/cef = { version = \"=$latest\"/" app/Cargo.toml
  cargo update -q -p cef
  notes+=("Chromium engine: \`cef\` $pin → $latest (CEF ${full#*+}).")
  echo "cef $pin -> $latest"
else
  echo "cef $pin is the newest ($latest)"
fi
# A newer CEF binary used ahead of its crate (OVERRIDE in scripts/cef-version.sh)
# is obsolete once the crate has caught up: drop it.
if grep -q '^OVERRIDE="[^"]' scripts/cef-version.sh && \
   [ "$(scripts/cef-version.sh 2>/dev/null)" = "$(scripts/cef-version.sh --crate)" ]; then
  sed -i 's/^OVERRIDE=.*/OVERRIDE=""/; s/^INCLUDE_SHA=.*/INCLUDE_SHA=""/' scripts/cef-version.sh
  echo "removed the CEF override (the cef crate has caught up)"
fi

# ---- RustSec advisories ------------------------------------------------------
audit_fix() { # <dir> <label>
  local dir="$1" label="$2" json vulns
  json="$(cd "$dir" && cargo audit --json 2>/dev/null || true)"
  vulns="$(jq -r '.vulnerabilities.list[]? | "\(.package.name)@\(.package.version) \(.advisory.id)"' <<<"$json" | sort -u)"
  [ -z "$vulns" ] && { echo "$label: no advisories"; return; }
  while read -r spec id; do
    if (cd "$dir" && cargo update -q -p "$spec"); then
      notes+=("$label: \`${spec%@*}\` updated from ${spec#*@} ($id).")
    fi
  done <<<"$vulns"
  local left
  left="$(cd "$dir" && cargo audit --json 2>/dev/null | jq -r '.vulnerabilities.list[]? | "\(.package.name) \(.advisory.id)"' | sort -u || true)"
  if [ -n "$left" ]; then
    notes+=("$label: still affected (no compatible fix): $(tr '\n' ';' <<<"$left")")
  fi
}
audit_fix . "Desktop"
audit_fix android/rust "Android"

# Only real changes count (a note about unfixable advisories alone does not).
changed=false
git diff --quiet -- app/Cargo.toml Cargo.lock android/rust/Cargo.lock || changed=true
[ $FORCE = 1 ] && changed=true

version="$(awk -F'"' '/^\[workspace.package\]/ {p=1} p && /^version/ {print $2; exit}' Cargo.toml)"
if [ $changed = true ]; then
  IFS=. read -r ma mi pa <<<"$version"
  new="$ma.$mi.$((pa + 1))"
  sed -i "0,/^version = \"$version\"/s//version = \"$new\"/" Cargo.toml
  sed -i "s/^ferriteVersion=.*/ferriteVersion=$new/" android/gradle.properties
  cargo update -q -w
  [ ${#notes[@]} -eq 0 ] && notes+=("Rebuilt with the current dependencies.")
  {
    echo "## Security update $new"
    echo
    printf -- '- %s\n' "${notes[@]}"
  } > security-update.md
  for f in packaging/RELEASE_NOTES.md packaging/RELEASE_NOTES-mcp.md; do
    python3 -I - "$f" security-update.md <<'PY'
import sys, re
path, block = sys.argv[1], open(sys.argv[2]).read().strip()
t = open(path).read()
start, end = "<!-- security-update -->", "<!-- /security-update -->"
section = f"{start}\n{block}\n{end}"
if start in t and end in t:
    t = re.sub(re.escape(start) + r".*?" + re.escape(end), lambda m: section, t, flags=re.S)
else:
    parts = t.split("\n\n", 1)
    t = parts[0] + "\n\n" + section + "\n\n" + (parts[1] if len(parts) > 1 else "")
open(path, "w").write(t)
PY
  done
  version="$new"
  echo "version $version"
else
  { echo "## No security updates"; echo; printf -- '- %s\n' "${notes[@]:-Everything is up to date.}"; } > security-update.md
fi
cat security-update.md
if [ -n "${GITHUB_OUTPUT:-}" ]; then
  { echo "changed=$changed"; echo "version=$version"; } >> "$GITHUB_OUTPUT"
fi
