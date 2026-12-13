#!/usr/bin/env bash
# Fetch the pinned Ghostty source (tag vt-1.0.2) into kimbo-next/.ghostty-src/.
# Idempotent: does nothing when the pinned commit is already in place.
# Ghostty is the behavioural reference for kimbo-vt; its tests are indexed by
# scripts/port-index.sh. Nothing here builds Ghostty or needs Zig.
set -euo pipefail

COMMIT=573c4a21e02311ae87844af26b6a7a179f82858e
# sha256 of the DECOMPRESSED tar of the GitHub archive for $COMMIT. The gzip
# layer is not stable across GitHub's servers, the tar contents are.
TAR_SHA256=1af6b714e7359d8d80d0039b24ea509964853e69333f24b331349a7d0da7d8e7
URL="https://github.com/ghostty-org/ghostty/archive/${COMMIT}.tar.gz"

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="$ROOT/.ghostty-src"

if [ -f "$DEST/.commit" ] && [ "$(cat "$DEST/.commit")" = "$COMMIT" ] && [ -d "$DEST/src/terminal" ]; then
  echo "Ghostty $COMMIT already present in $DEST"
  exit 0
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "Downloading Ghostty $COMMIT"
curl -fsSL -A "curl" -o "$WORK/ghostty.tar.gz" "$URL"

# The pax header of a GitHub archive records the commit it was cut from.
gzip -dc "$WORK/ghostty.tar.gz" > "$WORK/ghostty.tar"
GOT_COMMIT="$(git get-tar-commit-id < "$WORK/ghostty.tar")"
if [ "$GOT_COMMIT" != "$COMMIT" ]; then
  echo "error: archive commit is $GOT_COMMIT, expected $COMMIT" >&2
  exit 1
fi
GOT_SHA="$(shasum -a 256 < "$WORK/ghostty.tar" | cut -d' ' -f1)"
if [ "$GOT_SHA" != "$TAR_SHA256" ]; then
  echo "error: tar sha256 is $GOT_SHA, expected $TAR_SHA256" >&2
  exit 1
fi

mkdir "$WORK/extract"
tar -xf "$WORK/ghostty.tar" -C "$WORK/extract" --strip-components=1
echo "$COMMIT" > "$WORK/extract/.commit"

rm -rf "$DEST"
mv "$WORK/extract" "$DEST"
echo "Ghostty $COMMIT ready in $DEST"
