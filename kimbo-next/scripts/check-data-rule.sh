#!/usr/bin/env bash
# Fails when kimbo-next source calls anything that could write to today's
# Kimbo data (see src/data.rs), kimbo_workspace's profile writers included
# (they use dirs::config_dir). Usage: check-data-rule.sh [dir]
set -euo pipefail
DIR=${1:-"$(cd "$(dirname "$0")" && pwd)/../src"}
if [ ! -d "$DIR" ]; then
  echo "check-data-rule: no such directory: $DIR" >&2
  exit 2
fi
PATTERN='AppConfig::save|AppConfig::load\(|AppConfig::config_dir|AppConfig::config_path|install_from_repo|JsonTheme::load_by_name|JsonTheme::list_available|Theme::load_by_name|Theme::all_available|dirs::config_dir|WorkspaceProfile|kimbo_workspace::profile|profiles_dir|list_profiles|bridge::write_|notify\.sock|\.claude/settings'
if grep -rnE --include='*.rs' "$PATTERN" "$DIR"; then
  echo "check-data-rule: forbidden call above; kimbo-next must write only through DataPaths" >&2
  exit 1
fi
