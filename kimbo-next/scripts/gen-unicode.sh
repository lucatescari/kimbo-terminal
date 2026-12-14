#!/usr/bin/env bash
# Regenerate crates/kimbo-vt/src/unicode/tables.rs, kimbo-vt's width and
# grapheme property tables, from the Unicode data Ghostty vt-1.0.2 uses.
#
# Ghostty builds its tables with uucode (jacobsandlund/uucode) at the commit
# its build.zig.zon pins; the Unicode data files ship inside that archive.
# This script downloads the same archive, checks its sha256, and runs
# gen_unicode.py, which derives the properties exactly as uucode and
# Ghostty's uucode_config.zig do. The output is committed: building or
# testing kimbo-vt never runs this script and never needs the network.
#
# tools/vt-reference's test `widths_match_ghostty_for_every_scalar_value`
# compares the result with Ghostty's own tables for every code point.
#
# Needs curl, shasum and python3.
set -euo pipefail

UUCODE_COMMIT=1fb73433bba5d93366c57f23ff2e9d7939746500
URL="https://deps.files.ghostty.org/uucode-${UUCODE_COMMIT}.tar.gz"
SHA256=9e574f5b72c07f426eb31e2604860f22ba0fc5f9ccb44ef44e3212a5e9001828

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT="$ROOT/crates/kimbo-vt/src/unicode/tables.rs"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "Downloading uucode ${UUCODE_COMMIT}" >&2
curl -fsSL -A "curl" -o "$WORK/uucode.tar.gz" "$URL"
GOT="$(shasum -a 256 < "$WORK/uucode.tar.gz" | cut -d' ' -f1)"
if [ "$GOT" != "$SHA256" ]; then
  echo "error: uucode archive sha256 is $GOT, expected $SHA256" >&2
  exit 1
fi
mkdir "$WORK/src"
tar -xzf "$WORK/uucode.tar.gz" -C "$WORK/src"
UCD="$(find "$WORK/src" -maxdepth 2 -type d -path "*/uucode-*/ucd" | head -1)"
[ -n "$UCD" ] || { echo "error: no ucd directory in the archive" >&2; exit 1; }

python3 -I "$ROOT/scripts/gen_unicode.py" "$UCD" "uucode ${UUCODE_COMMIT:0:8}" > "$OUT.tmp"
mv "$OUT.tmp" "$OUT"
echo "Wrote $OUT" >&2
