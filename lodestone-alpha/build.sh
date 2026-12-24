#!/bin/sh
# Builds the Ferrite Lodestone alpha bundle from a Lodestone checkout at
# LODESTONE_REV: Lodestone's lode-shell, the launcher, the release notes and the
# licences, as <out dir>/ferrite-lodestone-alpha-<VERSION>-linux-<arch>.tar.gz
# with a .sha256 file next to it. Lodestone's tools/pgo.py builds lode-shell twice, the
# second time with a profile of the first loading saved pages; it needs the checkout's
# submodules and `rustup component add llvm-tools`.
#
#   lodestone-alpha/build.sh <lodestone checkout> <out dir>
set -eu
[ $# -eq 2 ] || { echo "usage: $0 <lodestone checkout> <out dir>" >&2; exit 2; }
here=$(cd "$(dirname "$0")" && pwd)
src=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
version=$(cat "$here/VERSION")
rev=$(cat "$here/LODESTONE_REV")
actual=$(git -C "$src" rev-parse HEAD)
[ "$actual" = "$rev" ] || { echo "the checkout is at $actual, LODESTONE_REV is $rev" >&2; exit 1; }

(cd "$src" && python3 tools/pgo.py)

name="ferrite-lodestone-alpha-$version-linux-$(uname -m)"
stage="$out/$name"
rm -rf "$stage" "$out/$name.tar.gz" "$out/$name.tar.gz.sha256"
mkdir -p "$stage/lib" "$stage/licenses"
install -m 0755 "$src/target/pgo/lode-shell" "$stage/lib/lode-shell"
install -m 0755 "$here/ferrite-lodestone-alpha" "$stage/ferrite-lodestone-alpha"
install -m 0644 "$here/RELEASE_NOTES.md" "$stage/README.md"
echo "$rev" > "$stage/LODESTONE_REV"
install -m 0644 "$here/../LICENSE" "$stage/licenses/Ferrite-LICENSE"
install -m 0644 "$src/LICENSE-MIT" "$stage/licenses/Lodestone-LICENSE-MIT"
install -m 0644 "$src/LICENSE-APACHE" "$stage/licenses/Lodestone-LICENSE-APACHE"
install -m 0644 "$src/third_party/javascript-lodestone/LICENSE" "$stage/licenses/JavaScript-lodestone-LICENSE"
install -m 0644 "$src/third_party/javascript-lodestone/NOTICE" "$stage/licenses/JavaScript-lodestone-NOTICE"
mkdir "$stage/licenses/JavaScript-lodestone"
install -m 0644 "$src/third_party/javascript-lodestone/LICENSES/"* "$stage/licenses/JavaScript-lodestone/"
install -m 0644 "$src/crates/lode-js/src/dom/web/intl/LICENSE-CLDR" "$stage/licenses/CLDR-LICENSE"
for font in DejaVu Liberation Noto OpenSans; do
  install -m 0644 "$src/crates/lode-text/fonts/LICENSE-$font.txt" "$stage/licenses/$font-fonts.txt"
done
# Every crate compiled into lode-shell on this platform, with its licence.
(cd "$src" && cargo metadata --locked --format-version 1 \
  --filter-platform "$(rustc -vV | sed -n 's/^host: //p')") |
  python3 "$here/third_party.py" lode-shell > "$stage/licenses/THIRD-PARTY.txt"

tar -C "$out" -czf "$out/$name.tar.gz" "$name"
(cd "$out" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "$out/$name.tar.gz"
