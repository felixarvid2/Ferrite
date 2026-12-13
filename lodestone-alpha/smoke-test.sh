#!/bin/sh
# Smoke test of an unpacked Ferrite Lodestone alpha bundle: renders a page to a
# PNG, checks the launcher's argument handling and that the window starts and
# stays up for 10 seconds under Xvfb (needs xvfb-run and libxkbcommon-x11).
#
#   lodestone-alpha/smoke-test.sh <bundle dir>
set -eu
[ $# -eq 1 ] || { echo "usage: $0 <bundle dir>" >&2; exit 2; }
bundle=$(cd "$1" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cat > "$work/page.html" <<'HTML'
<!doctype html><title>smoke</title>
<style>body { font: 16px sans-serif } h1 { color: #b7410e }</style>
<h1>Ferrite Lodestone alpha</h1><p>A paragraph with <a href="https://example.org/">a link</a>.</p>
HTML

"$bundle/lib/lode-shell" --png "$work/out.png" "$work/page.html"
head -c 8 "$work/out.png" | od -An -tx1 | grep -q "89 50 4e 47 0d 0a 1a 0a" ||
  { echo "the PNG render failed" >&2; exit 1; }
echo "ok: PNG render"

for args in "" "--png x.png" "a.html b.html"; do
  # shellcheck disable=SC2086 # split on purpose
  if "$bundle/ferrite-lodestone-alpha" $args 2>/dev/null; then
    echo "the launcher accepted '$args'" >&2
    exit 1
  fi
done
echo "ok: launcher arguments"

status=0
timeout 10 xvfb-run -a "$bundle/ferrite-lodestone-alpha" "$work/page.html" || status=$?
[ "$status" -eq 124 ] || { echo "the window exited with $status within 10 s" >&2; exit 1; }
echo "ok: window stays up under Xvfb"
