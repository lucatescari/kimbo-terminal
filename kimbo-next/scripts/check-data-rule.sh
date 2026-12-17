#!/usr/bin/env bash
# Fails when kimbo-next source calls anything that could write Kimbo's
# data other than through DataPaths (see src/data.rs), kimbo_workspace's
# profile writers included (they use dirs::config_dir).
# Usage: check-data-rule.sh [src-dir]
#
# Also, outside unit test modules (a top-level `#[cfg(test)] mod name {`
# block):
# - writing, deleting, renaming, copying or creating files and folders
#   (`fs::write`, `fs::remove_file`, `fs::remove_dir(_all)`, `fs::rename`,
#   `fs::copy`, `fs::create_dir(_all)`, `fs::hard_link`,
#   `fs::set_permissions`, `File::create`, and an `OpenOptions::new()` or
#   `File::options()` chain with `.write(true`, `.create(true` or
#   `.append(true`, across lines) only in src/data.rs (`DataPaths::write`
#   and `DataPaths::remove`).
#   Exempt: src/updater/ (its own download cache,
#   ~/Library/Caches/com.kimbo.terminal, and src/updater/bundle_swap.rs,
#   which replaces the running app bundle with a verified update),
#   src/bench.rs (the `--bench` result file the caller names),
#   src/claude/notify_socket.rs (makes the socket's 0700 folder, sets the
#   socket 0600, removes its own stale or bound socket),
#   src/claude/claude_install.rs (Claude's settings.json merged
#   atomically, Kimbo's hook and statusLine scripts, the statusLine
#   backup in the data folder) and the single lines in EXEMPT_LINES below.
# - the network (`ureq::`) only in src/themes/catalog.rs. Exempt:
#   src/updater/ (the update feed and download).
# - binding a Unix socket (`UnixListener::bind`, `UnixDatagram::bind`)
#   only in src/claude/notify_socket.rs (the notify socket).
# - symbolic links (`fs::symlink`, `unix::fs::symlink`) and running the
#   helpers that write, delete or unpack (`Command::new` of osascript,
#   ln, rm or tar, by full path or bare name) nowhere, src/data.rs and
#   src/updater/ included, but for the lines in EXEMPT_PROC below.
#
# The shared paths (the notify socket, ~/.kimbo, Claude's settings.json
# and Kimbo's hook and status line scripts in ~/.claude) may be named
# only in the files that write them: SHARED_FILES below. That name check
# (src/ and build.rs next to it) is a tripwire for the obvious spellings
# only; the real confinement is the writer checks below (FS_PATTERN,
# OO_*, PROC_PATTERN), which allow writes only in named places.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
DIR=${1:-"$HERE/../src"}
if [ ! -d "$DIR" ]; then
  echo "check-data-rule: no such directory: $DIR" >&2
  exit 2
fi
DIR=${DIR%/}
PATTERN='AppConfig::save|AppConfig::load\(|AppConfig::config_dir|AppConfig::config_path|install_from_repo|JsonTheme::load_by_name|JsonTheme::list_available|Theme::load_by_name|Theme::all_available|dirs::config_dir|WorkspaceProfile|kimbo_workspace::profile|profiles_dir|list_profiles|bridge::write_|notify\.sock|\.claude/settings'
# The shared files, named any other way.
SHARED_PATTERN='(^|[^A-Za-z0-9_])\.kimbo(["/]|$)|settings\.json|kimbo-statusline\.sh|kimbo-notify\.sh|statusline-backup|resolve_socket_path|write_cache|\.sock"|"notify"'
# The files that may name them (relative to src/).
SHARED_FILES='^(claude/notify_socket\.rs|claude/claude_install\.rs|updater/bundle_swap\.rs):'
BUILD_RS="$DIR/../build.rs"
if { grep -rnE --include='*.rs' "$PATTERN|$SHARED_PATTERN" "$DIR" | sed "s|^$DIR/||" | grep -vE "$SHARED_FILES"; } ||
  { [ -f "$BUILD_RS" ] && grep -nHE "$PATTERN|$SHARED_PATTERN" "$BUILD_RS"; }; then
  echo "check-data-rule: forbidden call above; kimbo-next must write only through DataPaths, shared paths only in the files that write them" >&2
  exit 1
fi

FS_PATTERN='(^|[^A-Za-z0-9_])fs::(write|remove_file|remove_dir(_all)?|rename|copy|create_dir(_all)?|hard_link|set_permissions)([^A-Za-z0-9_]|$)|File::create'
# An OpenOptions chain that can write, matched over the lines up to the
# end of the statement.
OO_START='(OpenOptions::new|File::options)[(][)]'
OO_WRITE='[.](write|create|append)[(]true'
NET_PATTERN='ureq::'
# Binding a Unix socket (the shared notify socket's listener).
BIND_PATTERN='Unix(Listener|Datagram)::bind([^A-Za-z0-9_]|$)'
PROC_PATTERN='(^|[^A-Za-z0-9_])fs::symlink([^A-Za-z0-9_]|$)|Command::new[(]"(/usr/bin/|/bin/)?(osascript|ln|rm|tar)"'

# Named single-line exemptions, `file|ERE matched against the line`:
# - self_test.rs: `--self-test` writes its JSON report to the `--out` path
#   the caller names (like bench.rs), never into a Kimbo data folder.
# - term_view/mod.rs: `TerminalLaunch::isolated_sh` creates the temp HOME
#   its caller (a test or the benchmark) passes in.
# - cli.rs: the command line tool's link the user asks for (Settings >
#   Advanced > Install, decision C): the link folder made and the link
#   removed again (Uninstall), only when it is our own link.
EXEMPT_LINES=(
  'self_test.rs|std::fs::write\(&args\.out, bytes\)'
  'term_view/mod.rs|std::fs::create_dir_all\(&home\)'
  'cli.rs|let made = std::fs::create_dir_all\(link_dir\)'
  'cli.rs|CliStatus::Installed => match std::fs::remove_file\(&link\)'
)

# Named exemptions from PROC_PATTERN, `file|ERE matched against the line`:
# - cli.rs: the command line tool's link the user asks for (Install), and
#   the administrator install through osascript when /usr/local/bin is
#   not writable (macOS asks for the password).
# - updater/bundle_swap.rs: unpacking a verified update into a fresh
#   folder next to the running bundle.
EXEMPT_PROC=(
  'cli.rs|\.and_then\(\|\(\)\| std::os::unix::fs::symlink\(launcher, &link\)\)'
  'cli.rs|let output = std::process::Command::new\("/usr/bin/osascript"\)$'
  'updater/bundle_swap.rs|let out = std::process::Command::new\("/usr/bin/tar"\)$'
)

# Prints `file:line:text` for each line of `file` that matches `pattern`,
# leaving out unit test modules: a top-level `#[cfg(test)]` followed by a
# `mod name {` line, up to its closing `}` at the start of a line.
production_hits() {
  awk -v pat="$2" -v file="$1" -v oo_start="${3:-}" -v oo_write="${4:-}" '
    skipping { if ($0 ~ /^}/) { skipping = 0 } ; next }
    oo != "" {
      oo_text = oo_text " " $0
      if (oo_text ~ oo_write) { print file ":" oo ":" oo_first; oo = "" }
      else if ($0 ~ /[;{]/ || NR - oo > 12) { oo = "" }
    }
    oo_start != "" && $0 ~ oo_start {
      if ($0 ~ oo_write) { print file ":" NR ":" $0 }
      else if ($0 !~ /;/) { oo = NR; oo_first = $0; oo_text = $0 }
    }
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
  hits=$(production_hits "$file" "$PROC_PATTERN")
  for entry in "${EXEMPT_PROC[@]}"; do
    if [ "$rel" = "${entry%%|*}" ]; then
      hits=$(printf '%s\n' "$hits" | grep -vE "${entry#*|}" || true)
    fi
  done
  if [ -n "$hits" ]; then
    echo "$hits"
    found=1
  fi
  case "$rel" in
    updater/*) continue ;;
  esac
  case "$rel" in
    data.rs | bench.rs | claude/notify_socket.rs | claude/claude_install.rs) ;;
    *)
      hits=$(production_hits "$file" "$FS_PATTERN" "$OO_START" "$OO_WRITE")
      for entry in "${EXEMPT_LINES[@]}"; do
        if [ "$rel" = "${entry%%|*}" ]; then
          hits=$(printf '%s\n' "$hits" | grep -vE "${entry#*|}" || true)
        fi
      done
      if [ -n "$hits" ]; then
        echo "$hits"
        found=1
      fi
      ;;
  esac
  case "$rel" in
    claude/notify_socket.rs) ;;
    *)
      hits=$(production_hits "$file" "$BIND_PATTERN")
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
  echo "check-data-rule: file writes above belong in src/data.rs (DataPaths), network calls in src/themes/catalog.rs, socket binds in src/claude/notify_socket.rs; links and write helpers only on the named lines" >&2
  exit 1
fi
