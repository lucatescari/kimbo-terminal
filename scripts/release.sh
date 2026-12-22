#!/bin/bash
set -euo pipefail

# Kimbo release script: builds, signs and notarizes Kimbo and publishes it
# to one of the two update channels.
#
# Usage: ./scripts/release.sh unstable|stable [--dry-run] [--out <dir>]
#
#   unstable  <base>-unstable.N to the rolling `unstable` pre-release. N
#             continues the channel when it already serves this base,
#             else 1.
#   stable    <base> as a new release tagged v<base>, marked latest, so
#             releases/latest/download/latest.json (read by every Kimbo on
#             the stable channel, Kimbo 1 included) points at it. Built
#             from the commit the live unstable build came from, it takes
#             that build's base (the unstable build is promoted). When it
#             is newer than what the unstable channel serves, the unstable
#             manifest points at it too, so nobody on unstable is left
#             behind. The notes are CHANGELOG.md's `## Unreleased` section.
#
# <base> is the workspace version in Cargo.toml (KIMBO_BASE overrides).
#
# What it makes, in <out> (default target/release-bundle):
#   Kimbo.app                              com.kimbo.terminal
#   Kimbo.app.tar.gz + .sig                the updater artifact and its
#                                          minisign signature
#   Kimbo_<v>_aarch64.app.tar.gz           the same tarball, under the name
#                                          latest.json points at
#   Kimbo_<v>_aarch64.dmg                  the installer
#   latest.json                            the update manifest
#   release-notes.md                       (stable) the release's notes
#
# --dry-run builds and checks everything and publishes nothing: no gh, no
# Apple notary, no upload, no .env. The app is signed ad hoc and the
# tarball with a throwaway key made for the run, so the artifact layout
# and the signature format are real, the trust is not.
#
# Never re-emits or goes below a live version: the updaters ignore a
# version that is not newer, so such a publish would reach nobody.
#
# Updater signing: tools/sign-update with the minisign key whose public
# half is packaging/updater.pub (compiled into the app). The key is
# KIMBO_UPDATER_KEY (a path, or the key itself), else
# ~/.tauri/kimbo_updater.key, unlocked by KIMBO_UPDATER_KEY_PASSWORD. The
# older names TAURI_SIGNING_PRIVATE_KEY(_PASSWORD) still work. See
# .env.example.
#
# Environment: KIMBO_ALLOW_DIRTY=1 (dry runs only), KIMBO_SKIP_AUDIT=1,
# KIMBO_SKIP_GATES=1 (no fmt, clippy or tests), KIMBO_BASE, and for tests
# with --dry-run only KIMBO_MANIFEST_URL and KIMBO_STABLE_MANIFEST_URL
# (the two channels' manifests, file:// allowed).
#
# Gates: fmt, clippy, the lib tests, the windowless tests/system_writes.rs
# and data_rule_script.rs, and the data rule. The test targets that open
# windows are NOT run. Run one release at a time.

RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
CYAN='\033[0;36m'
NC='\033[0m'

usage() { echo "usage: $0 unstable|stable [--dry-run] [--out <dir>]" >&2; exit 2; }

CHANNEL="${1:-}"
case "$CHANNEL" in
  unstable|stable) shift ;;
  *) usage ;;
esac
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
OUT_DIR="${OUT_ARG:-$REPO_ROOT/target/release-bundle}"
SIGN_IDENTITY="44182A302783F4D0ACA0888C54E6CAFC89709828"
REPO_URL="https://github.com/lucatescari/kimbo-terminal"
MANIFEST_URL="${KIMBO_MANIFEST_URL:-$REPO_URL/releases/download/unstable/latest.json}"
STABLE_MANIFEST_URL="${KIMBO_STABLE_MANIFEST_URL:-$REPO_URL/releases/latest/download/latest.json}"
# The workspace version, `version = "X.Y.Z"` under [workspace.package].
CARGO_VERSION=$(awk '/^\[workspace.package\]/{w=1;next} /^\[/{w=0} w && /^version *=/{gsub(/[" ]/,"",$0); sub(/version=/,""); print; exit}' Cargo.toml)
BASE="${KIMBO_BASE:-$CARGO_VERSION}"
# The updater public key compiled into the app (src/updater/mod.rs), the
# key every Kimbo since 1.0 verifies updates with.
PUBKEY_FILE="$REPO_ROOT/packaging/updater.pub"

if [[ ( -n "${KIMBO_MANIFEST_URL:-}" || -n "${KIMBO_STABLE_MANIFEST_URL:-}" ) && "$DRY_RUN" -eq 0 ]]; then
  echo -e "${RED}KIMBO_MANIFEST_URL and KIMBO_STABLE_MANIFEST_URL are only allowed with --dry-run.${NC}" >&2
  exit 1
fi
if ! [[ "$BASE" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo -e "${RED}The base version must look like 2.0.0, got: ${BASE} (Cargo.toml or KIMBO_BASE)${NC}" >&2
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
# Plain shell variables from here on, also when the caller exported them: no
# build script, test or tool below needs the updater key. Step 10 hands the
# password to the signer alone.
export -n KIMBO_UPDATER_KEY KIMBO_UPDATER_KEY_PASSWORD \
  TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD

TMP=$(mktemp -d -t kimbo-release)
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
  UPDATER_KEY="${KIMBO_UPDATER_KEY:-${TAURI_SIGNING_PRIVATE_KEY:-}}"
  UPDATER_KEY_PASSWORD="${KIMBO_UPDATER_KEY_PASSWORD:-${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}}"
  if [[ -z "$UPDATER_KEY" && -f "${HOME}/.tauri/kimbo_updater.key" ]]; then
    UPDATER_KEY="${HOME}/.tauri/kimbo_updater.key"
  fi
  if [[ -n "$UPDATER_KEY" && ! -f "$UPDATER_KEY" && "$UPDATER_KEY" != /* ]]; then
    # Raw key contents rather than a path: a private file in $TMP, never
    # printed.
    ( umask 077; printf '%s' "$UPDATER_KEY" > "$TMP/updater.key" )
    UPDATER_KEY="$TMP/updater.key"
  fi
  if [[ -z "$UPDATER_KEY" || ! -f "$UPDATER_KEY" ]]; then
    MISSING+=("updater signing key (KIMBO_UPDATER_KEY or ~/.tauri/kimbo_updater.key)")
  elif [[ -z "$UPDATER_KEY_PASSWORD" ]]; then
    MISSING+=("KIMBO_UPDATER_KEY_PASSWORD")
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
  cargo audit
fi

# ---- Step 3: gates (windowless only) -------------------------------------
if [[ "${KIMBO_SKIP_GATES:-}" == "1" ]]; then
  echo -e "${YELLOW}Skipping gates (KIMBO_SKIP_GATES=1).${NC}"
else
echo -e "${CYAN}Running gates...${NC}"
(
  cargo fmt --all --check
  # --locked: exactly the dependencies Cargo.lock names, or an error.
  cargo clippy --locked --workspace --all-targets -- -D warnings
  cargo test --locked --lib
  # Both run on gpui's headless test platform or as plain processes: no
  # window opens. The GUI targets are left out on purpose.
  cargo test --locked --test system_writes --test data_rule_script
  scripts/check-data-rule.sh
)
fi

# ---- Step 4: version ------------------------------------------------------
# fetch_manifest <url> <out>: writes the manifest to <out> and prints its
# version, or nothing when there is none (404). Fails on anything else.
fetch_manifest() {
  local url="$1" out="$2" code
  if [[ "$url" == file://* ]]; then
    if [[ -r "${url#file://}" ]]; then cp "${url#file://}" "$out"; code=200; else code=404; fi
  else
    code=$(curl -sS -L -o "$out" -w '%{http_code}' "$url") || {
      echo -e "${RED}Could not reach ${url}. Refusing to guess a version.${NC}" >&2
      return 1
    }
  fi
  case "$code" in
    200) jq -r '.version // empty' "$out" ;;
    404) ;;
    *) echo -e "${RED}Unexpected HTTP ${code} from ${url}.${NC}" >&2; return 1 ;;
  esac
}
# newer <a> <b>: whether version a sorts above b (X.Y.Z, a pre-release
# such as X.Y.Z-unstable.N below its X.Y.Z).
newer() {
  local a="$1" b="$2" ac="${1%%-*}" bc="${2%%-*}"
  [[ "$a" == "$b" ]] && return 1
  if [[ "$ac" == "$bc" ]]; then
    # Same core: a release beats a pre-release; two pre-releases by N.
    [[ "$a" == "$ac" ]] && return 0
    [[ "$b" == "$bc" ]] && return 1
    [[ "$(printf '%s\n%s\n' "${a#*-}" "${b#*-}" | sort -V | tail -1)" == "${a#*-}" ]]
    return
  fi
  [[ "$(printf '%s\n%s\n' "$ac" "$bc" | sort -V | tail -1)" == "$ac" ]]
}

echo -e "${CYAN}Reading the update channels...${NC}"
PREV=$(fetch_manifest "$MANIFEST_URL" "$TMP/current.json")
PREV_BUILD=""
[[ -n "$PREV" ]] && PREV_BUILD=$(jq -r '.build_id // empty' "$TMP/current.json")

if [[ "$CHANNEL" == "unstable" ]]; then
  N=1
  if [[ "$PREV" =~ ^([0-9]+\.[0-9]+\.[0-9]+)-unstable\.([0-9]+)$ && "${BASH_REMATCH[1]}" == "$BASE" ]]; then
    N=$((BASH_REMATCH[2] + 1))
  fi
  VERSION="${BASE}-unstable.${N}"
  if [[ -n "$PREV" ]] && ! newer "$VERSION" "$PREV"; then
    echo -e "${RED}The unstable channel serves ${PREV}, not below ${VERSION}. Raise the version in Cargo.toml (or KIMBO_BASE).${NC}" >&2
    exit 1
  fi
  echo "Unstable channel now: ${PREV:-nothing published}"
  CHANNEL_TAG="unstable"
else
  STABLE_PREV=$(fetch_manifest "$STABLE_MANIFEST_URL" "$TMP/stable.json")
  VERSION="$BASE"
  # Promotion: the commit the live unstable build came from.
  if [[ -n "$PREV_BUILD" && "$PREV_BUILD" == "$BUILD_ID" && "$PREV" =~ ^([0-9]+\.[0-9]+\.[0-9]+)-unstable\.[0-9]+$ ]]; then
    VERSION="${BASH_REMATCH[1]}"
    echo "Promoting the unstable build ${PREV} (${PREV_BUILD}) to ${VERSION}."
  fi
  if [[ -n "$STABLE_PREV" ]] && ! newer "$VERSION" "$STABLE_PREV"; then
    echo -e "${RED}The stable channel serves ${STABLE_PREV}, not below ${VERSION}. Raise the version in Cargo.toml (or KIMBO_BASE).${NC}" >&2
    exit 1
  fi
  CHANNEL_TAG="v${VERSION}"
  if git rev-parse -q --verify "refs/tags/${CHANNEL_TAG}" >/dev/null ||
    { [[ "$DRY_RUN" -eq 0 ]] && git ls-remote --exit-code --tags origin "refs/tags/${CHANNEL_TAG}" >/dev/null 2>&1; }; then
    echo -e "${RED}Tag ${CHANNEL_TAG} exists already. Refusing to reuse it.${NC}" >&2
    exit 1
  fi
  # The release notes: CHANGELOG.md's `## Unreleased` section.
  NOTES_FILE="$TMP/release-notes.md"
  awk '/^## /{if(f)exit} /^## Unreleased/{f=1;next} f' CHANGELOG.md | sed -e '/./,$!d' > "$NOTES_FILE"
  if [[ ! -s "$NOTES_FILE" ]]; then
    echo -e "${RED}CHANGELOG.md has no '## Unreleased' notes for ${VERSION}.${NC}" >&2
    exit 1
  fi
  echo "Stable channel now:   ${STABLE_PREV:-nothing published}"
  echo "Unstable channel now: ${PREV:-nothing published}"
fi
echo "This release:         ${VERSION} (${BUILD_ID}) on the ${CHANNEL} channel"
if [[ "$DRY_RUN" -eq 1 ]]; then
  PROMPT="Build Kimbo ${VERSION} (${BUILD_ID}) without publishing? [y/N] "
else
  PROMPT="Publish Kimbo ${VERSION} (${BUILD_ID}) to the $(tr a-z A-Z <<<"$CHANNEL") channel? [y/N] "
fi
read -r -p "$PROMPT" ANSWER || ANSWER=""
if [[ "$ANSWER" != "y" ]]; then
  echo "Cancelled."
  exit 0
fi

# ---- Step 5: build --------------------------------------------------------
echo -e "${CYAN}Building Kimbo, its Claude helpers and the signer...${NC}"
cargo build --locked --release -p kimbo -p kimbo-claude-statusline -p kimbo-claude-notify -p sign-update
SIDECARS="$TMP/sidecars"
mkdir -p "$SIDECARS"
cp "$REPO_ROOT/target/release/kimbo-claude-statusline" "$REPO_ROOT/target/release/kimbo-claude-notify" "$SIDECARS/"
cp "$REPO_ROOT/target/release/kimbo" "$TMP/kimbo"
SIGNER="$REPO_ROOT/target/release/sign-update"

# ---- Step 6: bundle -------------------------------------------------------
mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
APP_PATH=$("$REPO_ROOT/scripts/bundle-app.sh" "$TMP/kimbo" "$VERSION" "$BUILD_ID" "$OUT_DIR" "$SIDECARS")
if [[ "$APP_PATH" != "$OUT_DIR/Kimbo.app" ]]; then
  echo -e "${RED}Expected ${OUT_DIR}/Kimbo.app, got ${APP_PATH}.${NC}" >&2
  exit 1
fi
echo -e "  ${GREEN}Bundled:${NC} ${APP_PATH}"

# The identity the updater checks.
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

# Nothing since step 1 may have changed the source this build is named after.
if [[ "$DRY_RUN" -eq 0 && -n "$(git status --porcelain)" ]]; then
  echo -e "${RED}The working tree changed during the build. Not signing:${NC}" >&2
  git status --short >&2
  exit 1
fi

echo -e "${CYAN}Signing...${NC}"
for helper in kimbo-claude-notify kimbo-claude-statusline; do
  sign_file "$APP_PATH/Contents/MacOS/$helper"
done
sign_file "$APP_PATH" "$REPO_ROOT/packaging/entitlements.plist"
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
# extended attribute entries: the updater wants one .app in the archive,
# and Kimbo 1's updater strips the first path component of every entry.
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
# minisign, the trusted comment binding the file name and the version,
# which the updater compares with latest.json's version.
if [[ "$DRY_RUN" -eq 1 ]]; then
  # A throwaway key for this run only: the format is real, the trust is not.
  "$SIGNER" generate "$TMP/dry-run.key" dry-run
  UPDATER_KEY="$TMP/dry-run.key"
  UPDATER_KEY_PASSWORD="dry-run"
  PUBKEY_FILE="$TMP/dry-run.key.pub"
  cp "$PUBKEY_FILE" "$OUT_DIR/dry-run.key.pub"
fi
echo -e "${CYAN}Signing the tarball for the updater...${NC}"
KIMBO_UPDATER_KEY_PASSWORD="$UPDATER_KEY_PASSWORD" \
  "$SIGNER" sign "$UPDATER_KEY" "$TARBALL" "$VERSION"
if [[ ! -s "$TARBALL.sig" ]]; then
  echo -e "${RED}Updater signature was not written.${NC}" >&2
  exit 1
fi
# Checked the way the app checks it, with the key the app trusts.
TRUSTED=$("$SIGNER" verify "$PUBKEY_FILE" "$TARBALL") || {
  echo -e "${RED}The tarball's signature does not verify with ${PUBKEY_FILE}.${NC}" >&2
  exit 1
}
if [[ "$TRUSTED" != *$'\tversion:'"$VERSION" ]]; then
  echo -e "${RED}The signature does not bind version ${VERSION}: ${TRUSTED}${NC}" >&2
  exit 1
fi
echo "  Signed and verified with $(basename "$PUBKEY_FILE")"

# ---- Step 11: DMG -----------------------------------------------------------
DMG_NAME="Kimbo_${VERSION}_aarch64.dmg"
DMG_PATH="$OUT_DIR/$DMG_NAME"
DMG_STAGE=$(mktemp -d -t kimbo-dmg-stage)
cp -R "$APP_PATH" "$DMG_STAGE/"
rm -f "$DMG_PATH"
DMG_ARGS=()
# A dry run never asks Finder to lay the window out (no window opens).
[[ "$DRY_RUN" -eq 1 ]] && DMG_ARGS+=(--skip-jenkins)
echo -e "${CYAN}Bundling DMG...${NC}"
scripts/dmg/bundle_dmg.sh \
  --volname "Kimbo" \
  --volicon "$REPO_ROOT/packaging/Kimbo.icns" \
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

# ---- Step 12: latest.json ---------------------------------------------------
RENAMED_TARBALL="$OUT_DIR/Kimbo_${VERSION}_aarch64.app.tar.gz"
cp "$TARBALL" "$RENAMED_TARBALL"
TARBALL_URL="$REPO_URL/releases/download/$CHANNEL_TAG/Kimbo_${VERSION}_aarch64.app.tar.gz"
LATEST_JSON="$OUT_DIR/latest.json"
jq -n \
  --arg version "$VERSION" \
  --arg build_id "$BUILD_ID" \
  --arg notes "Kimbo v${VERSION} (${BUILD_ID}). What changed: ${REPO_URL}/blob/main/CHANGELOG.md" \
  --arg pub_date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg sig "$(cat "$TARBALL.sig")" \
  --arg url "$TARBALL_URL" \
  '{version:$version, build_id:$build_id, notes:$notes, pub_date:$pub_date,
    platforms:{"darwin-aarch64":{signature:$sig, url:$url}}}' > "$LATEST_JSON"
echo -e "  ${GREEN}Wrote:${NC} ${LATEST_JSON}"

# ---- Step 13: publish (real run only) -------------------------------------
if [[ "$CHANNEL" == "stable" ]]; then
  cp "$NOTES_FILE" "$OUT_DIR/release-notes.md"
fi
if [[ "$DRY_RUN" -eq 1 ]]; then
  echo "Dry run: nothing was uploaded."
  echo "  App:      ${APP_PATH}"
  echo "  Tarball:  ${RENAMED_TARBALL} (+ ${TARBALL}.sig)"
  echo "  DMG:      ${DMG_PATH}"
  echo "  Manifest: ${LATEST_JSON}"
  [[ "$CHANNEL" == "stable" ]] && echo "  Notes:    ${OUT_DIR}/release-notes.md"
  exit 0
fi

if [[ "$CHANNEL" == "stable" ]]; then
  # A new release for this version, marked latest, the binaries with it
  # and latest.json last: the manifest never points at a missing asset.
  if [[ "$TARBALL_URL" != *"/releases/download/v${VERSION}/"* ]]; then
    echo -e "${RED}Refusing: the manifest does not point at the v${VERSION} release.${NC}" >&2
    exit 1
  fi
  gh release create "$CHANNEL_TAG" --target "$(git rev-parse HEAD)" --latest \
    --title "Kimbo v${VERSION}" --notes-file "$NOTES_FILE" \
    "$DMG_PATH" "$RENAMED_TARBALL"
  gh release upload "$CHANNEL_TAG" "$LATEST_JSON"
  # GitHub's latest/download redirect now leads to this version.
  for _ in 1 2 3 4 5 6; do
    LIVE=$(fetch_manifest "$STABLE_MANIFEST_URL" "$TMP/live.json" || true)
    [[ "$LIVE" == "$VERSION" ]] && break
    sleep 10
  done
  if [[ "$LIVE" != "$VERSION" ]]; then
    echo -e "${YELLOW}The stable manifest still says ${LIVE:-nothing}. Check ${STABLE_MANIFEST_URL} in a minute.${NC}" >&2
  fi
  # Nobody on unstable is left on an older build.
  if [[ -z "$PREV" ]] || newer "$VERSION" "$PREV"; then
    if gh release view unstable >/dev/null 2>&1 &&
      [[ "$(gh release view unstable --json isPrerelease -q .isPrerelease)" == "true" ]]; then
      gh release upload unstable "$LATEST_JSON" --clobber
      gh release edit unstable --prerelease --title "Kimbo (unstable) v${VERSION} (${BUILD_ID})" \
        --notes "The unstable channel follows the stable release v${VERSION} until the next unstable build."
      echo "  The unstable channel now offers ${VERSION} too."
    fi
  fi
  echo -e "${GREEN}Kimbo ${VERSION} (${BUILD_ID}) published to the stable channel.${NC}"
  echo -e "View: ${CYAN}$(gh release view "$CHANNEL_TAG" --json url -q .url)${NC}"
  echo "Next: rename '## Unreleased' in CHANGELOG.md to '## ${VERSION} · $(date +%Y-%m-%d)' and raise the version in Cargo.toml."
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
    "Kimbo unstable build v${VERSION} ($(date -u +%Y-%m-%d))." \
    "Build \`${BUILD_ID}\`, the commit this build was compiled from." \
    "What changed: https://github.com/lucatescari/kimbo-terminal/blob/main/CHANGELOG.md")"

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
