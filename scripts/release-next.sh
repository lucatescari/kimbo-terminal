#!/bin/bash
set -euo pipefail

# Kimbo Next preview release script.
# Usage: ./scripts/release-next.sh [--dry-run]
# Builds, signs, notarizes and packages kimbo-next/ as "Kimbo Next.app" in a
# DMG, writes next.json, and publishes both to the rolling `next` pre-release.
# --dry-run does everything except notarization and publishing: it never calls
# gh, never submits to Apple and never uploads. Missing credentials then only
# switch off the step that needs them.
#
# Run one release at a time: uploading next.json with --clobber leaves it
# briefly missing, and two overlapping runs could pick the same version.
#
# Environment: KIMBO_ALLOW_DIRTY=1, KIMBO_SKIP_AUDIT=1 (as release.sh),
# KIMBO_NEXT_SKIP_TESTS=1 (skips only `cargo test`, whose GUI targets open
# windows; fmt, clippy and the data rule still run),
# KIMBO_NEXT_MANIFEST_URL (file:// allowed, for tests; --dry-run only).

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
CYAN='\033[0;36m'
NC='\033[0m'

DRY_RUN=0
case "${1:-}" in
  "") ;;
  --dry-run) DRY_RUN=1 ;;
  *) echo "usage: $0 [--dry-run]" >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || { echo "usage: $0 [--dry-run]" >&2; exit 2; }

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"
NEXT_DIR="$REPO_ROOT/kimbo-next"
OUT_DIR="$NEXT_DIR/target/next-bundle"
MANIFEST_URL="${KIMBO_NEXT_MANIFEST_URL:-https://github.com/lucatescari/kimbo-terminal/releases/download/next/next.json}"
SIGN_IDENTITY="44182A302783F4D0ACA0888C54E6CAFC89709828"

if [[ -f "$REPO_ROOT/.env" ]]; then
  set -a
  # shellcheck disable=SC1091
  source "$REPO_ROOT/.env"
  set +a
  echo -e "${CYAN}Loaded secrets from .env${NC}"
fi

# A real release reads the published manifest, never a stand-in: a wrong
# URL would pick the wrong version and overwrite the live one.
if [[ -n "${KIMBO_NEXT_MANIFEST_URL:-}" && "$DRY_RUN" -eq 0 ]]; then
  echo -e "${RED}KIMBO_NEXT_MANIFEST_URL is only allowed with --dry-run. Unset it to release.${NC}" >&2
  exit 1
fi

TMP=$(mktemp -d -t kimbo-next-release)
DMG_STAGE=""
cleanup() { rm -rf "$TMP" "$DMG_STAGE" 2>/dev/null || true; }
trap cleanup EXIT

# ---- Step 1: identity and credentials ------------------------------------
BUILD_ID=$(git rev-parse --short=7 HEAD)
if [[ -n "$(git status --porcelain)" ]]; then
  if [[ "${KIMBO_ALLOW_DIRTY:-}" == "1" ]]; then
    BUILD_ID="${BUILD_ID}-dirty"
    echo -e "${YELLOW}Working tree is dirty, building as ${BUILD_ID}.${NC}"
  else
    echo -e "${RED}Working tree is dirty. Commit or stash, or set KIMBO_ALLOW_DIRTY=1.${NC}"
    exit 1
  fi
fi

# A real release is created with --target <HEAD>, which GitHub rejects when
# the commit is not on the remote. Check now, before any build or
# notarization. A dry run publishes nothing and skips this.
if [[ "$DRY_RUN" -eq 0 ]]; then
  git fetch --quiet origin || {
    echo -e "${RED}git fetch failed. Cannot check that HEAD is pushed.${NC}" >&2
    exit 1
  }
  if [[ -z "$(git branch -r --contains HEAD)" ]]; then
    echo -e "${RED}HEAD (${BUILD_ID}) is not on origin. Push it first, then release.${NC}" >&2
    exit 1
  fi
fi

MISSING=()
HAVE_IDENTITY=1
if ! security find-identity -v -p codesigning 2>/dev/null | grep -q "$SIGN_IDENTITY"; then
  HAVE_IDENTITY=0
  MISSING+=("signing identity ${SIGN_IDENTITY} (Developer ID Application)")
fi

APPLE_API_KEY_ID_VALUE="${APPLE_API_KEY_ID:-TST7M4RJDJ}"
APPLE_API_ISSUER_VALUE="${APPLE_API_ISSUER:-277572be-01f6-4e99-9a67-336fc6fdc28e}"
NOTARY_KEY="${APPLE_API_KEY_PATH:-${HOME}/.appstoreconnect/private_keys/AuthKey_${APPLE_API_KEY_ID_VALUE}.p8}"
if [[ ! -f "$NOTARY_KEY" ]]; then
  MISSING+=("notary key at ${NOTARY_KEY}")
fi

# bundle-app.sh compiles the appearance aware app icon (Assets.car, signed
# with the rest of Contents/Resources in step 7) with Xcode's actool.
if ! xcrun --find actool >/dev/null 2>&1; then
  MISSING+=("Xcode 26 or later (xcrun actool, for the app icon)")
fi

HAVE_UPDATER_KEY=1
UPDATER_KEY="${TAURI_SIGNING_PRIVATE_KEY:-}"
if [[ -z "$UPDATER_KEY" && -f "${HOME}/.tauri/kimbo_updater.key" ]]; then
  UPDATER_KEY="${HOME}/.tauri/kimbo_updater.key"
fi
if [[ -n "$UPDATER_KEY" && ! -f "$UPDATER_KEY" && "$UPDATER_KEY" != /* ]]; then
  # Raw key contents rather than a path (release.sh accepts both). Write it
  # to a private file in $TMP; the value is never printed.
  ( umask 077; printf '%s' "$UPDATER_KEY" > "$TMP/updater.key" )
  UPDATER_KEY="$TMP/updater.key"
fi
if [[ -z "$UPDATER_KEY" || ! -f "$UPDATER_KEY" ]]; then
  HAVE_UPDATER_KEY=0
  MISSING+=("updater signing key (TAURI_SIGNING_PRIVATE_KEY or ~/.tauri/kimbo_updater.key)")
elif [[ -z "${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}" ]]; then
  HAVE_UPDATER_KEY=0
  MISSING+=("TAURI_SIGNING_PRIVATE_KEY_PASSWORD")
fi

# A dry run never calls gh, so gh is only checked for a real release.
if [[ "$DRY_RUN" -eq 0 ]]; then
  if ! gh auth status >/dev/null 2>&1; then
    MISSING+=("GitHub login (gh auth status)")
  fi
fi

if [[ ${#MISSING[@]} -gt 0 ]]; then
  if [[ "$DRY_RUN" -eq 0 ]]; then
    echo -e "${RED}Cannot release. Missing:${NC}" >&2
    for m in "${MISSING[@]}"; do echo "  - $m" >&2; done
    exit 1
  fi
  echo -e "${YELLOW}Dry run: missing items only switch off the step that needs them:${NC}"
  for m in "${MISSING[@]}"; do echo "  - $m"; done
fi

# ---- Step 2: audit --------------------------------------------------------
if [[ "${KIMBO_SKIP_AUDIT:-}" == "1" ]]; then
  echo -e "${YELLOW}Skipping dependency audit (KIMBO_SKIP_AUDIT=1).${NC}"
else
  echo -e "${CYAN}Auditing dependencies...${NC}"
  if ! cargo audit --version >/dev/null 2>&1; then
    echo -e "${RED}cargo-audit is not installed. Run: cargo install cargo-audit --locked${NC}"
    exit 1
  fi
  (cd "$NEXT_DIR" && cargo audit)
  if ! npm audit --omit=dev --audit-level=high; then
    echo -e "${RED}npm audit found high or critical advisories.${NC}" >&2
    echo "Set KIMBO_SKIP_AUDIT=1 only if you are sure the release is unaffected." >&2
    exit 1
  fi
fi

# ---- Step 3: gates --------------------------------------------------------
echo -e "${CYAN}Running gates...${NC}"
(
  cd "$NEXT_DIR"
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  if [[ "${KIMBO_NEXT_SKIP_TESTS:-}" == "1" ]]; then
    echo -e "${YELLOW}Skipping cargo test (KIMBO_NEXT_SKIP_TESTS=1). This preview is untested.${NC}"
  else
    cargo test
  fi
  scripts/check-data-rule.sh
)

# ---- Step 4: version ------------------------------------------------------
echo -e "${CYAN}Reading the published version...${NC}"
if [[ "$MANIFEST_URL" == file://* ]]; then
  MANIFEST_FILE="${MANIFEST_URL#file://}"
  if [[ -r "$MANIFEST_FILE" ]]; then
    cp "$MANIFEST_FILE" "$TMP/next.json"
    HTTP_CODE=200
  else
    HTTP_CODE=404
  fi
else
  HTTP_CODE=$(curl -sS -L -o "$TMP/next.json" -w '%{http_code}' "$MANIFEST_URL") || {
    echo -e "${RED}Could not reach ${MANIFEST_URL}. Refusing to guess a version.${NC}" >&2
    exit 1
  }
fi
# Whether the release exists, learned here so the publish step does not ask
# gh again: 1 or 0 in a real run, empty in a dry run (which never calls gh).
RELEASE_EXISTS=""
VERSION_RE='^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$'
case "$HTTP_CODE" in
  404)
    # No next.json yet means the first preview, unless the release exists:
    # then the manifest went missing (a failed upload, or one deleted by
    # hand) and starting over at 0.1.1 would go back in versions. A dry
    # run never calls gh, so it keeps the first-preview rule. Only a clear
    # "release not found" from gh counts as absent: any other failure (no
    # login, network) says nothing about the release, so it must not fall
    # back to 0.1.1.
    if [[ "$DRY_RUN" -eq 0 ]]; then
      if GH_OUT=$(gh release view next 2>&1); then
        echo -e "${RED}The next release exists but has no next.json (HTTP 404).${NC}" >&2
        echo "Refusing to restart at 0.1.1. Upload the last next.json to the release again, or delete the release for a fresh start." >&2
        exit 1
      elif ! grep -qi 'release not found' <<<"$GH_OUT"; then
        echo -e "${RED}Could not tell whether the next release exists. Refusing to guess a version.${NC}" >&2
        echo "gh said: ${GH_OUT}" >&2
        exit 1
      fi
      RELEASE_EXISTS=0
    fi
    VERSION="0.1.1"
    ;;
  200)
    PREV=$(jq -r .version "$TMP/next.json" 2>/dev/null || true)
    if ! [[ "$PREV" =~ $VERSION_RE ]]; then
      echo -e "${RED}Published next.json has a bad version: '${PREV}'.${NC}" >&2
      exit 1
    fi
    VERSION="${PREV%.*}.$(( ${PREV##*.} + 1 ))"
    # The manifest is a release asset, so the release exists.
    [[ "$DRY_RUN" -eq 0 ]] && RELEASE_EXISTS=1
    ;;
  *)
    echo -e "${RED}Unexpected HTTP ${HTTP_CODE} from ${MANIFEST_URL}.${NC}" >&2
    exit 1
    ;;
esac

echo "Next version: ${VERSION}"
if [[ "$DRY_RUN" -eq 1 ]]; then
  PROMPT="Build Kimbo Next ${VERSION} (${BUILD_ID}) without publishing? [y/N] "
else
  PROMPT="Publish Kimbo Next ${VERSION} (${BUILD_ID})? [y/N] "
fi
read -r -p "$PROMPT" ANSWER || ANSWER=""
if [[ "$ANSWER" != "y" ]]; then
  echo "Cancelled."
  exit 0
fi

# ---- Step 5: build --------------------------------------------------------
echo -e "${CYAN}Building kimbo-next (release)...${NC}"
(cd "$NEXT_DIR" && cargo build --release)

# ---- Step 6: bundle -------------------------------------------------------
APP_PATH=$("$NEXT_DIR/scripts/bundle-app.sh" "$NEXT_DIR/target/release/kimbo-next" "$VERSION" "$BUILD_ID" "$OUT_DIR")
echo -e "  ${GREEN}Bundled:${NC} ${APP_PATH}"

# ---- Step 7: sign the app -------------------------------------------------
sign_file() {
  # sign_file <path> [entitlements]
  local path="$1" ents="${2:-}"
  local args=(--force)
  if [[ "$HAVE_IDENTITY" -eq 1 ]]; then
    args+=(--options runtime --timestamp)
    [[ -n "$ents" ]] && args+=(--entitlements "$ents")
    args+=(--sign "$SIGN_IDENTITY")
  else
    [[ -n "$ents" ]] && args+=(--entitlements "$ents")
    args+=(--sign -)
  fi
  codesign "${args[@]}" "$path"
}

echo -e "${CYAN}Signing app...${NC}"
sign_file "$APP_PATH" "$NEXT_DIR/packaging/entitlements.plist"
if ! codesign --verify --deep --strict "$APP_PATH"; then
  echo -e "${RED}Code signature verification failed.${NC}" >&2
  exit 1
fi
if [[ "$HAVE_IDENTITY" -eq 1 ]]; then
  # Capture first: grep -q closing the pipe early would trip pipefail.
  CODESIGN_INFO=$(codesign -d --verbose=2 "$APP_PATH" 2>&1 || true)
  if ! grep -qE 'flags=.*runtime' <<<"$CODESIGN_INFO"; then
    echo -e "${RED}Hardened runtime NOT enabled (notarization would fail).${NC}" >&2
    exit 1
  fi
  echo -e "  ${GREEN}✓${NC} Hardened runtime enabled"
else
  echo -e "  ${YELLOW}Ad hoc signature (dry run without the identity).${NC}"
fi

# ---- Step 8: notarize the app (real run only) -----------------------------
notarize() {
  xcrun notarytool submit "$1" \
    --key "$NOTARY_KEY" \
    --key-id "$APPLE_API_KEY_ID_VALUE" \
    --issuer "$APPLE_API_ISSUER_VALUE" \
    --wait
}

if [[ "$DRY_RUN" -eq 0 ]]; then
  echo -e "${CYAN}Notarizing app...${NC}"
  ditto -c -k --keepParent "$APP_PATH" "$TMP/KimboNext.zip"
  notarize "$TMP/KimboNext.zip"
  xcrun stapler staple "$APP_PATH"
  SPCTL_OUT=$(spctl --assess --type execute --verbose "$APP_PATH" 2>&1 || true)
  if ! grep -q "accepted" <<<"$SPCTL_OUT"; then
    echo -e "${RED}Gatekeeper rejected the app:${NC}" >&2
    echo "$SPCTL_OUT" >&2
    exit 1
  fi
  echo -e "  ${GREEN}✓${NC} Gatekeeper accepts the app"
else
  echo "Dry run: skipped notarization"
fi

# ---- Step 9: DMG ----------------------------------------------------------
DMG_NAME="Kimbo-Next_${VERSION}_aarch64.dmg"
DMG_PATH="$OUT_DIR/$DMG_NAME"
DMG_STAGE=$(mktemp -d -t kimbo-next-dmg-stage)
cp -R "$APP_PATH" "$DMG_STAGE/"
rm -f "$DMG_PATH" "$DMG_PATH.sig"
echo -e "${CYAN}Bundling DMG...${NC}"
scripts/dmg/bundle_dmg.sh \
  --volname "Kimbo Next" \
  --volicon "$NEXT_DIR/packaging/KimboNext.icns" \
  --background scripts/dmg/dmg-background.tiff \
  --icon-size 128 \
  --text-size 13 \
  --icon "Kimbo Next.app" 180 200 \
  --app-drop-link 480 200 \
  --window-size 660 432 \
  --hide-extension "Kimbo Next.app" \
  "$DMG_PATH" \
  "$DMG_STAGE"
if [[ ! -f "$DMG_PATH" ]]; then
  echo -e "${RED}DMG bundling failed.${NC}" >&2
  exit 1
fi

# ---- Step 10: sign (and in a real run notarize) the DMG -------------------
echo -e "${CYAN}Signing DMG...${NC}"
sign_file "$DMG_PATH"
if [[ "$DRY_RUN" -eq 0 ]]; then
  notarize "$DMG_PATH"
  xcrun stapler staple "$DMG_PATH"
  SPCTL_DMG=$(spctl --assess --type open --context context:primary-signature --verbose "$DMG_PATH" 2>&1 || true)
  if ! grep -q "accepted" <<<"$SPCTL_DMG"; then
    echo -e "${RED}Gatekeeper rejected the DMG:${NC}" >&2
    echo "$SPCTL_DMG" >&2
    exit 1
  fi
  echo -e "  ${GREEN}✓${NC} Gatekeeper accepts the DMG"
fi

# ---- Step 11: updater signature -------------------------------------------
if [[ "$HAVE_UPDATER_KEY" -eq 1 ]]; then
  echo -e "${CYAN}Signing DMG for the updater...${NC}"
  # The key is passed by path; clear the env var that would be read as the
  # key contents.
  (
    unset TAURI_SIGNING_PRIVATE_KEY
    export TAURI_SIGNING_PRIVATE_KEY_PASSWORD
    npm run --silent tauri -- signer sign --private-key-path "$UPDATER_KEY" "$DMG_PATH" >/dev/null
  )
  if [[ ! -s "$DMG_PATH.sig" ]]; then
    echo -e "${RED}Updater signature was not written.${NC}" >&2
    exit 1
  fi
  SIGNATURE=$(cat "$DMG_PATH.sig")
else
  SIGNATURE="DRY-RUN-UNSIGNED"
fi

# ---- Step 12: next.json ---------------------------------------------------
PUB_DATE=$(date -u +"%Y-%m-%dT%H:%M:%SZ")
SIZE=$(stat -f %z "$DMG_PATH")
SHA256=$(shasum -a 256 "$DMG_PATH" | awk '{print $1}')
DMG_URL="https://github.com/lucatescari/kimbo-terminal/releases/download/next/${DMG_NAME}"
NEXT_JSON="$OUT_DIR/next.json"
jq -n \
  --arg version "$VERSION" \
  --arg build_id "$BUILD_ID" \
  --arg pub_date "$PUB_DATE" \
  --arg url "$DMG_URL" \
  --argjson size "$SIZE" \
  --arg sha256 "$SHA256" \
  --arg signature "$SIGNATURE" \
  '{version: $version, build_id: $build_id, pub_date: $pub_date, url: $url,
    size: $size, sha256: $sha256, signature: $signature, min_macos: "13.0"}' > "$NEXT_JSON"
echo -e "  ${GREEN}Wrote:${NC} ${NEXT_JSON}"

# ---- Step 13: publish (real run only) -------------------------------------
if [[ "$DRY_RUN" -eq 1 ]]; then
  echo "Dry run: nothing was uploaded."
  echo "  App:      ${APP_PATH}"
  echo "  DMG:      ${DMG_PATH}"
  echo "  Manifest: ${NEXT_JSON}"
  exit 0
fi

TITLE="Kimbo Next (preview) v${VERSION} (${BUILD_ID})"
if [[ "$RELEASE_EXISTS" != "0" && "$RELEASE_EXISTS" != "1" ]]; then
  echo -e "${RED}Internal error: release state unknown, refusing to publish.${NC}" >&2
  exit 1
fi
if [[ "$RELEASE_EXISTS" -eq 0 ]]; then
  gh release create next --prerelease --title "$TITLE" \
    --target "$(git rev-parse HEAD)" \
    --notes "Rolling preview of Kimbo Next. Not for everyday use."
fi
gh release edit next --title "$TITLE"
gh release upload next "$DMG_PATH" --clobber
gh release upload next "$NEXT_JSON" --clobber
if OLD_ASSETS=$(gh release view next --json assets --jq '.assets[].name'); then
  while read -r old; do
    [[ "$old" =~ ^Kimbo-Next_.+_aarch64\.dmg$ && "$old" != "$DMG_NAME" ]] || continue
    if gh release delete-asset next "$old" --yes; then
      echo "  Removed old asset: $old"
    else
      echo -e "${YELLOW}Warning: could not delete old asset ${old}.${NC}" >&2
    fi
  done <<<"$OLD_ASSETS"
else
  echo -e "${YELLOW}Warning: could not list release assets, old DMGs were not pruned.${NC}" >&2
fi
echo -e "${GREEN}Published Kimbo Next ${VERSION} (${BUILD_ID}).${NC}"
