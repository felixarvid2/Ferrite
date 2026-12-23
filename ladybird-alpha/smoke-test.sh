#!/usr/bin/env bash
# Smoke test of a Ferrite Ladybird alpha AppImage. It unpacks the AppImage (no
# FUSE needed) and checks that:
#   - it carries no update information, so AppImage updaters leave it alone;
#   - the desktop entry is named "Ferrite (Ladybird alpha)";
#   - headless Ladybird renders a local page and runs its JavaScript;
#   - the profile goes to Ferrite-Ladybird directories, not Ladybird's;
#   - the window starts and stays up for 20 seconds under Xvfb.
# Needs xvfb-run.
#
#   ladybird-alpha/smoke-test.sh <AppImage>
set -euo pipefail
[ $# -eq 1 ] || { echo "usage: $0 <AppImage>" >&2; exit 2; }
appimage=$(realpath "$1")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
cd "$work"
chmod +x "$appimage"

info=$("$appimage" --appimage-updateinformation 2>/dev/null || true)
[ -z "$info" ] || { echo "the AppImage has update information: $info" >&2; exit 1; }
echo "ok: no update information"

"$appimage" --appimage-extract >/dev/null
app="$work/squashfs-root/AppRun"
desktop=$(find squashfs-root -maxdepth 1 -name '*.desktop' | head -1)
grep -qx 'Name=Ferrite (Ladybird alpha)' "$desktop" ||
  { echo "the desktop entry is not named Ferrite (Ladybird alpha)" >&2; exit 1; }
echo "ok: desktop entry"

# A throw-away home, so the profile directories can be checked.
export HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" XDG_DATA_HOME="$work/home/.local/share" \
  XDG_CACHE_HOME="$work/home/.cache" XDG_RUNTIME_DIR="$work/runtime"
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"

cat > "$work/page.html" <<'HTML'
<!doctype html><title>smoke</title>
<h1>Ferrite Ladybird alpha</h1>
<p id="js">JavaScript did not run</p>
<script>document.getElementById("js").textContent = "JavaScript says " + (6 * 7);</script>
HTML

timeout 180 "$app" --headless=text "file://$work/page.html" > "$work/text.txt" 2> "$work/headless.log" || {
  echo "headless Ladybird failed:" >&2; tail -20 "$work/headless.log" >&2; exit 1; }
grep -q "Ferrite Ladybird alpha" "$work/text.txt" && grep -q "JavaScript says 42" "$work/text.txt" ||
  { echo "unexpected page text:" >&2; cat "$work/text.txt" >&2; exit 1; }
echo "ok: headless render with JavaScript"

[ -d "$XDG_CONFIG_HOME/Ferrite-Ladybird" ] || [ -d "$XDG_DATA_HOME/Ferrite-Ladybird" ] ||
  { echo "no Ferrite-Ladybird profile directory was created" >&2; find "$HOME" -maxdepth 3 >&2; exit 1; }
for dir in "$XDG_CONFIG_HOME/Ladybird" "$XDG_DATA_HOME/Ladybird" "$XDG_CACHE_HOME/Ladybird"; do
  [ ! -e "$dir" ] || { echo "$dir was created; the profile should be under Ferrite-Ladybird" >&2; exit 1; }
done
echo "ok: own profile directories"

status=0
timeout 20 xvfb-run -a "$app" "file://$work/page.html" > "$work/window.log" 2>&1 || status=$?
[ "$status" -eq 124 ] || { echo "the window exited with $status within 20 s:" >&2; tail -20 "$work/window.log" >&2; exit 1; }
echo "ok: window stays up under Xvfb"
