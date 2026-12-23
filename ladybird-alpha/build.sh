#!/usr/bin/env bash
# Builds Ferrite Ladybird alpha: Ladybird at the commit in LADYBIRD_REV with
# ferrite-defaults.patch, as an AppImage for Linux x86_64.
#
#   ladybird-alpha/build.sh <ladybird checkout> <output dir> [configure]
#
# With "configure" it stops after vcpkg has built the dependencies and CMake has
# configured the build (CI saves the vcpkg cache at that point).
#
# Needs what Ladybird's own Linux build needs: run its
# Meta/Docker/ci/install-build-dependencies.sh (as root) first. The checkout must
# be at LADYBIRD_REV and is patched in place. Writes
# <output dir>/ferrite-ladybird-alpha-<VERSION>-linux-x86_64.AppImage, the source
# code of its LGPL libraries (-third-party-sources.tar) and their .sha256 files.
set -euo pipefail
[ $# -eq 2 ] || { [ $# -eq 3 ] && [ "$3" = configure ]; } ||
  { echo "usage: $0 <ladybird checkout> <output dir> [configure]" >&2; exit 2; }

here=$(cd "$(dirname "$0")" && pwd)
src=$(cd "$1" && pwd)
mkdir -p "$2"
out=$(cd "$2" && pwd)
version=$(cat "$here/VERSION")
tag=$(cat "$here/LADYBIRD_TAG")
rev=$(cat "$here/LADYBIRD_REV")

[ "$(git -C "$src" rev-parse HEAD)" = "$rev" ] ||
  { echo "$src is not at LADYBIRD_REV ($rev)" >&2; exit 1; }

# Apply the patch once; a second run on the same checkout finds it applied.
if git -C "$src" apply --check "$here/ferrite-defaults.patch" 2>/dev/null; then
  git -C "$src" apply "$here/ferrite-defaults.patch"
elif ! git -C "$src" apply --reverse --check "$here/ferrite-defaults.patch" 2>/dev/null; then
  echo "ferrite-defaults.patch does not apply to $src" >&2
  exit 1
fi

cd "$src"
export CC=clang CXX=clang++

# Ubuntu before 26.04 has no Qt 6.10, so Ladybird builds and bundles Qt with vcpkg
# (as its own release build does).
cmake_options=()
. /etc/os-release
if [ "${ID:-}" = ubuntu ] && dpkg --compare-versions "${VERSION_ID:-0}" lt 26; then
  cmake_options+=(-DLADYBIRD_BUILD_QT=ON)
fi

./Meta/ladybird.py vcpkg --preset Distribution
cmake --preset Distribution -B Build \
  -DLADYBIRD_BASELINE_CPU_TARGET=ON \
  -DCMAKE_C_COMPILER=clang -DCMAKE_CXX_COMPILER=clang++ \
  "-DLADYBIRD_VERSION=$tag" \
  "${cmake_options[@]}"
[ "${3:-}" != configure ] || exit 0
cmake --build Build

# Ladybird's AppImage script, with Ferrite's file name and no update information:
# the official one names download.ladybird.org, which would replace this build
# with the official Ladybird.
package="$out/package-appimage.sh"
sed -e 's|^name="ladybird-${version}-Linux-${architecture}.AppImage"$|name="ferrite-ladybird-alpha-${version}-linux-${architecture}.AppImage"|' \
    -e 's|^    -u "$update_information" "$appdir"|    "$appdir"|' \
    -e 's|^echo AppImage >"$appdir/usr/share/Lagom/package-format"$|&\nsed -i "0,/^Name=/s/^Name=.*/Name=Ferrite (Ladybird alpha)/" "$appdir/usr/share/applications/org.ladybird.Ladybird.desktop"|' \
    Meta/package-appimage.sh > "$package"
for expected in 'name="ferrite-ladybird-alpha-' 'Name=Ferrite (Ladybird alpha)' '    "$appdir" "$output_directory/$name"'; do
  grep -qF "$expected" "$package" || { echo "Meta/package-appimage.sh changed; update build.sh ($expected)" >&2; exit 1; }
done
! grep -q 'update_information" "\$appdir' "$package" || { echo "update information still set" >&2; exit 1; }
bash "$package" Build "$version" x86_64 "$out"
rm "$package"

# The source code of the LGPL libraries in the AppImage (Qt, FFmpeg, ...), as
# vcpkg built them; the release publishes it next to the AppImage.
cmake --build Build --target third_party_sources
mv Build/third-party-sources.tar "$out/ferrite-ladybird-alpha-$version-third-party-sources.tar"

cd "$out"
appimage="ferrite-ladybird-alpha-$version-linux-x86_64.AppImage"
sha256sum "$appimage" > "$appimage.sha256"
sha256sum "ferrite-ladybird-alpha-$version-third-party-sources.tar" > "ferrite-ladybird-alpha-$version-third-party-sources.tar.sha256"
ls -l "$out"
