#!/bin/sh
# Smoke test of an unpacked Ferrite Lodestone alpha bundle, with a home folder of its
# own: the launcher's arguments, a page with a script in the sandbox (smoke.py drives
# the window), that the window stays up, and that nothing of an installed Ferrite is
# touched. Needs python3, xvfb-run and libxkbcommon-x11.
#
#   lodestone-alpha/smoke-test.sh <bundle dir>
set -eu
[ $# -eq 1 ] || { echo "usage: $0 <bundle dir>" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
bundle=$(cd "$1" && pwd)
launcher=$bundle/ferrite-lodestone-alpha
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOME="$work/home"
unset XDG_CONFIG_HOME XDG_DATA_HOME WAYLAND_DISPLAY
# What an installed Ferrite keeps (core/src/profile.rs).
mkdir -p "$HOME/.local/share/ferrite/profiles/default"
echo '{}' > "$HOME/.local/share/ferrite/profiles/default/settings.json"
before=$(cd "$HOME/.local/share/ferrite" && find . -type f -exec sha256sum {} + | sort)

"$launcher" --version | grep -q "$(cat "$bundle/VERSION")"
for args in "--png x.png" "a.html b.html" "--mcp --png"; do
  # shellcheck disable=SC2086 # split on purpose
  if "$launcher" $args 2>/dev/null; then
    echo "the launcher accepted '$args'" >&2
    exit 1
  fi
done
echo "ok: launcher arguments"

xvfb-run -a -s "-screen 0 1280x900x24" python3 "$here/smoke.py" "$launcher"

[ "$(stat -c %a "$HOME/.config/ferrite-lodestone" "$HOME/.local/share/ferrite-lodestone" | sort -u)" = 700 ] ||
  { echo "the profile folders are not private" >&2; exit 1; }
[ "$before" = "$(cd "$HOME/.local/share/ferrite" && find . -type f -exec sha256sum {} + | sort)" ] ||
  { echo "Ferrite's own profile changed" >&2; exit 1; }
echo "ok: a profile of its own"

status=0
timeout 10 xvfb-run -a "$launcher" || status=$?
[ "$status" -eq 124 ] || { echo "the window exited with $status within 10 s" >&2; exit 1; }
echo "ok: the window with the start page stays up"
