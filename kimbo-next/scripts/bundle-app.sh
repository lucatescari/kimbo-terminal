#!/usr/bin/env bash
# Assembles "Kimbo Next.app" (the preview) or "Kimbo.app" (the crossover
# build) without launching it.
# Usage: bundle-app.sh <binary> <version> <build_id> <out_dir> [sidecar_dir]
# sidecar_dir (the crossover build): a folder holding kimbo-claude-notify
# and kimbo-claude-statusline, copied into Contents/MacOS/. Without it
# (the preview) the binary is scanned for the shared paths and a hit
# fails the bundle.
# The crossover build is "Kimbo" (com.kimbo.terminal), replacing today's
# app: Info.plist, icon and launcher come from packaging/kimbo/, the
# executable is "kimbo", the version may be a pre-release
# (2.0.0-unstable.1, as today's unstable builds), and the bundle fails if
# the binary, the plist, the launcher or the icon catalog names
# "Kimbo Next" anywhere.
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

VERSION_RE='^[0-9]+\.[0-9]+\.[0-9]+$'
if [ -n "$SIDECARS" ]; then
  VERSION_RE='^[0-9]+\.[0-9]+\.[0-9]+(-unstable\.[0-9]+)?$'
fi
if ! [[ "$VERSION" =~ $VERSION_RE ]]; then
  echo "bundle-app: version must look like 1.2.3 (or 2.0.0-unstable.1 for the crossover build), got: $VERSION" >&2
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
if [ -n "$SIDECARS" ]; then
  BUNDLE_NAME="Kimbo.app"
  EXE="kimbo"
  ICON_NAME="Kimbo"
  ICON_SRC="$PACKAGING/kimbo"
  PLIST_SRC="$PACKAGING/kimbo/Info.plist"
  LAUNCHER_SRC="$PACKAGING/kimbo/bin/kimbo"
else
  BUNDLE_NAME="Kimbo Next.app"
  EXE="kimbo-next"
  ICON_NAME="KimboNext"
  ICON_SRC="$PACKAGING"
  PLIST_SRC="$PACKAGING/Info.plist"
  LAUNCHER_SRC="$PACKAGING/bin/kimbo-next"
fi
mkdir -p "$OUT_DIR"
APP="$(cd "$OUT_DIR" && pwd)/$BUNDLE_NAME"

# Always rebuild fresh.
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/$EXE"
chmod 755 "$APP/Contents/MacOS/$EXE"
# The preview (no helper folder): the copied binary must not name today's
# shared paths (the notify socket, ~/.kimbo, Claude's settings), which
# only the crossover build may touch. A hit fails the bundle.
if [ -z "$SIDECARS" ]; then
  for needle in notify.sock /.kimbo .claude/settings; do
    if LC_ALL=C grep -a -q -F -e "$needle" "$APP/Contents/MacOS/$EXE"; then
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
cp "$ICON_SRC/$ICON_NAME.icns" "$APP/Contents/Resources/$ICON_NAME.icns"
cp "$PLIST_SRC" "$APP/Contents/Info.plist"
# The app icon. KimboNext.icns (CFBundleIconFile) is the light icon macOS
# before 26 shows. macOS 26 and later read CFBundleIconName from
# Contents/Resources/Assets.car, which actool compiles from the Icon
# Composer document packaging/KimboNext.icon: the light and dark artwork,
# and the tinted looks macOS derives from them, so the Dock and Finder
# follow the Mac's appearance. scripts/make-app-icon.sh regenerates the
# document.
# Needs Xcode 26 or later (xcrun actool): the release machine has it. On a
# machine without Xcode, KIMBO_NEXT_SKIP_ICON_CATALOG=1 bundles with the
# .icns only (and drops CFBundleIconName); never for a release.
if [ "${KIMBO_NEXT_SKIP_ICON_CATALOG:-}" = "1" ]; then
  plutil -remove CFBundleIconName "$APP/Contents/Info.plist"
else
  if ! xcrun --find actool >/dev/null 2>&1; then
    rm -rf "$APP"
    echo "bundle-app: actool not found (needs Xcode 26 or later; KIMBO_NEXT_SKIP_ICON_CATALOG=1 skips the dark icon)" >&2
    exit 1
  fi
  ICON_WORK="$(mktemp -d)"
  # actool also writes a KimboNext.icns of its own: it stays in the work
  # folder, the packaged one is the fallback.
  if ! xcrun actool --compile "$ICON_WORK" --platform macosx \
    --minimum-deployment-target "$(plutil -extract LSMinimumSystemVersion raw "$APP/Contents/Info.plist")" \
    --app-icon "$ICON_NAME" --output-partial-info-plist "$ICON_WORK/partial.plist" \
    --errors --warnings "$ICON_SRC/$ICON_NAME.icon" >"$ICON_WORK/actool.log" 2>&1 ||
    [ ! -f "$ICON_WORK/Assets.car" ]; then
    cat "$ICON_WORK/actool.log" >&2
    rm -rf "$APP" "$ICON_WORK"
    echo "bundle-app: actool could not compile $ICON_SRC/$ICON_NAME.icon" >&2
    exit 1
  fi
  cp "$ICON_WORK/Assets.car" "$APP/Contents/Resources/Assets.car"
  rm -rf "$ICON_WORK"
fi
# The command line tool's launcher (Settings > Advanced links it).
mkdir -p "$APP/Contents/Resources/bin"
cp "$LAUNCHER_SRC" "$APP/Contents/Resources/bin/$EXE"
chmod 755 "$APP/Contents/Resources/bin/$EXE"

PLIST="$APP/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$PLIST"
plutil -replace CFBundleVersion -string "$VERSION" "$PLIST"
plutil -replace KimboBuildId -string "$BUILD_ID" "$PLIST"

# The crossover build is "Kimbo": nothing the user reads may say "Kimbo
# Next" (the owner's rule). The binary, the plist and the launcher are
# scanned for the name as a person would read it, the icon catalog for its
# rendition names. ("Kimbo-Next_<v>_aarch64.dmg", the preview's asset
# name the updater's next.json check knows, is not text anyone reads.)
if [ -n "$SIDECARS" ]; then
  for f in "$APP/Contents/MacOS/$EXE" "$PLIST" "$APP/Contents/Resources/bin/$EXE"; do
    for needle in "Kimbo Next" "KimboNext"; do
      if LC_ALL=C grep -a -q -F -e "$needle" "$f"; then
        rm -rf "$APP"
        echo "bundle-app: the crossover bundle names \"$needle\" in ${f##*/}" >&2
        exit 1
      fi
    done
  done
  if [ -f "$APP/Contents/Resources/Assets.car" ] &&
    xcrun --find assetutil >/dev/null 2>&1 &&
    xcrun assetutil --info "$APP/Contents/Resources/Assets.car" 2>/dev/null | grep -q -i 'next'; then
    rm -rf "$APP"
    echo "bundle-app: the crossover icon catalog names Next" >&2
    exit 1
  fi
fi

echo "$APP"
