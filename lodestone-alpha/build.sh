#!/bin/sh
# Builds the Ferrite Lodestone alpha bundle from a Lodestone checkout at
# LODESTONE_REV: Lodestone's lode-shell, the launcher, the release notes and the
# licences, as <out dir>/ferrite-lodestone-alpha-<VERSION>-linux-<arch>.tar.gz
# with a .sha256 file next to it.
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

(cd "$src" && cargo build --release --locked -p lode-shell)

name="ferrite-lodestone-alpha-$version-linux-$(uname -m)"
stage="$out/$name"
rm -rf "$stage" "$out/$name.tar.gz" "$out/$name.tar.gz.sha256"
mkdir -p "$stage/lib" "$stage/licenses"
install -m 0755 "$src/target/release/lode-shell" "$stage/lib/lode-shell"
install -m 0755 "$here/ferrite-lodestone-alpha" "$stage/ferrite-lodestone-alpha"
install -m 0644 "$here/RELEASE_NOTES.md" "$stage/README.md"
echo "$rev" > "$stage/LODESTONE_REV"
install -m 0644 "$here/../LICENSE" "$stage/licenses/Ferrite-LICENSE"
install -m 0644 "$src/LICENSE-MIT" "$stage/licenses/Lodestone-LICENSE-MIT"
install -m 0644 "$src/LICENSE-APACHE" "$stage/licenses/Lodestone-LICENSE-APACHE"
install -m 0644 "$src/crates/lode-text/fonts/LICENSE-DejaVu.txt" "$stage/licenses/DejaVu-fonts.txt"
# Every crate compiled into lode-shell on this platform, with its licence.
(cd "$src" && cargo metadata --locked --format-version 1 \
  --filter-platform "$(rustc -vV | sed -n 's/^host: //p')") |
  python3 "$here/third_party.py" lode-shell > "$stage/licenses/THIRD-PARTY.txt"

tar -C "$out" -czf "$out/$name.tar.gz" "$name"
(cd "$out" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "$out/$name.tar.gz"
