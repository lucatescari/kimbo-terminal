#!/usr/bin/env bash
# Assembles "Kimbo Next.app" without launching it.
# Usage: bundle-app.sh <binary> <version> <build_id> <out_dir>
# Prints the path of the bundle. An existing bundle in <out_dir> is replaced.
set -euo pipefail

if [ "$#" -ne 4 ]; then
  echo "usage: $0 <binary> <version> <build_id> <out_dir>" >&2
  exit 2
fi
BINARY=$1
VERSION=$2
BUILD_ID=$3
OUT_DIR=$4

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

PACKAGING="$(cd "$(dirname "$0")/.." && pwd)/packaging"
mkdir -p "$OUT_DIR"
APP="$(cd "$OUT_DIR" && pwd)/Kimbo Next.app"

# Always rebuild fresh.
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/kimbo-next"
chmod 755 "$APP/Contents/MacOS/kimbo-next"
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
