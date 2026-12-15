#!/usr/bin/env bash
# Fails when kimbo-next source calls anything that could write to today's
# Kimbo data (see src/data.rs), kimbo_workspace's profile writers included
# (they use dirs::config_dir). Usage: check-data-rule.sh [dir]
#
# Also, outside unit test modules (a top-level `#[cfg(test)] mod name {`
# block):
# - deleting, renaming or creating files (`std::fs::remove_file`,
#   `std::fs::remove_dir`, `fs::rename`, `File::create`) only in src/data.rs
#   (`DataPaths::write` and `DataPaths::remove_own`). Exempt: src/updater/
#   (its own download cache, ~/Library/Caches/com.kimbo.terminal.next) and
#   src/bench.rs (the `--bench` result file the caller names).
# - the network (`ureq::`) only in src/themes/catalog.rs. Exempt:
#   src/updater/ (the update feed and download).
set -euo pipefail
DIR=${1:-"$(cd "$(dirname "$0")" && pwd)/../src"}
if [ ! -d "$DIR" ]; then
  echo "check-data-rule: no such directory: $DIR" >&2
  exit 2
fi
DIR=${DIR%/}
PATTERN='AppConfig::save|AppConfig::load\(|AppConfig::config_dir|AppConfig::config_path|install_from_repo|JsonTheme::load_by_name|JsonTheme::list_available|Theme::load_by_name|Theme::all_available|dirs::config_dir|WorkspaceProfile|kimbo_workspace::profile|profiles_dir|list_profiles|bridge::write_|notify\.sock|\.claude/settings'
if grep -rnE --include='*.rs' "$PATTERN" "$DIR"; then
  echo "check-data-rule: forbidden call above; kimbo-next must write only through DataPaths" >&2
  exit 1
fi

FS_PATTERN='std::fs::remove_file|std::fs::remove_dir|fs::rename|File::create'
NET_PATTERN='ureq::'

# Prints `file:line:text` for each line of `file` that matches `pattern`,
# leaving out unit test modules: a top-level `#[cfg(test)]` followed by a
# `mod name {` line, up to its closing `}` at the start of a line.
production_hits() {
  awk -v pat="$2" -v file="$1" '
    skipping { if ($0 ~ /^}/) { skipping = 0 } ; next }
    held != "" {
      if ($0 ~ /^(pub(\([a-z]+\))? )?mod [A-Za-z_0-9]+ *\{/) { held = ""; skipping = 1; next }
      if (held_text ~ pat) { print file ":" held ":" held_text }
      held = ""
    }
    /^#\[cfg\(test\)\]/ { held = NR; held_text = $0; next }
    $0 ~ pat { print file ":" NR ":" $0 }
  ' "$1"
}

found=0
while IFS= read -r -d '' file; do
  rel=${file#"$DIR"/}
  case "$rel" in
    updater/*) continue ;;
  esac
  case "$rel" in
    data.rs | bench.rs) ;;
    *)
      hits=$(production_hits "$file" "$FS_PATTERN")
      if [ -n "$hits" ]; then
        echo "$hits"
        found=1
      fi
      ;;
  esac
  case "$rel" in
    themes/catalog.rs) ;;
    *)
      hits=$(production_hits "$file" "$NET_PATTERN")
      if [ -n "$hits" ]; then
        echo "$hits"
        found=1
      fi
      ;;
  esac
done < <(find "$DIR" -name '*.rs' -print0)
if [ "$found" -ne 0 ]; then
  echo "check-data-rule: file writes above belong in src/data.rs (DataPaths), network calls in src/themes/catalog.rs" >&2
  exit 1
fi
