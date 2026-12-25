#!/usr/bin/env bash
# The emulator tests, with a sync test peer on this computer (SyncSmokeTest).
# Build it first: cargo build --release --example sync_peer (in android/rust).
set -euo pipefail
cd "$(dirname "$0")/.."

work="$(mktemp -d)"
# It ends by itself after 40 minutes, the lifetime of its pairing code.
timeout 2460 rust/target/release/examples/sync_peer "$work/peer" "$work/code" 2400 >"$work/peer.log" 2>&1 &
peer=$!
finish() {
  kill "$peer" 2>/dev/null || true
  echo "--- sync test peer ---"
  tail -n 100 "$work/peer.log"
  rm -rf "$work"
}
trap finish EXIT

for _ in $(seq 100); do
  [ -s "$work/code" ] && break
  sleep 0.2
done
[ -s "$work/code" ] || { echo "the sync test peer gave no code" >&2; exit 1; }

./gradlew --no-daemon connectedDebugAndroidTest \
  "-Pandroid.testInstrumentationRunnerArguments.syncCode=$(base64 -w0 "$work/code")"

# A skipped test passes: make sure the phone did pair.
grep -q "^page sent" "$work/peer.log" || { echo "the sync test did not pair with the peer" >&2; exit 1; }
