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
engine="$src/third_party/javascript-lodestone"
[ -f "$engine/Cargo.toml" ] || { echo "the submodules are missing: git submodule update --init --recursive" >&2; exit 1; }
if git -C "$src" submodule status --recursive | grep -q '^[^ ]'; then
  echo "a submodule is not at the commit that $rev pins" >&2
  exit 1
fi

(cd "$src" && python3 tools/pgo.py)

name="ferrite-lodestone-alpha-$version-linux-$(uname -m)"
stage="$out/$name"
rm -rf "$stage" "$out/$name.tar.gz" "$out/$name.tar.gz.sha256"
mkdir -p "$stage/lib" "$stage/licenses"
install -m 0755 "$src/target/pgo/lode-shell" "$stage/lib/lode-shell"
install -m 0755 "$here/ferrite-lodestone-alpha" "$stage/ferrite-lodestone-alpha"
install -m 0644 "$here/settings" "$here/start.html" "$stage/lib/"
install -m 0644 "$here/RELEASE_NOTES.md" "$stage/README.md"
install -m 0644 "$here/VERSION" "$stage/VERSION"
echo "$rev" > "$stage/LODESTONE_REV"
install -m 0644 "$here/../LICENSE" "$stage/licenses/Ferrite-LICENSE"
install -m 0644 "$src/LICENSE-MIT" "$stage/licenses/Lodestone-LICENSE-MIT"
install -m 0644 "$src/LICENSE-APACHE" "$stage/licenses/Lodestone-LICENSE-APACHE"
for font in "$src"/crates/lode-text/fonts/LICENSE-*.txt; do
  name_of=${font##*/LICENSE-}
  install -m 0644 "$font" "$stage/licenses/${name_of%.txt}-fonts.txt"
done
install -m 0644 "$src/crates/lode-js/src/dom/web/intl/LICENSE-CLDR" "$stage/licenses/CLDR.txt"
install -m 0644 "$engine/LICENSE" "$stage/licenses/JavaScript-lodestone-LICENSE"
install -m 0644 "$engine/NOTICE" "$stage/licenses/JavaScript-lodestone-NOTICE"
for text in "$engine"/LICENSES/*.txt; do
  install -m 0644 "$text" "$stage/licenses/JavaScript-lodestone-${text##*/}"
done
# Every crate compiled into lode-shell on this platform, with its licence.
(cd "$src" && cargo metadata --locked --format-version 1 \
  --filter-platform "$(rustc -vV | sed -n 's/^host: //p')") |
  python3 "$here/third_party.py" lode-shell > "$stage/licenses/THIRD-PARTY.txt"

tar -C "$out" -czf "$out/$name.tar.gz" "$name"
(cd "$out" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "$out/$name.tar.gz"
