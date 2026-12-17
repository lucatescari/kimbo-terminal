#!/usr/bin/env bash
# Regenerates Kimbo's appearance aware app icon from the light artwork in
# packaging/Kimbo.icns (which stays the icon for macOS before 26):
#
#   packaging/Kimbo.icon/            the Icon Composer document bundle-app.sh
#     icon.json, Assets/light.png,   compiles into Assets.car (light, dark,
#     Assets/dark.png                and the tinted looks macOS derives)
#   assets/app-icon/dock-light.png   what Settings > Appearance > App icon
#   assets/app-icon/dock-dark.png    shows in the Dock (Light or Dark)
#
# The output is committed; building and bundling never run this script.
# Usage: make-app-icon.sh [preview.png] [iconset dir]
#   preview.png: a sheet with both artworks and both Dock pictures.
#   iconset dir: the dark artwork at every size, 16 to 512 at @1x and @2x.
# Needs python3 with Pillow, iconutil and Xcode (Icon Composer's ictool).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DOCK="$ROOT/assets/app-icon"
ICNS="$ROOT/packaging/Kimbo.icns"
ICON="$ROOT/packaging/Kimbo.icon"
DOCK_PREFIX="dock"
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
