# Makes Kimbo Next's dark app icon from the light one. Run through
# make-app-icon.sh, which extracts the light artwork from
# packaging/KimboNext.icns and renders the Dock pictures with Icon
# Composer's ictool. The output is committed: bundling and building never
# run this.
#
# The dark icon keeps the window, the face and the NEXT band (when the
# artwork has one: today's Kimbo icon, used by the crossover build, has
# none) pixel for pixel
# and swaps the light tile (#ededea) for a charcoal one with a subtle top to
# bottom gradient (#2a2a2d to #1c1c1e). Two touches keep it readable on the
# dark tile: a soft light ring just outside the window's black outline, and
# a light rim on the band's top edge where the tile meets it.
#
# Usage: python3 make_app_icon.py <light 1024 png> <dark 1024 png out>
#        python3 make_app_icon.py --dock <ictool render> <dock png out>
#        python3 make_app_icon.py --iconset <1024 png> <iconset dir out>
#        python3 make_app_icon.py --preview <light> <dark> <dock light>
#                                 <dock dark> <png out>
# Needs Pillow.

import sys
from collections import deque

from PIL import Image, ImageChops, ImageDraw, ImageFilter

TILE = (237, 237, 234)
OUTLINE = (9, 9, 9)
BAND = (30, 30, 46)
DARK_TOP = (0x2A, 0x2A, 0x2D)
DARK_BOTTOM = (0x1C, 0x1C, 0x1E)
WINDOW_RING = (0x6E, 0x6E, 0x76)
BAND_RIM = (0x5A, 0x5A, 0x6E)


def near(p, c, tol):
    return all(abs(p[i] - c[i]) <= tol for i in range(3))


def coverage(p):
    """How much of the outline's ink a tile-edge pixel holds (0 to 1)."""
    lum_tile = sum(TILE) / 3
    lum_ink = sum(OUTLINE) / 3
    lum = (p[0] + p[1] + p[2]) / 3
    return max(0.0, min(1.0, (lum_tile - lum) / (lum_tile - lum_ink)))


def make_dark(light_path, out_path):
    im = Image.open(light_path).convert("RGBA")
    w, h = im.size
    if (w, h) != (1024, 1024):
        sys.exit(f"make_app_icon: want a 1024 x 1024 picture, got {w} x {h}")
    px = im.load()
    # Kimbo Next's artwork has the NEXT band at the bottom; today's Kimbo
    # artwork (the crossover build's) has none, so the tile runs to the
    # bottom edge.
    band_top = next((y for y in range(h) if near(px[10, y], BAND, 6)), h)
    # The tile: flood fill from the corners above the band through tile
    # pixels and the neutral grey antialiasing at the outline's edge. It
    # never enters the window body (bluish grey) or the band.
    tile = bytearray(w * h)
    queue = deque()
    for x, y in ((0, 0), (w - 1, 0), (0, band_top - 1), (w - 1, band_top - 1)):
        tile[y * w + x] = 1
        queue.append((x, y))
    while queue:
        x, y = queue.popleft()
        here_is_tile = near(px[x, y], TILE, 12)
        for nx, ny in ((x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)):
            if not (0 <= nx < w and 0 <= ny < band_top) or tile[ny * w + nx]:
                continue
            p = px[nx, ny]
            neutral = max(p[:3]) - min(p[:3]) <= 8
            if near(p, TILE, 12) or (here_is_tile and neutral):
                tile[ny * w + nx] = 1
                queue.append((nx, ny))
    # The artwork without its tile: tile pixels become outline ink with
    # their coverage as alpha, everything else is kept as it is.
    art = im.copy()
    ap = art.load()
    matte = Image.new("L", (w, h), 255)
    mp = matte.load()
    for y in range(band_top):
        for x in range(w):
            if tile[y * w + x]:
                a = int(round(coverage(px[x, y]) * 255))
                mp[x, y] = a
                ap[x, y] = OUTLINE + (a,) if a < 255 else px[x, y]
    # The charcoal tile.
    dark = Image.new("RGBA", (w, h))
    draw = ImageDraw.Draw(dark)
    for y in range(h):
        t = y / (h - 1)
        c = tuple(round(DARK_TOP[i] + (DARK_BOTTOM[i] - DARK_TOP[i]) * t) for i in range(3))
        draw.line([(0, y), (w - 1, y)], fill=c + (255,))
    # A soft light ring around the window outline.
    window = Image.new("L", (w, h), 0)
    window.paste(matte.point(lambda v: 255 if v > 128 else 0).crop((0, 0, w, band_top)), (0, 0))
    ring = ImageChops.subtract(window.filter(ImageFilter.MaxFilter(7)), window)
    ring = ring.filter(ImageFilter.GaussianBlur(1.2)).point(lambda v: int(v * 0.85))
    ring_layer = Image.new("RGBA", (w, h), WINDOW_RING + (0,))
    ring_layer.putalpha(ring)
    dark = Image.alpha_composite(dark, ring_layer)
    dark = Image.alpha_composite(dark, art)
    # A light rim on the band's top edge, where the tile is above it.
    rim = Image.new("L", (w, h), 0)
    rp = rim.load()
    for x in range(w if band_top < h else 0):
        if tile[(band_top - 1) * w + x]:
            rp[x, band_top] = 255
            rp[x, band_top + 1] = 255
            rp[x, band_top + 2] = 120
    rim_layer = Image.new("RGBA", (w, h), BAND_RIM + (0,))
    rim_layer.putalpha(rim)
    dark = Image.alpha_composite(dark, rim_layer)
    dark.save(out_path, optimize=True)


def make_dock(render_path, out_path):
    """An ictool render (the shaped icon filling its canvas) on macOS's
    1024 grid: an 824 body with 100 px margins and a soft shadow, as the
    Dock draws an app icon. NSApplication.applicationIconImage is drawn
    as given, so the picture carries the shape and the margins itself."""
    body = Image.open(render_path).convert("RGBA").resize((824, 824), Image.LANCZOS)
    canvas = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
    shadow = Image.new("RGBA", (1024, 1024), (0, 0, 0, 0))
    alpha = body.getchannel("A").point(lambda v: int(v * 0.30))
    shadow.paste((0, 0, 0, 255), (100, 108), alpha)
    shadow = shadow.filter(ImageFilter.GaussianBlur(12))
    canvas = Image.alpha_composite(canvas, shadow)
    canvas.alpha_composite(body, (100, 100))
    canvas.save(out_path, optimize=True)


SIZES = [16, 32, 128, 256, 512]


def make_iconset(src_path, out_dir):
    import os

    os.makedirs(out_dir, exist_ok=True)
    src = Image.open(src_path).convert("RGBA")
    for s in SIZES:
        for scale, suffix in ((1, ""), (2, "@2x")):
            px = s * scale
            img = src if px == src.width else src.resize((px, px), Image.LANCZOS)
            img.save(f"{out_dir}/icon_{s}x{s}{suffix}.png", optimize=True)


def make_preview(light, dark, dock_light, dock_dark, out_path):
    tiles = [Image.open(p).convert("RGBA").resize((480, 480), Image.LANCZOS)
             for p in (light, dark, dock_light, dock_dark)]
    sheet = Image.new("RGBA", (40 + 2 * 520, 40 + 2 * 520), (128, 128, 132, 255))
    # Bottom row on the desktop greys macOS shows behind the Dock.
    ImageDraw.Draw(sheet).rectangle([0, 540, sheet.width, sheet.height], fill=(236, 236, 236, 255))
    ImageDraw.Draw(sheet).rectangle([540, 540, sheet.width, sheet.height], fill=(30, 30, 30, 255))
    for i, t in enumerate(tiles):
        sheet.alpha_composite(t, (40 + (i % 2) * 520, 40 + (i // 2) * 520))
    sheet.save(out_path)


if __name__ == "__main__":
    args = sys.argv[1:]
    if args[:1] == ["--dock"] and len(args) == 3:
        make_dock(args[1], args[2])
    elif args[:1] == ["--iconset"] and len(args) == 3:
        make_iconset(args[1], args[2])
    elif args[:1] == ["--preview"] and len(args) == 6:
        make_preview(*args[1:])
    elif len(args) == 2:
        make_dark(args[0], args[1])
    else:
        sys.exit(__doc__ or "see the comment at the top of make_app_icon.py")
