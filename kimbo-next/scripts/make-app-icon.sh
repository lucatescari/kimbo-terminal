#!/usr/bin/env bash
# Regenerates Kimbo Next's appearance aware app icon from the light artwork
# in packaging/KimboNext.icns (which stays the icon for macOS before 26):
#
#   packaging/KimboNext.icon/        the Icon Composer document bundle-app.sh
#     icon.json, Assets/light.png,   compiles into Assets.car (light, dark,
#     Assets/dark.png                and the tinted looks macOS derives)
#   assets/app-icon/dock-light.png   what Settings > Appearance > App icon
#   assets/app-icon/dock-dark.png    shows in the Dock (Light or Dark)
#
# With --kimbo first, the same for the crossover build ("Kimbo", which
# replaces today's app and never shows the NEXT band), from today's icon
# ../src-tauri/icons/icon.icns:
#
#   packaging/kimbo/Kimbo.icns       copy of today's icon (macOS before 26)
#   packaging/kimbo/Kimbo.icon/      the Icon Composer document
#   assets/app-icon/kimbo-dock-light.png, kimbo-dock-dark.png
#
# The output is committed; building and bundling never run this script.
# Usage: make-app-icon.sh [--kimbo] [preview.png] [iconset dir]
#   preview.png: a sheet with both artworks and both Dock pictures.
#   iconset dir: the dark artwork at every size, 16 to 512 at @1x and @2x.
# Needs python3 with Pillow, iconutil and Xcode (Icon Composer's ictool).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DOCK="$ROOT/assets/app-icon"
if [ "${1:-}" = "--kimbo" ]; then
  shift
  mkdir -p "$ROOT/packaging/kimbo"
  cp "$ROOT/../src-tauri/icons/icon.icns" "$ROOT/packaging/kimbo/Kimbo.icns"
  ICNS="$ROOT/packaging/kimbo/Kimbo.icns"
  ICON="$ROOT/packaging/kimbo/Kimbo.icon"
  DOCK_PREFIX="kimbo-dock"
  # The same document settings as Kimbo Next's (light and dark artwork).
  mkdir -p "$ICON"
  cp "$ROOT/packaging/KimboNext.icon/icon.json" "$ICON/icon.json"
else
  ICNS="$ROOT/packaging/KimboNext.icns"
  ICON="$ROOT/packaging/KimboNext.icon"
  DOCK_PREFIX="dock"
fi
ICTOOL="$(xcode-select -p)/../Applications/Icon Composer.app/Contents/Executables/ictool"
PREVIEW=${1:-}
ICONSET=${2:-}

if [ ! -x "$ICTOOL" ]; then
  echo "make-app-icon: no ictool at $ICTOOL (needs Xcode 26 or later)" >&2
  exit 1
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

iconutil -c iconset -o "$WORK/light.iconset" "$ICNS"
mkdir -p "$ICON/Assets" "$DOCK"
cp "$WORK/light.iconset/icon_512x512@2x.png" "$ICON/Assets/light.png"
python3 "$ROOT/scripts/make_app_icon.py" "$ICON/Assets/light.png" "$ICON/Assets/dark.png"

for look in light dark; do
  rendition=Default
  [ "$look" = dark ] && rendition=Dark
  "$ICTOOL" "$ICON" --export-image --output-file "$WORK/$look.png" \
    --platform macOS --rendition "$rendition" --width 1024 --height 1024 --scale 1 >/dev/null
  python3 "$ROOT/scripts/make_app_icon.py" --dock "$WORK/$look.png" "$DOCK/$DOCK_PREFIX-$look.png"
done

if [ -n "$PREVIEW" ]; then
  python3 "$ROOT/scripts/make_app_icon.py" --preview "$ICON/Assets/light.png" \
    "$ICON/Assets/dark.png" "$DOCK/$DOCK_PREFIX-light.png" "$DOCK/$DOCK_PREFIX-dark.png" "$PREVIEW"
fi
if [ -n "$ICONSET" ]; then
  python3 "$ROOT/scripts/make_app_icon.py" --iconset "$ICON/Assets/dark.png" "$ICONSET"
fi
