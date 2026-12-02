#!/usr/bin/env bash
# Create the two long-lived signing keys for releases, on your own computer,
# and store them as GitHub Actions secrets of felixarvid2/Ferrite:
#
#   android  the Android signing key (keystore). Without it every APK is signed
#            with a throw-away key and cannot update an installed Ferrite.
#            Secrets: ANDROID_KEYSTORE_BASE64, ANDROID_KEYSTORE_PASSWORD,
#            ANDROID_KEY_ALIAS, ANDROID_KEY_PASSWORD.
#   apt      the key that signs the apt repository for automatic updates of the
#            .deb packages (docs/UPDATES.md). Secret: APT_SIGNING_KEY.
#
#   scripts/make-release-keys.sh android|apt|both [backup dir, default ~/ferrite-keys]
#
# Needs: keytool (sudo apt install openjdk-17-jre-headless) for android, gpg for
# apt, and the GitHub CLI logged in (gh auth login) to store the secrets; without
# gh it prints what to paste in Settings > Secrets and variables > Actions.
#
# The keys never leave your computer except as encrypted GitHub secrets. Keep
# the backup directory safe (e.g. a password manager or an encrypted USB stick):
# losing the Android key means users must uninstall to update; losing the apt
# key means everyone must reinstall the .deb once.
set -euo pipefail
WHAT="${1:-}"; OUT="${2:-$HOME/ferrite-keys}"; REPO=felixarvid2/Ferrite
case "$WHAT" in android|apt|both) ;; *) sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//'; exit 2;; esac
umask 077; mkdir -p "$OUT"

have_gh() { command -v gh >/dev/null && gh auth status >/dev/null 2>&1; }
secret() { # <name> <value>
  if have_gh; then
    printf '%s' "$2" | gh secret set "$1" --repo "$REPO" --body -
    echo "  stored secret $1"
  else
    printf '%s\n' "$2" > "$OUT/secret-$1.txt"
    echo "  gh is not available: paste $OUT/secret-$1.txt as secret $1 (Settings > Secrets and variables > Actions)"
  fi
}

if [ "$WHAT" = android ] || [ "$WHAT" = both ]; then
  command -v keytool >/dev/null || { echo "keytool missing: sudo apt install openjdk-17-jre-headless" >&2; exit 1; }
  ks="$OUT/ferrite-release.jks"
  [ -e "$ks" ] && { echo "$ks exists; not overwriting it" >&2; exit 1; }
  pass="$(openssl rand -base64 24 | tr -d '/+=' | cut -c1-24)"
  keytool -genkeypair -keystore "$ks" -storetype PKCS12 -alias ferrite -keyalg RSA -keysize 4096 \
    -validity 10000 -storepass "$pass" -keypass "$pass" -dname "CN=Ferrite, O=Ferrite" >/dev/null
  printf 'keystore: %s\nalias: ferrite\npassword (store and key): %s\n' "$ks" "$pass" > "$OUT/android-key.txt"
  echo "Android key: $ks (password in $OUT/android-key.txt)"
  keytool -list -v -keystore "$ks" -storepass "$pass" | grep -E "SHA256:" | head -1
  secret ANDROID_KEYSTORE_BASE64 "$(base64 -w0 "$ks")"
  secret ANDROID_KEYSTORE_PASSWORD "$pass"
  secret ANDROID_KEY_ALIAS ferrite
  secret ANDROID_KEY_PASSWORD "$pass"
fi

if [ "$WHAT" = apt ] || [ "$WHAT" = both ]; then
  command -v gpg >/dev/null || { echo "gpg missing: sudo apt install gnupg" >&2; exit 1; }
  [ -e "$OUT/apt-signing-key.asc" ] && { echo "$OUT/apt-signing-key.asc exists; not overwriting it" >&2; exit 1; }
  home="$(mktemp -d /tmp/ferrite-gpg.XXXXXX)"; trap 'gpgconf --homedir "$home" --kill all 2>/dev/null; rm -rf "$home"' EXIT
  # No passphrase: CI signs unattended. The secret store protects it instead.
  gpg --homedir "$home" --batch --quiet --passphrase '' \
    --quick-gen-key "Ferrite apt repository <ferrite-apt@users.noreply.github.com>" ed25519 sign never
  gpg --homedir "$home" --batch --armor --export-secret-keys > "$OUT/apt-signing-key.asc"
  gpg --homedir "$home" --batch --armor --export > "$OUT/apt-signing-key.pub.asc"
  echo "apt key: $OUT/apt-signing-key.asc (public: apt-signing-key.pub.asc)"
  echo "fingerprint: $(gpg --homedir "$home" --batch --with-colons --fingerprint | awk -F: '/^fpr/ {print $10; exit}')"
  secret APT_SIGNING_KEY "$(cat "$OUT/apt-signing-key.asc")"
fi
echo "Done. Back up $OUT and keep it private."
