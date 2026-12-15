#!/usr/bin/env bash
# Regenerate every app-icon asset from src-ui/public/kimbo_normal.png.
#
# With --next it instead reads the existing master appicon/kimbo.png, adds a
# "NEXT" band along the bottom, and writes only kimbo-next/packaging/KimboNext.icns
# (a placeholder icon for Kimbo Next). Nothing else is touched.
#
# Outputs:
#   appicon/kimbo.png                         1024x1024 master (neutral bg)
#   src-tauri/icons/32x32.png
#   src-tauri/icons/128x128.png
#   src-tauri/icons/128x128@2x.png            (256x256)
#   src-tauri/icons/icon.icns
#   src-tauri/icons/icon.ico
#   AppIcon.icns                              copy of icon.icns (used by scripts/build-dmg.sh)

set -euo pipefail

cd "$(dirname "$0")/.."

NEXT=0
case "${1:-}" in
  "") ;;
  --next) NEXT=1 ;;
  *) echo "usage: $0 [--next]" >&2; exit 2 ;;
esac

SOURCE="src-ui/public/kimbo_normal.png"
BG_COLOR="#EDEDEA"
CANVAS=1024
INSET_RATIO=0.80  # kimbo occupies 80% of the canvas's shorter edge

if [[ "$NEXT" == 0 && ! -f "$SOURCE" ]]; then
  echo "missing source: $SOURCE" >&2
  exit 1
fi

if ! command -v magick >/dev/null 2>&1; then
  echo "ImageMagick (magick) not found; install with: brew install imagemagick" >&2
  exit 1
fi

if ! command -v iconutil >/dev/null 2>&1; then
  echo "iconutil not found (macOS-only tool)" >&2
  exit 1
fi

TMP=$(mktemp -d -t kimbo-icons)
trap 'rm -rf "$TMP"' EXIT

# Builds the ten-size iconset from a master PNG and packs it into an .icns.
build_icns() {
  local master="$1" out="$2" iconset="$TMP/icon.iconset" spec size name
  rm -rf "$iconset"
  mkdir -p "$iconset"
  for spec in \
    "16    icon_16x16.png" \
    "32    icon_16x16@2x.png" \
    "32    icon_32x32.png" \
    "64    icon_32x32@2x.png" \
    "128   icon_128x128.png" \
    "256   icon_128x128@2x.png" \
    "256   icon_256x256.png" \
    "512   icon_256x256@2x.png" \
    "512   icon_512x512.png" \
    "1024  icon_512x512@2x.png"; do
    read -r size name <<<"$spec"
    magick "$master" -resize "${size}x${size}" "$iconset/$name"
  done
  iconutil -c icns -o "$out" "$iconset"
}

if [[ "$NEXT" == 1 ]]; then
  MASTER="appicon/kimbo.png"
  if [[ ! -f "$MASTER" ]]; then
    echo "missing master: $MASTER (run without --next first)" >&2
    exit 1
  fi
  BAND_H=$(awk -v c="$CANVAS" 'BEGIN { printf "%d", c*0.22 }')
  BAND_Y=$((CANVAS - BAND_H))
  # A bold sans that ships with macOS; ImageMagick's default if it is gone.
  FONT_ARGS=()
  BOLD_FONT="/System/Library/Fonts/Supplemental/Arial Bold.ttf"
  [[ -f "$BOLD_FONT" ]] && FONT_ARGS=(-font "$BOLD_FONT")
  echo "Drawing the NEXT band..."
  magick "$MASTER" \
    -fill "#1E1E2E" -draw "rectangle 0,${BAND_Y} $((CANVAS - 1)),$((CANVAS - 1))" \
    -gravity south -fill white ${FONT_ARGS[@]+"${FONT_ARGS[@]}"} -pointsize 170 \
    -annotate +0+$(((BAND_H - 170) / 2 + 10)) "NEXT" \
    -alpha on -define png:color-type=6 \
    PNG32:"$TMP/next.png"
  mkdir -p kimbo-next/packaging
  build_icns "$TMP/next.png" kimbo-next/packaging/KimboNext.icns
  echo "Done: kimbo-next/packaging/KimboNext.icns"
  exit 0
fi

INNER=$(awk -v c="$CANVAS" -v r="$INSET_RATIO" 'BEGIN { printf "%d", c*r }')
MASTER="appicon/kimbo.png"

mkdir -p appicon src-tauri/icons

echo "Compositing ${CANVAS}x${CANVAS} master onto ${BG_COLOR}..."
# Keep the alpha channel (all-opaque) so Tauri's icon macros accept it as RGBA.
magick "$SOURCE" \
  -resize "${INNER}x${INNER}" \
  -background "$BG_COLOR" \
  -gravity center \
  -extent "${CANVAS}x${CANVAS}" \
  -alpha on \
  -define png:color-type=6 \
  PNG32:"$MASTER"

echo "Generating Tauri PNGs..."
magick "$MASTER" -resize 32x32   -define png:color-type=6 PNG32:src-tauri/icons/32x32.png
magick "$MASTER" -resize 128x128 -define png:color-type=6 PNG32:src-tauri/icons/128x128.png
magick "$MASTER" -resize 256x256 -define png:color-type=6 PNG32:src-tauri/icons/128x128@2x.png

echo "Building macOS .icns (via iconutil)..."
ICONSET="$TMP/icon.iconset"
mkdir -p "$ICONSET"
for spec in \
  "16    icon_16x16.png" \
  "32    icon_16x16@2x.png" \
  "32    icon_32x32.png" \
  "64    icon_32x32@2x.png" \
  "128   icon_128x128.png" \
  "256   icon_128x128@2x.png" \
  "256   icon_256x256.png" \
  "512   icon_256x256@2x.png" \
  "512   icon_512x512.png" \
  "1024  icon_512x512@2x.png"; do
  read -r size name <<<"$spec"
  magick "$MASTER" -resize "${size}x${size}" "$ICONSET/$name"
done
iconutil -c icns -o src-tauri/icons/icon.icns "$ICONSET"
cp src-tauri/icons/icon.icns AppIcon.icns

echo "Building Windows .ico..."
magick "$MASTER" \
  \( -clone 0 -resize 16x16 \) \
  \( -clone 0 -resize 24x24 \) \
  \( -clone 0 -resize 32x32 \) \
  \( -clone 0 -resize 48x48 \) \
  \( -clone 0 -resize 64x64 \) \
  \( -clone 0 -resize 128x128 \) \
  \( -clone 0 -resize 256x256 \) \
  -delete 0 \
  src-tauri/icons/icon.ico

echo "Done. Icons written:"
ls -lh "$MASTER" src-tauri/icons/*.png src-tauri/icons/icon.icns src-tauri/icons/icon.ico AppIcon.icns
