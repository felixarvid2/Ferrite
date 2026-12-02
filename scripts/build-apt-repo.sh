#!/usr/bin/env bash
# Build a signed flat apt repository from .deb files.
#
#   scripts/build-apt-repo.sh <deb dir> <out dir> <label>
#
# <deb dir> holds the .deb files (amd64 and/or arm64). <out dir> receives the
# packages plus Packages, Packages.gz, Release, InRelease, Release.gpg and the
# public keyring (<label lowercase>-archive-keyring.gpg). The key comes from
# APT_SIGNING_KEY (an ASCII-armoured secret key) and APT_SIGNING_PASSPHRASE
# (optional).
#
# The repository is "flat" (no dists/ tree) so it can live as the assets of a
# GitHub release; apt reads it with `Suites: ./`. Origin is "Ferrite" for every
# edition, so one unattended-upgrades pattern ("origin=Ferrite") covers both.
set -euo pipefail
[ $# -eq 3 ] || { echo "usage: $0 <deb dir> <out dir> <label>" >&2; exit 2; }
DEBS="$(cd "$1" && pwd)"; OUT="$2"; LABEL="$3"
[ -n "${APT_SIGNING_KEY:-}" ] || { echo "APT_SIGNING_KEY is not set" >&2; exit 2; }
command -v apt-ftparchive >/dev/null || { echo "apt-ftparchive missing (apt install apt-utils)" >&2; exit 2; }
ls "$DEBS"/*.deb >/dev/null 2>&1 || { echo "no .deb files in $DEBS" >&2; exit 2; }

mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"
cp "$DEBS"/*.deb "$OUT/"

# Short path on purpose: gpg-agent's socket path must fit in 108 bytes.
GNUPGHOME="$(mktemp -d /tmp/ferrite-gpg.XXXXXX)"; export GNUPGHOME
trap 'gpgconf --kill all >/dev/null 2>&1 || true; rm -rf "$GNUPGHOME"' EXIT
printf '%s\n' "$APT_SIGNING_KEY" | gpg --batch --quiet --import
KEYID="$(gpg --batch --list-secret-keys --with-colons | awk -F: '/^sec/ {print $5; exit}')"
[ -n "$KEYID" ] || { echo "APT_SIGNING_KEY holds no secret key" >&2; exit 1; }
SIGN=(gpg --batch --yes --pinentry-mode loopback --passphrase "${APT_SIGNING_PASSPHRASE:-}" --local-user "$KEYID" --digest-algo SHA512)

cd "$OUT"
apt-ftparchive packages . > Packages
gzip -9nkf Packages
ARCHES="$(sed -n 's/^Architecture: //p' Packages | sort -u | tr '\n' ' ' | sed 's/ $//')"
apt-ftparchive \
  -o APT::FTPArchive::Release::Origin=Ferrite \
  -o "APT::FTPArchive::Release::Label=$LABEL" \
  -o APT::FTPArchive::Release::Suite=stable \
  -o APT::FTPArchive::Release::Codename=stable \
  -o "APT::FTPArchive::Release::Architectures=$ARCHES" \
  -o "APT::FTPArchive::Release::Description=$LABEL packages (https://github.com/felixarvid2/Ferrite)" \
  release . > Release
"${SIGN[@]}" --clearsign -o InRelease Release
"${SIGN[@]}" --detach-sign --armor -o Release.gpg Release
gpg --batch --export "$KEYID" > "$(echo "$LABEL" | tr '[:upper:]' '[:lower:]')-archive-keyring.gpg"
echo "apt repository in $OUT ($ARCHES), signed by $KEYID:"
ls -1 "$OUT"
