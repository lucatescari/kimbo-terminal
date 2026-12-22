#!/usr/bin/env bash
# Assembles "Kimbo.app" without launching it.
# Usage: bundle-app.sh <binary> <version> <build_id> <out_dir> <sidecar_dir>
# sidecar_dir: a folder holding kimbo-claude-notify and
# kimbo-claude-statusline, copied into Contents/MacOS/.
# The bundle is "Kimbo" (com.kimbo.terminal): Info.plist, icon and
# launcher come from packaging/, the executable is "kimbo", the version
# may be a pre-release (2.0.0-unstable.1), and the bundle fails if the
# binary, the plist, the launcher or the icon catalog names "Kimbo Next"
# anywhere.
# Prints the path of the bundle. An existing bundle in <out_dir> is replaced.
set -euo pipefail

if [ "$#" -ne 5 ]; then
  echo "usage: $0 <binary> <version> <build_id> <out_dir> <sidecar_dir>" >&2
  exit 2
fi
BINARY=$1
VERSION=$2
BUILD_ID=$3
OUT_DIR=$4
SIDECARS=$5

VERSION_RE='^[0-9]+\.[0-9]+\.[0-9]+(-unstable\.[0-9]+)?$'
if ! [[ "$VERSION" =~ $VERSION_RE ]]; then
  echo "bundle-app: version must look like 1.2.3 or 2.0.0-unstable.1, got: $VERSION" >&2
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
for name in "${SIDECAR_NAMES[@]}"; do
  if [ ! -f "$SIDECARS/$name" ]; then
    echo "bundle-app: no $name in $SIDECARS" >&2
    exit 1
  fi
done

PACKAGING="$(cd "$(dirname "$0")/.." && pwd)/packaging"
BUNDLE_NAME="Kimbo.app"
EXE="kimbo"
ICON_NAME="Kimbo"
ICON_SRC="$PACKAGING"
PLIST_SRC="$PACKAGING/Info.plist"
LAUNCHER_SRC="$PACKAGING/bin/kimbo"
mkdir -p "$OUT_DIR"
APP="$(cd "$OUT_DIR" && pwd)/$BUNDLE_NAME"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/$EXE"
chmod 755 "$APP/Contents/MacOS/$EXE"
for name in "${SIDECAR_NAMES[@]}"; do
  cp "$SIDECARS/$name" "$APP/Contents/MacOS/$name"
  chmod 755 "$APP/Contents/MacOS/$name"
done
cp "$ICON_SRC/$ICON_NAME.icns" "$APP/Contents/Resources/$ICON_NAME.icns"
cp "$PLIST_SRC" "$APP/Contents/Info.plist"
# The app icon. Kimbo.icns (CFBundleIconFile) is the light icon macOS
# before 26 shows. macOS 26 and later read CFBundleIconName from
# Contents/Resources/Assets.car, which actool compiles from the Icon
# Composer document packaging/Kimbo.icon: the light and dark artwork,
# and the tinted looks macOS derives from them, so the Dock and Finder
# follow the Mac's appearance. scripts/make-app-icon.sh regenerates the
# document.
# Needs Xcode 26 or later (xcrun actool): the release machine has it. On a
# machine without Xcode, KIMBO_SKIP_ICON_CATALOG=1 bundles with the
# .icns only (and drops CFBundleIconName); never for a release.
if [ "${KIMBO_SKIP_ICON_CATALOG:-}" = "1" ]; then
  plutil -remove CFBundleIconName "$APP/Contents/Info.plist"
else
  if ! xcrun --find actool >/dev/null 2>&1; then
    rm -rf "$APP"
    echo "bundle-app: actool not found (needs Xcode 26 or later; KIMBO_SKIP_ICON_CATALOG=1 skips the dark icon)" >&2
    exit 1
  fi
  ICON_WORK="$(mktemp -d)"
  # actool also writes a Kimbo.icns of its own: it stays in the work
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

# The licences of everything in the app. They ask to come with it.
LICENCES="$APP/Contents/Resources/Licenses"
REPO="$(cd "$PACKAGING/.." && pwd)"
mkdir -p "$LICENCES"
cp "$REPO/LICENSE" "$LICENCES/Kimbo.txt"
cp "$REPO/THIRD_PARTY_NOTICES.md" "$LICENCES/ThirdParty.md"
cp "$REPO/crates/kimbo-vt/THIRD_PARTY_NOTICES.md" "$LICENCES/TerminalEngine.md"
cp "$REPO/assets/fonts/Geist-OFL.txt" "$REPO/assets/fonts/JetBrainsMonoNerdFont-OFL.txt" "$LICENCES/"
# `cargo run` replaces the program it is about to start each time, so of two
# at once in one build folder one can be killed or find no file. Hence a build
# folder only this script uses, and one bundle at a time in it.
LICENCES_BUILD="$REPO/target/licences"
mkdir -p "$LICENCES_BUILD"
if ! (cd "$REPO" && lockf -k "$LICENCES_BUILD/bundle.lock" \
  cargo run --quiet --package xtask --target-dir "$LICENCES_BUILD" -- \
  licences "$LICENCES/RustCrates.txt") >&2; then
  rm -rf "$APP"
  echo "bundle-app: could not collect the crates' licences" >&2
  exit 1
fi

PLIST="$APP/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$VERSION" "$PLIST"
plutil -replace CFBundleVersion -string "$VERSION" "$PLIST"
plutil -replace KimboBuildId -string "$BUILD_ID" "$PLIST"

# Nothing the user reads may say "Kimbo Next", the old preview's name. The
# binary, the plist and the launcher are scanned for the name as a person
# would read it, the icon catalog for its rendition names.
for f in "$APP/Contents/MacOS/$EXE" "$PLIST" "$APP/Contents/Resources/bin/$EXE"; do
  for needle in "Kimbo Next" "KimboNext"; do
    if LC_ALL=C grep -a -q -F -e "$needle" "$f"; then
      rm -rf "$APP"
      echo "bundle-app: the bundle names \"$needle\" in ${f##*/}" >&2
      exit 1
    fi
  done
done
if [ -f "$APP/Contents/Resources/Assets.car" ] &&
  xcrun --find assetutil >/dev/null 2>&1 &&
  xcrun assetutil --info "$APP/Contents/Resources/Assets.car" 2>/dev/null | grep -q -i 'next'; then
  rm -rf "$APP"
  echo "bundle-app: the icon catalog names Next" >&2
  exit 1
fi

echo "$APP"
