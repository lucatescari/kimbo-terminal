#!/usr/bin/env bash
# Assembles "Kimbo Next.app" without launching it.
# Usage: bundle-app.sh <binary> <version> <build_id> <out_dir> [sidecar_dir]
# sidecar_dir (the crossover build): a folder holding kimbo-claude-notify
# and kimbo-claude-statusline, copied into Contents/MacOS/. Without it
# (the preview) the binary is scanned for the shared paths and a hit
# fails the bundle.
# Prints the path of the bundle. An existing bundle in <out_dir> is replaced.
set -euo pipefail

if [ "$#" -ne 4 ] && [ "$#" -ne 5 ]; then
  echo "usage: $0 <binary> <version> <build_id> <out_dir> [sidecar_dir]" >&2
  exit 2
fi
BINARY=$1
VERSION=$2
BUILD_ID=$3
OUT_DIR=$4
SIDECARS=${5:-}

if ! [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "bundle-app: version must look like 1.2.3, got: $VERSION" >&2
  exit 1
fi
if [ -z "$BUILD_ID" ]; then
  echo "bundle-app: build id is empty" >&2
  exit 1
fi
if [ ! -f "$BINARY" ]; then
  echo "bundle-app: no such binary: $BINARY" >&2
  exit 1
fi
SIDECAR_NAMES=(kimbo-claude-notify kimbo-claude-statusline)
if [ -n "$SIDECARS" ]; then
  for name in "${SIDECAR_NAMES[@]}"; do
    if [ ! -f "$SIDECARS/$name" ]; then
      echo "bundle-app: no $name in $SIDECARS" >&2
      exit 1
    fi
  done
fi

PACKAGING="$(cd "$(dirname "$0")/.." && pwd)/packaging"
mkdir -p "$OUT_DIR"
APP="$(cd "$OUT_DIR" && pwd)/Kimbo Next.app"

# Always rebuild fresh.
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/kimbo-next"
chmod 755 "$APP/Contents/MacOS/kimbo-next"
# The preview (no helper folder): the copied binary must not name today's
# shared paths (the notify socket, ~/.kimbo, Claude's settings), which
# only the crossover build may touch. A hit fails the bundle.
if [ -z "$SIDECARS" ]; then
  for needle in notify.sock /.kimbo .claude/settings; do
    if LC_ALL=C grep -a -q -F -e "$needle" "$APP/Contents/MacOS/kimbo-next"; then
      rm -rf "$APP"
      echo "bundle-app: the preview binary names the shared path $needle (a crossover build?)" >&2
      exit 1
    fi
  done
fi
if [ -n "$SIDECARS" ]; then
  for name in "${SIDECAR_NAMES[@]}"; do
    cp "$SIDECARS/$name" "$APP/Contents/MacOS/$name"
    chmod 755 "$APP/Contents/MacOS/$name"
  done
fi
cp "$PACKAGING/KimboNext.icns" "$APP/Contents/Resources/KimboNext.icns"
cp "$PACKAGING/Info.plist" "$APP/Contents/Info.plist"
# The command line tool's launcher (Settings > Advanced links it).
mkdir -p "$APP/Contents/Resources/bin"
cp "$PACKAGING/bin/kimbo-next" "$APP/Contents/Resources/bin/kimbo-next"
chmod 755 "$APP/Contents/Resources/bin/kimbo-next"

PLIST="$APP/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$PLIST"
plutil -replace CFBundleVersion -string "$VERSION" "$PLIST"
plutil -replace KimboBuildId -string "$BUILD_ID" "$PLIST"

echo "$APP"
