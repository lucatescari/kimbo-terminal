# Generates crates/kimbo-vt/src/unicode/tables.rs from the Unicode data files
# that Ghostty vt-1.0.2 builds its width and grapheme tables from (the UCD
# copy inside uucode, see gen-unicode.sh). Run through gen-unicode.sh.
#
# The derivation follows Ghostty (MIT) and uucode (MIT) exactly:
#   uucode src/components.zig: UnicodeData (general category), EastAsianWidth
#     (@missing Wide ranges), GraphemeBreak, EmojiData, EmojiVs,
#     DerivedCoreProperties (Default_Ignorable_Code_Point, InCB),
#     GraphemeBreakDerived, GraphemeBreakNoControlComponent, Wcwidth.
#   Ghostty src/build/uucode_config.zig: WidthComponent (the `width` field).
#   Ghostty src/unicode/props_uucode.zig: `width_zero_in_grapheme` and the
#     Properties a codepoint gets.
#
# Usage: python3 -I gen_unicode.py <ucd dir> <uucode version> > tables.rs

import re
import sys

UCD = sys.argv[1]
SOURCE = sys.argv[2]
N = 0x110000


def lines(path):
    with open(f"{UCD}/{path}", encoding="utf-8") as f:
        for raw in f:
            yield raw.rstrip("\n")


def data_lines(path):
    """Lines with the comment removed, as uucode's `trim`."""
    for line in lines(path):
        line = line.split("#", 1)[0].strip(" \t\r")
        if line:
            yield line


def parse_range(s):
    s = s.strip(" \t\r")
    if ".." in s:
        a, b = s.split("..")
        return range(int(a, 16), int(b, 16) + 1)
    cp = int(s, 16)
    return range(cp, cp + 1)


def header_version(path):
    """The version a data file states in its header, e.g. `18.0.0`."""
    for line in lines(path):
        if not line.startswith("#"):
            break
        m = re.search(r"(\d+\.\d+\.\d+)", line)
        if m:
            return m.group(1)
    raise SystemExit(f"no version in {path}")


# General category, from UnicodeData.txt (ranges given as First/Last pairs;
# unlisted code points are Cn).
gc = ["Cn"] * N
range_start = None
for line in data_lines("UnicodeData.txt"):
    parts = line.split(";")
    cp = int(parts[0], 16)
    if range_start is not None:
        assert parts[1].endswith("Last>")
        for c in range(range_start[0], cp + 1):
            gc[c] = range_start[1]
        range_start = None
        continue
    if parts[1].endswith("First>"):
        range_start = (cp, parts[2])
        continue
    gc[cp] = parts[2]

# East Asian Width, with the @missing Wide defaults.
eaw = ["N"] * N
for raw in lines("extracted/DerivedEastAsianWidth.txt"):
    t = raw.strip(" \t\r")
    if t.startswith("# @missing:"):
        cps, value = [p.strip(" \t\r") for p in t[len("# @missing:"):].split(";")[:2]]
        if value == "Neutral":
            continue
        assert value == "Wide", value
        for c in parse_range(cps):
            eaw[c] = "W"
        continue
    t = t.split("#", 1)[0].strip(" \t\r")
    if not t:
        continue
    cps, value = [p.strip(" \t\r") for p in t.split(";")[:2]]
    assert value in ("F", "H", "W", "Na", "A", "N"), value
    for c in parse_range(cps):
        eaw[c] = value

# Grapheme_Cluster_Break.
ogb = ["other"] * N
GB_NAMES = {
    "Prepend": "prepend", "CR": "cr", "LF": "lf", "Control": "control",
    "Extend": "extend", "Regional_Indicator": "regional_indicator",
    "SpacingMark": "spacing_mark", "L": "l", "V": "v", "T": "t", "LV": "lv",
    "LVT": "lvt", "ZWJ": "zwj",
}
for line in data_lines("auxiliary/GraphemeBreakProperty.txt"):
    cps, value = [p.strip(" \t\r") for p in line.split(";")[:2]]
    for c in parse_range(cps):
        ogb[c] = GB_NAMES.get(value, "other")

# Emoji properties.
emoji_modifier = [False] * N
emoji_modifier_base = [False] * N
emoji_component = [False] * N
extended_pictographic = [False] * N
EMOJI = {
    "Emoji_Modifier": emoji_modifier,
    "Emoji_Modifier_Base": emoji_modifier_base,
    "Emoji_Component": emoji_component,
    "Extended_Pictographic": extended_pictographic,
}
for line in data_lines("emoji/emoji-data.txt"):
    cps, value = [p.strip(" \t\r") for p in line.split(";")[:2]]
    assert value in ("Emoji", "Emoji_Presentation") or value in EMOJI, value
    if value in EMOJI:
        for c in parse_range(cps):
            EMOJI[value][c] = True

# Bases of the text-style (VS15) variation sequences; the emoji-style ones
# are the same set.
emoji_vs_base = [False] * N
for line in data_lines("emoji/emoji-variation-sequences.txt"):
    parts = line.split(";")[0].split()
    cp, vs = int(parts[0], 16), int(parts[1], 16)
    if vs == 0xFE0E:
        emoji_vs_base[cp] = True
    else:
        assert vs == 0xFE0F and emoji_vs_base[cp]

# Default_Ignorable_Code_Point and Indic_Conjunct_Break.
default_ignorable = [False] * N
incb = ["none"] * N
for line in data_lines("DerivedCoreProperties.txt"):
    parts = [p.strip(" \t\r") for p in line.split(";")]
    prop = parts[1]
    if prop == "Default_Ignorable_Code_Point":
        for c in parse_range(parts[0]):
            default_ignorable[c] = True
    elif prop == "InCB":
        value = {"Linker": "linker", "Consonant": "consonant", "Extend": "extend"}[parts[2]]
        for c in parse_range(parts[0]):
            incb[c] = value

ZWJ, ZWNJ = 0x200D, 0x200C

# uucode's derived grapheme break (GraphemeBreakDerived).
gb = [None] * N
for c in range(N):
    o = ogb[c]
    if emoji_modifier[c]:
        assert o == "extend" and not extended_pictographic[c] and emoji_component[c]
        gb[c] = "emoji_modifier"
    elif emoji_modifier_base[c]:
        assert o == "other" and extended_pictographic[c]
        gb[c] = "emoji_modifier_base"
    elif extended_pictographic[c]:
        assert o == "other"
        gb[c] = "extended_pictographic"
    elif incb[c] == "none":
        if o == "extend":
            assert c == ZWNJ, hex(c)
            gb[c] = "zwnj"
        else:
            gb[c] = o
    elif incb[c] == "extend":
        if c == ZWJ:
            assert o == "zwj"
            gb[c] = "zwj"
        else:
            assert o == "extend"
            gb[c] = "indic_conjunct_break_extend"
    elif incb[c] == "linker":
        gb[c] = {"extend": "indic_conjunct_break_linker_extend",
                 "other": "indic_conjunct_break_linker_other"}[o]
    else:
        assert incb[c] == "consonant" and o == "other"
        gb[c] = "indic_conjunct_break_consonant"

# GraphemeBreakNoControl, in uucode's enum order.
GB_NO_CONTROL = [
    "other", "prepend", "regional_indicator", "spacing_mark", "l", "v", "t",
    "lv", "lvt", "zwj", "zwnj", "extended_pictographic", "emoji_modifier_base",
    "emoji_modifier", "indic_conjunct_break_extend",
    "indic_conjunct_break_linker_extend", "indic_conjunct_break_linker_other",
    "indic_conjunct_break_consonant",
]
GB_INDEX = {name: i for i, name in enumerate(GB_NO_CONTROL)}


def gb_no_control(c):
    g = gb[c]
    return "other" if g in ("control", "cr", "lf") else g


def props(c):
    g = gc[c]
    # uucode Wcwidth.
    if g in ("Cc", "Cs", "Zl", "Zp"):
        w = 0
    elif c == 0x00AD:
        w = 1
    elif default_ignorable[c]:
        w = 0
    elif c == 0x2E3A:
        w = 2
    elif c == 0x2E3B:
        w = 3
    elif eaw[c] in ("W", "F"):
        w = 2
    elif gb[c] == "regional_indicator":
        w = 2
    else:
        w = 1
    standalone = 2 if c == 0x20E3 else w
    zero_in_grapheme = (
        w == 0 or emoji_modifier[c] or g in ("Mn", "Me")
        or gb[c] in ("v", "t", "prepend")
    )
    gbnc = gb_no_control(c)
    # Ghostty's WidthComponent.
    if zero_in_grapheme and not emoji_modifier[c] and gbnc != "prepend":
        width = 0
    else:
        width = min(2, standalone)
    # Ghostty's props_uucode.get.
    width_zero = zero_in_grapheme and gbnc != "emoji_modifier"
    return (width
            | (int(width_zero) << 2)
            | (GB_INDEX[gbnc] << 3)
            | (int(emoji_vs_base[c]) << 8))


BLOCK = 256
blocks = {}
stage1 = []
stage2 = []
for hi in range(N // BLOCK):
    block = tuple(props(c) for c in range(hi * BLOCK, (hi + 1) * BLOCK))
    if block not in blocks:
        blocks[block] = len(blocks)
        stage2.extend(block)
    stage1.append(blocks[block])
assert len(blocks) < 256

out = sys.stdout
out.write("// @generated by scripts/gen-unicode.sh; do not edit.\n")
out.write("// Ported from Ghostty (MIT), src/unicode/props_uucode.zig and\n")
out.write("// src/build/uucode_config.zig at vt-1.0.2, from the Unicode data in\n")
versions = {header_version(p) for p in (
    "DerivedCoreProperties.txt", "extracted/DerivedEastAsianWidth.txt",
    "auxiliary/GraphemeBreakProperty.txt", "emoji/emoji-data.txt",
    "emoji/emoji-variation-sequences.txt")}
assert len(versions) == 1, versions
UNICODE_VERSION = versions.pop()
out.write(f"// {SOURCE} (Unicode {UNICODE_VERSION}, Unicode License V3).\n")
out.write("\n")
out.write("//! Per-codepoint properties in two stages: `STAGE1[cp >> 8]` names a\n")
out.write("//! block of 256 entries in `STAGE2`, which holds the packed properties\n")
out.write("//! (see `super::Props`).\n\n")
out.write(f'/// The Unicode version of these tables: the one Ghostty vt-1.0.2 uses.\npub const UNICODE_VERSION: &str = "{UNICODE_VERSION}";\n\n')
out.write(f"pub(super) static STAGE1: [u8; {len(stage1)}] = [\n")
for i in range(0, len(stage1), 24):
    out.write("    " + ", ".join(str(v) for v in stage1[i:i + 24]) + ",\n")
out.write("];\n\n")
out.write(f"pub(super) static STAGE2: [u16; {len(stage2)}] = [\n")
for i in range(0, len(stage2), 16):
    out.write("    " + ", ".join(str(v) for v in stage2[i:i + 16]) + ",\n")
out.write("];\n")
