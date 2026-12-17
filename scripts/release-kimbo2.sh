#!/bin/bash
set -euo pipefail

# Kimbo 2 release script: ships the Rust rewrite (kimbo-next/, built with
# `--features crossover`) as "Kimbo" on today's UNSTABLE channel, so the
# Tauri app (1.x) on that channel updates itself to it through its own
# updater.
#
# Usage: ./scripts/release-kimbo2.sh [--dry-run] [--out <dir>]
#
# What it makes, in <out> (default kimbo-next/target/kimbo2-bundle):
#   Kimbo.app                              com.kimbo.terminal, today's icon
#   Kimbo.app.tar.gz + .sig                the updater artifact, signed with
#                                          the Tauri minisign key exactly as
#                                          tauri-bundler signs it
#   Kimbo_<v>_aarch64.app.tar.gz           the same tarball, under the name
#                                          latest.json points at
#   Kimbo_<v>_aarch64.dmg                  the installer
#   latest.json                            today's manifest format
#
# The version is <base>-unstable.N (base 2.0.0, KIMBO2_BASE overrides): N
# continues the unstable channel when it already serves this base, else 1.
#
# --dry-run builds and checks everything and publishes nothing: no gh, no
# Apple notary, no upload, no .env. The app is signed ad hoc and the
# tarball with a throwaway minisign key made for the run, so the artifact
# layout and the signature format are real, the trust is not.
#
# The publish step only ever touches the rolling `unstable` pre-release,
# as release.sh's unstable path does. It refuses a release that is not a
# pre-release, and never touches `latest` or a v* tag: the STABLE channel
# (releases/latest/download/latest.json) stays on 1.x.
#
# Environment: KIMBO_ALLOW_DIRTY=1, KIMBO_SKIP_AUDIT=1 (as release.sh),
# KIMBO_SKIP_GATES=1 (no fmt, clippy or tests: the owner's call),
# KIMBO2_BASE (default 2.0.0), KIMBO2_MANIFEST_URL (file:// allowed, for
# tests; --dry-run only), KIMBO_TAURI_CLI (path to the tauri CLI).
#
# Gates: fmt, clippy (default and crossover), the crossover build's lib
# tests, the windowless tests/crossover.rs and data_rule_script.rs, and
# the data rule. The GUI test targets (pixels, AppKit) are NOT run: they
# open windows. Run one release at a time.

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
CYAN='\033[0;36m'
NC='\033[0m'

usage() { echo "usage: $0 [--dry-run] [--out <dir>]" >&2; exit 2; }

DRY_RUN=0
OUT_ARG=""
while [[ $# -gt 0 ]]; do
  case "$1" in
    --dry-run) DRY_RUN=1 ;;
    --out) [[ $# -ge 2 ]] || usage; OUT_ARG="$2"; shift ;;
    *) usage ;;
  esac
  shift
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"
NEXT_DIR="$REPO_ROOT/kimbo-next"
OUT_DIR="${OUT_ARG:-$NEXT_DIR/target/kimbo2-bundle}"
SIGN_IDENTITY="44182A302783F4D0ACA0888C54E6CAFC89709828"
CHANNEL_TAG="unstable"
REPO_URL="https://github.com/lucatescari/kimbo-terminal"
MANIFEST_URL="${KIMBO2_MANIFEST_URL:-$REPO_URL/releases/download/$CHANNEL_TAG/latest.json}"
BASE="${KIMBO2_BASE:-2.0.0}"
# Today's updater public key (tauri.conf.json plugins.updater.pubkey): the
# key the 1.x updater and Kimbo 2's updater both verify with.
PUBKEY=$(jq -r '.plugins.updater.pubkey' "$REPO_ROOT/src-tauri/tauri.conf.json")

if [[ -n "${KIMBO2_MANIFEST_URL:-}" && "$DRY_RUN" -eq 0 ]]; then
  echo -e "${RED}KIMBO2_MANIFEST_URL is only allowed with --dry-run. Unset it to release.${NC}" >&2
  exit 1
fi
if ! [[ "$BASE" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo -e "${RED}KIMBO2_BASE must look like 2.0.0, got: ${BASE}${NC}" >&2
  exit 1
fi

# A real release reads the release secrets; a dry run never does.
if [[ "$DRY_RUN" -eq 0 && -f "$REPO_ROOT/.env" ]]; then
  set -a
  # shellcheck disable=SC1091
  source "$REPO_ROOT/.env"
  set +a
  echo -e "${CYAN}Loaded secrets from .env${NC}"
fi

TMP=$(mktemp -d -t kimbo2-release)
DMG_STAGE=""
cleanup() { rm -rf "$TMP" "$DMG_STAGE" 2>/dev/null || true; }
trap cleanup EXIT

# The tauri CLI (for `signer`): this checkout's, else the main checkout's
# when this is a git worktree.
TAURI_CLI="${KIMBO_TAURI_CLI:-}"
if [[ -z "$TAURI_CLI" ]]; then
  for candidate in "$REPO_ROOT/node_modules/.bin/tauri" \
    "$(cd "$(git rev-parse --git-common-dir)/.." && pwd)/node_modules/.bin/tauri"; do
    if [[ -x "$candidate" ]]; then TAURI_CLI="$candidate"; break; fi
  done
fi

# ---- Step 1: identity and credentials ------------------------------------
BUILD_ID=$(git rev-parse --short=7 HEAD)
if [[ -n "$(git status --porcelain)" ]]; then
  if [[ "${KIMBO_ALLOW_DIRTY:-}" == "1" ]]; then
    BUILD_ID="${BUILD_ID}-dirty"
    echo -e "${YELLOW}Working tree is dirty, building as ${BUILD_ID}.${NC}"
  else
    echo -e "${RED}Working tree is dirty. Commit or stash, or set KIMBO_ALLOW_DIRTY=1.${NC}" >&2
    exit 1
  fi
fi

if [[ "$DRY_RUN" -eq 0 ]]; then
  if [[ "$BUILD_ID" == *-dirty ]]; then
    echo -e "${RED}A real release must be built from committed source.${NC}" >&2
    exit 1
  fi
  git fetch --quiet origin || { echo -e "${RED}git fetch failed.${NC}" >&2; exit 1; }
  if [[ -z "$(git branch -r --contains HEAD)" ]]; then
    echo -e "${RED}HEAD (${BUILD_ID}) is not on origin. Push it first, then release.${NC}" >&2
    exit 1
  fi
fi

MISSING=()
if [[ -z "$TAURI_CLI" ]]; then
  MISSING+=("the tauri CLI (npm install, or KIMBO_TAURI_CLI)")
fi
if ! xcrun --find actool >/dev/null 2>&1; then
  MISSING+=("Xcode 26 or later (xcrun actool, for the app icon)")
fi
APPLE_API_KEY_ID_VALUE="${APPLE_API_KEY_ID:-TST7M4RJDJ}"
APPLE_API_ISSUER_VALUE="${APPLE_API_ISSUER:-277572be-01f6-4e99-9a67-336fc6fdc28e}"
NOTARY_KEY="${APPLE_API_KEY_PATH:-${HOME}/.appstoreconnect/private_keys/AuthKey_${APPLE_API_KEY_ID_VALUE}.p8}"
UPDATER_KEY=""
if [[ "$DRY_RUN" -eq 0 ]]; then
  if ! security find-identity -v -p codesigning 2>/dev/null | grep -q "$SIGN_IDENTITY"; then
    MISSING+=("signing identity ${SIGN_IDENTITY} (Developer ID Application)")
  fi
  [[ -f "$NOTARY_KEY" ]] || MISSING+=("notary key at ${NOTARY_KEY}")
  UPDATER_KEY="${TAURI_SIGNING_PRIVATE_KEY:-}"
  if [[ -z "$UPDATER_KEY" && -f "${HOME}/.tauri/kimbo_updater.key" ]]; then
    UPDATER_KEY="${HOME}/.tauri/kimbo_updater.key"
  fi
  if [[ -n "$UPDATER_KEY" && ! -f "$UPDATER_KEY" && "$UPDATER_KEY" != /* ]]; then
    # Raw key contents rather than a path (release.sh accepts both): a
    # private file in $TMP, never printed.
    ( umask 077; printf '%s' "$UPDATER_KEY" > "$TMP/updater.key" )
    UPDATER_KEY="$TMP/updater.key"
  fi
  if [[ -z "$UPDATER_KEY" || ! -f "$UPDATER_KEY" ]]; then
    MISSING+=("updater signing key (TAURI_SIGNING_PRIVATE_KEY or ~/.tauri/kimbo_updater.key)")
  elif [[ -z "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" ]]; then
    MISSING+=("TAURI_SIGNING_PRIVATE_KEY_PASSWORD")
  fi
  gh auth status >/dev/null 2>&1 || MISSING+=("GitHub login (gh auth status)")
fi
if [[ ${#MISSING[@]} -gt 0 ]]; then
  echo -e "${RED}Cannot continue. Missing:${NC}" >&2
  for m in "${MISSING[@]}"; do echo "  - $m" >&2; done
  exit 1
fi

# ---- Step 2: audit --------------------------------------------------------
if [[ "${KIMBO_SKIP_AUDIT:-}" == "1" ]]; then
  echo -e "${YELLOW}Skipping dependency audit (KIMBO_SKIP_AUDIT=1).${NC}"
else
  echo -e "${CYAN}Auditing dependencies...${NC}"
  if ! cargo audit --version >/dev/null 2>&1; then
    echo -e "${RED}cargo-audit is not installed. Run: cargo install cargo-audit --locked${NC}" >&2
    exit 1
  fi
  # kimbo-next's tree, and the root tree the two Claude helpers come from.
  (cd "$NEXT_DIR" && cargo audit)
  cargo audit
fi

# ---- Step 3: gates (windowless only) -------------------------------------
if [[ "${KIMBO_SKIP_GATES:-}" == "1" ]]; then
  echo -e "${YELLOW}Skipping gates (KIMBO_SKIP_GATES=1).${NC}"
else
echo -e "${CYAN}Running gates...${NC}"
(
  cd "$NEXT_DIR"
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo clippy --workspace --all-targets --features crossover -- -D warnings
  cargo test --lib --features crossover
  # Both run on gpui's headless test platform or as plain processes: no
  # window opens. The GUI targets are left out on purpose.
  cargo test --features crossover --test crossover --test data_rule_script
  scripts/check-data-rule.sh
)
fi

# ---- Step 4: version ------------------------------------------------------
echo -e "${CYAN}Reading the unstable channel...${NC}"
if [[ "$MANIFEST_URL" == file://* ]]; then
  if [[ -r "${MANIFEST_URL#file://}" ]]; then
    cp "${MANIFEST_URL#file://}" "$TMP/current.json"; HTTP_CODE=200
  else
    HTTP_CODE=404
  fi
else
  HTTP_CODE=$(curl -sS -L -o "$TMP/current.json" -w '%{http_code}' "$MANIFEST_URL") || {
    echo -e "${RED}Could not reach ${MANIFEST_URL}. Refusing to guess a version.${NC}" >&2
    exit 1
  }
fi
PREV=""
case "$HTTP_CODE" in
  200) PREV=$(jq -r '.version // empty' "$TMP/current.json") ;;
  404) ;;
  *) echo -e "${RED}Unexpected HTTP ${HTTP_CODE} from ${MANIFEST_URL}.${NC}" >&2; exit 1 ;;
esac
N=1
if [[ "$PREV" =~ ^([0-9]+\.[0-9]+\.[0-9]+)-unstable\.([0-9]+)$ && "${BASH_REMATCH[1]}" == "$BASE" ]]; then
  N=$((BASH_REMATCH[2] + 1))
fi
VERSION="${BASE}-unstable.${N}"
# Never re-emit or go below the live version: the updaters ignore a
# version that is not newer, so the publish would reach nobody.
if [[ -n "$PREV" ]]; then
  PREV_CORE="${PREV%%-*}"
  if [[ "$PREV" == "$PREV_CORE" && "$PREV_CORE" == "$BASE" ]]; then
    echo -e "${RED}The unstable channel serves ${BASE} itself; ${VERSION} would sort below it.${NC}" >&2
    exit 1
  fi
  if [[ "$(printf '%s\n%s\n' "$PREV_CORE" "$BASE" | sort -V | tail -1)" != "$BASE" ]]; then
    echo -e "${RED}The unstable channel serves ${PREV}, ahead of ${VERSION}. Refusing.${NC}" >&2
    exit 1
  fi
fi
echo "Unstable channel now: ${PREV:-nothing published}"
echo "This release:         ${VERSION} (${BUILD_ID})"
if [[ "$DRY_RUN" -eq 1 ]]; then
  PROMPT="Build Kimbo ${VERSION} (${BUILD_ID}) without publishing? [y/N] "
else
  PROMPT="Publish Kimbo ${VERSION} (${BUILD_ID}) to the UNSTABLE channel? [y/N] "
fi
read -r -p "$PROMPT" ANSWER || ANSWER=""
if [[ "$ANSWER" != "y" ]]; then
  echo "Cancelled."
  exit 0
fi

# ---- Step 5: build --------------------------------------------------------
echo -e "${CYAN}Building the Claude helpers (root workspace)...${NC}"
cargo build --release -p kimbo-claude-statusline -p kimbo-claude-notify
SIDECARS="$TMP/sidecars"
mkdir -p "$SIDECARS"
cp "$REPO_ROOT/target/release/kimbo-claude-statusline" "$REPO_ROOT/target/release/kimbo-claude-notify" "$SIDECARS/"

echo -e "${CYAN}Building Kimbo 2 (kimbo-next, --features crossover)...${NC}"
(cd "$NEXT_DIR" && cargo build --release --features crossover)
cp "$NEXT_DIR/target/release/kimbo-next" "$TMP/kimbo"

# ---- Step 6: bundle -------------------------------------------------------
mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
APP_PATH=$("$NEXT_DIR/scripts/bundle-app.sh" "$TMP/kimbo" "$VERSION" "$BUILD_ID" "$OUT_DIR" "$SIDECARS")
if [[ "$APP_PATH" != "$OUT_DIR/Kimbo.app" ]]; then
  echo -e "${RED}Expected ${OUT_DIR}/Kimbo.app, got ${APP_PATH}.${NC}" >&2
  exit 1
fi
echo -e "  ${GREEN}Bundled:${NC} ${APP_PATH}"

# The identity today's updater and Kimbo 2's updater both check.
PLIST="$APP_PATH/Contents/Info.plist"
for pair in "CFBundleIdentifier=com.kimbo.terminal" "CFBundleName=Kimbo" \
  "CFBundleDisplayName=Kimbo" "CFBundleShortVersionString=$VERSION" "KimboBuildId=$BUILD_ID"; do
  key="${pair%%=*}" want="${pair#*=}"
  got=$(plutil -extract "$key" raw -o - "$PLIST")
  if [[ "$got" != "$want" ]]; then
    echo -e "${RED}Info.plist ${key} is ${got}, not ${want}.${NC}" >&2
    exit 1
  fi
done

# ---- Step 7: sign ---------------------------------------------------------
# The helpers first (each a Mach-O executable inside the bundle), then the
# app, which seals them. Hardened runtime and a timestamp for notarization.
sign_file() {
  # sign_file <path> [entitlements]
  local path="$1" ents="${2:-}"
  local args=(--force)
  if [[ "$DRY_RUN" -eq 0 ]]; then
    args+=(--options runtime --timestamp)
    [[ -n "$ents" ]] && args+=(--entitlements "$ents")
    args+=(--sign "$SIGN_IDENTITY")
  else
    [[ -n "$ents" ]] && args+=(--entitlements "$ents")
    args+=(--sign -)
  fi
  codesign "${args[@]}" "$path"
}

echo -e "${CYAN}Signing...${NC}"
for helper in kimbo-claude-notify kimbo-claude-statusline; do
  sign_file "$APP_PATH/Contents/MacOS/$helper"
done
sign_file "$APP_PATH" "$NEXT_DIR/packaging/entitlements.plist"
codesign --verify --deep --strict "$APP_PATH" || {
  echo -e "${RED}Code signature verification failed.${NC}" >&2
  exit 1
}
if [[ "$DRY_RUN" -eq 0 ]]; then
  CODESIGN_INFO=$(codesign -d --verbose=2 "$APP_PATH" 2>&1 || true)
  grep -qE 'flags=.*runtime' <<<"$CODESIGN_INFO" || {
    echo -e "${RED}Hardened runtime NOT enabled (notarization would fail).${NC}" >&2
    exit 1
  }
  grep -q 'TeamIdentifier=' <<<"$CODESIGN_INFO" || {
    echo -e "${RED}No Team ID on the signature.${NC}" >&2
    exit 1
  }
  echo -e "  ${GREEN}✓${NC} Developer ID, hardened runtime"
else
  echo -e "  ${YELLOW}Ad hoc signature (dry run).${NC}"
fi

# ---- Step 8: notarize and staple the app (real run only) ------------------
notarize() {
  xcrun notarytool submit "$1" \
    --key "$NOTARY_KEY" \
    --key-id "$APPLE_API_KEY_ID_VALUE" \
    --issuer "$APPLE_API_ISSUER_VALUE" \
    --wait
}
if [[ "$DRY_RUN" -eq 0 ]]; then
  echo -e "${CYAN}Notarizing the app...${NC}"
  ditto -c -k --keepParent "$APP_PATH" "$TMP/Kimbo.zip"
  notarize "$TMP/Kimbo.zip"
  xcrun stapler staple "$APP_PATH"
  SPCTL_OUT=$(spctl --assess --type execute --verbose "$APP_PATH" 2>&1 || true)
  grep -q "accepted" <<<"$SPCTL_OUT" || {
    echo -e "${RED}Gatekeeper rejected the app:${NC}" >&2
    echo "$SPCTL_OUT" >&2
    exit 1
  }
  echo -e "  ${GREEN}✓${NC} Notarized and stapled"
else
  echo "Dry run: skipped notarization"
fi

# ---- Step 9: the updater tarball ------------------------------------------
# Exactly one top-level entry, Kimbo.app/, and no AppleDouble (._*) or
# extended attribute entries: today's updater (tauri-plugin-updater)
# strips the first path component of every entry into the new bundle,
# and Kimbo 2's updater wants one .app in the archive.
TARBALL="$OUT_DIR/Kimbo.app.tar.gz"
rm -f "$TARBALL" "$TARBALL.sig"
COPYFILE_DISABLE=1 tar --no-mac-metadata --no-xattrs --no-fflags \
  -czf "$TARBALL" -C "$OUT_DIR" Kimbo.app
TOPS=$(tar -tzf "$TARBALL" | awk -F/ '{print $1}' | sort -u)
if [[ "$TOPS" != "Kimbo.app" ]] || tar -tzf "$TARBALL" | grep -q '/\._\|^\._'; then
  echo -e "${RED}The tarball must hold only Kimbo.app/ (found: ${TOPS}).${NC}" >&2
  exit 1
fi
# What the updater will install: extract it and check it again.
mkdir -p "$TMP/extracted"
tar -xzf "$TARBALL" -C "$TMP/extracted"
codesign --verify --deep --strict "$TMP/extracted/Kimbo.app" || {
  echo -e "${RED}The app inside the tarball does not verify.${NC}" >&2
  exit 1
}
[[ "$(plutil -extract CFBundleShortVersionString raw -o - "$TMP/extracted/Kimbo.app/Contents/Info.plist")" == "$VERSION" ]] || {
  echo -e "${RED}The app inside the tarball is not ${VERSION}.${NC}" >&2
  exit 1
}

# ---- Step 10: updater signature -------------------------------------------
# As tauri-bundler signs it: minisign with the Tauri key, the trusted
# comment binding the file name and the version (`--app-version`, which
# today's updater compares with latest.json's version).
if [[ "$DRY_RUN" -eq 1 ]]; then
  # A throwaway key for this run only: the format is real, the trust is not.
  (
    unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PATH TAURI_SIGNING_PRIVATE_KEY_PASSWORD
    "$TAURI_CLI" signer generate --ci -p dry-run -w "$TMP/dry-run.key" >/dev/null
  )
  UPDATER_KEY="$TMP/dry-run.key"
  SIGN_PASSWORD="dry-run"
  # The .pub file is base64 of the minisign key file, the same form as
  # tauri.conf.json's pubkey.
  PUBKEY=$(tr -d '\n' < "$TMP/dry-run.key.pub")
  cp "$TMP/dry-run.key.pub" "$OUT_DIR/dry-run.key.pub"
else
  SIGN_PASSWORD="$TAURI_SIGNING_PRIVATE_KEY_PASSWORD"
fi
echo -e "${CYAN}Signing the tarball for the updater...${NC}"
(
  unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PATH
  TAURI_SIGNING_PRIVATE_KEY_PASSWORD="$SIGN_PASSWORD" \
    "$TAURI_CLI" signer sign --private-key-path "$UPDATER_KEY" \
    --app-version "$VERSION" "$TARBALL" >/dev/null
)
if [[ ! -s "$TARBALL.sig" ]]; then
  echo -e "${RED}Updater signature was not written.${NC}" >&2
  exit 1
fi
SIG_TEXT=$(base64 -d < "$TARBALL.sig")
if ! grep -q $'\tversion:'"$VERSION"'$' <<<"$(sed -n 3p <<<"$SIG_TEXT")"; then
  echo -e "${RED}The signature does not bind version ${VERSION}:${NC}" >&2
  sed -n 3p <<<"$SIG_TEXT" >&2
  exit 1
fi
# The key that signed is the key the updaters trust: minisign stores the
# 8-byte key id after the 2-byte algorithm in both the public key and the
# signature line.
key_id() { base64 -d <<<"$1" | xxd -s 2 -l 8 -p; }
PUB_TEXT=$(base64 -d <<<"$PUBKEY")
PUB_ID=$(key_id "$(sed -n 2p <<<"$PUB_TEXT")")
SIG_ID=$(key_id "$(sed -n 2p <<<"$SIG_TEXT")")
if [[ -z "$PUB_ID" || "$PUB_ID" != "$SIG_ID" ]]; then
  echo -e "${RED}The tarball was signed with key ${SIG_ID}, but the updaters trust ${PUB_ID}.${NC}" >&2
  exit 1
fi
echo "  Signed with key ${SIG_ID}, the key the updaters trust ($(sed -n 1p <<<"$PUB_TEXT"))"

# ---- Step 11: DMG -----------------------------------------------------------
DMG_NAME="Kimbo_${VERSION}_aarch64.dmg"
DMG_PATH="$OUT_DIR/$DMG_NAME"
DMG_STAGE=$(mktemp -d -t kimbo2-dmg-stage)
cp -R "$APP_PATH" "$DMG_STAGE/"
rm -f "$DMG_PATH"
DMG_ARGS=()
# A dry run never asks Finder to lay the window out (no window opens).
[[ "$DRY_RUN" -eq 1 ]] && DMG_ARGS+=(--skip-jenkins)
echo -e "${CYAN}Bundling DMG...${NC}"
scripts/dmg/bundle_dmg.sh \
  --volname "Kimbo" \
  --volicon "$NEXT_DIR/packaging/kimbo/Kimbo.icns" \
  --background scripts/dmg/dmg-background.tiff \
  --icon-size 128 \
  --text-size 13 \
  --icon "Kimbo.app" 180 200 \
  --app-drop-link 480 200 \
  --window-size 660 432 \
  --hide-extension "Kimbo.app" \
  ${DMG_ARGS[@]+"${DMG_ARGS[@]}"} \
  "$DMG_PATH" \
  "$DMG_STAGE"
[[ -f "$DMG_PATH" ]] || { echo -e "${RED}DMG bundling failed.${NC}" >&2; exit 1; }
sign_file "$DMG_PATH"
if [[ "$DRY_RUN" -eq 0 ]]; then
  notarize "$DMG_PATH"
  xcrun stapler staple "$DMG_PATH"
  SPCTL_DMG=$(spctl --assess --type open --context context:primary-signature --verbose "$DMG_PATH" 2>&1 || true)
  grep -q "accepted" <<<"$SPCTL_DMG" || {
    echo -e "${RED}Gatekeeper rejected the DMG:${NC}" >&2
    echo "$SPCTL_DMG" >&2
    exit 1
  }
fi

# ---- Step 12: latest.json (today's format) --------------------------------
RENAMED_TARBALL="$OUT_DIR/Kimbo_${VERSION}_aarch64.app.tar.gz"
cp "$TARBALL" "$RENAMED_TARBALL"
TARBALL_URL="$REPO_URL/releases/download/$CHANNEL_TAG/Kimbo_${VERSION}_aarch64.app.tar.gz"
LATEST_JSON="$OUT_DIR/latest.json"
jq -n \
  --arg version "$VERSION" \
  --arg build_id "$BUILD_ID" \
  --arg notes "Kimbo 2: a rebuilt Kimbo, native and faster. Your settings, themes and tabs come along. Unstable preview build v${VERSION} (${BUILD_ID})." \
  --arg pub_date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg sig "$(cat "$TARBALL.sig")" \
  --arg url "$TARBALL_URL" \
  '{version:$version, build_id:$build_id, notes:$notes, pub_date:$pub_date,
    platforms:{"darwin-aarch64":{signature:$sig, url:$url}}}' > "$LATEST_JSON"
echo -e "  ${GREEN}Wrote:${NC} ${LATEST_JSON}"

# ---- Step 13: publish (real run only, unstable only) ----------------------
if [[ "$DRY_RUN" -eq 1 ]]; then
  echo "Dry run: nothing was uploaded."
  echo "  App:      ${APP_PATH}"
  echo "  Tarball:  ${RENAMED_TARBALL} (+ ${TARBALL}.sig)"
  echo "  DMG:      ${DMG_PATH}"
  echo "  Manifest: ${LATEST_JSON}"
  exit 0
fi

# Belt and braces: the tag is a constant, but a stable target must never
# be possible.
if [[ "$CHANNEL_TAG" != "unstable" || "$TARBALL_URL" != *"/releases/download/unstable/"* ]]; then
  echo -e "${RED}Refusing: this script publishes only to the unstable pre-release.${NC}" >&2
  exit 1
fi
if gh release view "$CHANNEL_TAG" >/dev/null 2>&1; then
  IS_PRE=$(gh release view "$CHANNEL_TAG" --json isPrerelease -q .isPrerelease)
  if [[ "$IS_PRE" != "true" ]]; then
    echo -e "${RED}The '${CHANNEL_TAG}' release is not a pre-release. Refusing to touch it.${NC}" >&2
    exit 1
  fi
else
  gh release create "$CHANNEL_TAG" --prerelease --title "Kimbo (unstable)" \
    --notes "Rolling preview channel. Assets are replaced on each unstable build."
fi
gh release edit "$CHANNEL_TAG" --prerelease --title "Kimbo (unstable) v${VERSION} (${BUILD_ID})" \
  --notes "$(printf '%s\n\n%s\n%s\n' \
    "Kimbo 2 unstable preview v${VERSION} ($(date -u +%Y-%m-%d)): a rebuilt Kimbo, native and faster." \
    "Build \`${BUILD_ID}\`, the commit this preview was compiled from." \
    "Your settings, themes and tabs come along.")"

# Prune the superseded binaries (their names embed the version, so
# --clobber cannot replace them), keeping this version's names.
# (pipefail: an empty match must not end the script.)
ASSETS=$(gh release view "$CHANNEL_TAG" --json assets -q '.assets[].name' 2>/dev/null || true)
while IFS= read -r OLD_ASSET; do
  [[ "$OLD_ASSET" =~ ^Kimbo_.+_aarch64\.(dmg|app\.tar\.gz)$ ]] || continue
  [[ "$OLD_ASSET" == "$DMG_NAME" || "$OLD_ASSET" == "Kimbo_${VERSION}_aarch64.app.tar.gz" ]] && continue
  echo -e "  ${YELLOW}Removing superseded asset:${NC} ${OLD_ASSET}"
  gh release delete-asset "$CHANNEL_TAG" "$OLD_ASSET" --yes || true
done <<<"$ASSETS"

# The binaries first, latest.json last: the manifest never points at an
# asset that is not there yet.
gh release upload "$CHANNEL_TAG" "$DMG_PATH" "$RENAMED_TARBALL" --clobber
gh release upload "$CHANNEL_TAG" "$LATEST_JSON" --clobber

echo -e "${GREEN}Kimbo ${VERSION} (${BUILD_ID}) published to the unstable channel.${NC}"
echo -e "View: ${CYAN}$(gh release view "$CHANNEL_TAG" --json url -q .url)${NC}"
