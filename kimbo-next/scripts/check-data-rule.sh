#!/usr/bin/env bash
# Fails when kimbo-next source calls anything that could write to today's
# Kimbo data (see src/data.rs), kimbo_workspace's profile writers included
# (they use dirs::config_dir). Usage: check-data-rule.sh [dir]
#
# Also, outside unit test modules (a top-level `#[cfg(test)] mod name {`
# block):
# - writing, deleting, renaming, copying or creating files and folders
#   (`fs::write`, `fs::remove_file`, `fs::remove_dir(_all)`, `fs::rename`,
#   `fs::copy`, `fs::create_dir(_all)`, `fs::hard_link`,
#   `fs::set_permissions`, `File::create`, and an `OpenOptions::new()` or
#   `File::options()` chain with `.write(true`, `.create(true` or
#   `.append(true`, across lines) only in src/data.rs (`DataPaths::write` and `DataPaths::remove_own`).
#   Exempt: src/updater/ (its own download cache,
#   ~/Library/Caches/com.kimbo.terminal.next, or com.kimbo.terminal in the
#   crossover build), src/bench.rs (the `--bench`
#   result file the caller names), src/crossover/bundle_swap.rs (replaces
#   the running app bundle with a verified update; crossover build only,
#   which the preview release never builds), src/crossover/notify_socket.rs
#   (makes the socket's 0700 folder, sets the socket 0600, removes its own
#   stale or bound socket; crossover build only),
#   src/crossover/claude_install.rs (Claude's settings.json merged
#   atomically, Kimbo's hook and statusLine scripts, the statusLine
#   backup in the own folder; crossover build only) and the single lines
#   in EXEMPT_LINES below.
# - the network (`ureq::`) only in src/themes/catalog.rs. Exempt:
#   src/updater/ (the update feed and download).
# - binding a Unix socket (`UnixListener::bind`, `UnixDatagram::bind`)
#   only in src/crossover/notify_socket.rs (today's notify socket).
# - symbolic links (`fs::symlink`, `unix::fs::symlink`) and running the
#   helpers that write, delete or unpack (`Command::new` of osascript,
#   ln, rm or tar, by full path or bare name) nowhere, src/data.rs,
#   src/updater/ and src/crossover/ included, but for the lines in
#   EXEMPT_PROC below.
#
# The crossover gate (decision C as amended): the shared paths (today's
# notify socket, ~/.kimbo, Claude's settings.json and Kimbo's hook and
# status line scripts in ~/.claude) may be named only in src/crossover/,
# which is compiled only with `--features crossover`. That name check
# (src/ and build.rs next to it) is a tripwire for the obvious spellings
# only; the real confinement is the writer checks below (FS_PATTERN,
# OO_*, PROC_PATTERN), which allow writes only in named places. Also:
# - outside src/crossover/, every non-comment line naming `crossover::`
#   carries `#[cfg(feature = "crossover")]` itself or on the line above;
# - src/crossover/mod.rs exists only with `pub mod crossover;` right
#   after `#[cfg(feature = "crossover")]` in src/lib.rs, and lib.rs
#   declares the module no other way;
# - the preview release script (the second argument, default
#   ../../scripts/release-next.sh) must exist, and outside comment lines
#   never names `crossover`, `--all-features`, `--features`, `-F`,
#   `CARGO_FEATURE_` or `RUSTFLAGS`;
# - the preview release script calls bundle-app.sh at least once, and
#   every call passes exactly four arguments (no helper folder);
# - Cargo.toml next to src/ (when present) never lists `crossover` in
#   its `default` features.
#
# Usage: check-data-rule.sh [src-dir] [release-script]
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
DIR=${1:-"$HERE/../src"}
RELEASE=${2:-"$HERE/../../scripts/release-next.sh"}
if [ ! -d "$DIR" ]; then
  echo "check-data-rule: no such directory: $DIR" >&2
  exit 2
fi
DIR=${DIR%/}
PATTERN='AppConfig::save|AppConfig::load\(|AppConfig::config_dir|AppConfig::config_path|install_from_repo|JsonTheme::load_by_name|JsonTheme::list_available|Theme::load_by_name|Theme::all_available|dirs::config_dir|WorkspaceProfile|kimbo_workspace::profile|profiles_dir|list_profiles|bridge::write_|notify\.sock|\.claude/settings'
# Today's shared files, named any other way (crossover only).
SHARED_PATTERN='(^|[^A-Za-z0-9_])\.kimbo(["/]|$)|settings\.json|kimbo-statusline\.sh|kimbo-notify\.sh|statusline-backup|resolve_socket_path|write_cache|\.sock"|"notify"'
BUILD_RS="$DIR/../build.rs"
if { grep -rnE --include='*.rs' "$PATTERN|$SHARED_PATTERN" "$DIR" | grep -v "^$DIR/crossover/"; } ||
  { [ -f "$BUILD_RS" ] && grep -nHE "$PATTERN|$SHARED_PATTERN" "$BUILD_RS"; }; then
  echo "check-data-rule: forbidden call above; kimbo-next must write only through DataPaths, shared paths only in src/crossover/" >&2
  exit 1
fi

gate=0
# A use of the crossover module outside it needs its cfg line.
CFG_LINE='#[cfg(feature = "crossover")]'
while IFS= read -r -d '' file; do
  rel=${file#"$DIR"/}
  case "$rel" in crossover/*) continue ;; esac
  hits=$(awk -v cfg="$CFG_LINE" -v file="$rel" '
    function trim(t) { sub(/^[ \t]+/, "", t); sub(/[ \t]+$/, "", t); return t }
    $0 ~ /crossover::/ && trim($0) !~ /^\/\// {
      if (index($0, cfg) == 0 && trim(prev) != cfg) { print file ":" NR ":" $0 }
    }
    { prev = $0 }
  ' "$file")
  if [ -n "$hits" ]; then
    echo "$hits"
    gate=1
  fi
done < <(find "$DIR" -name '*.rs' -print0)
if [ "$gate" -ne 0 ]; then
  echo "check-data-rule: crossover:: above without $CFG_LINE on it or the line before" >&2
fi

# The module only behind its cfg line in lib.rs.
LIB="$DIR/lib.rs"
decl=0
if [ -f "$LIB" ]; then
  decl=$(awk -v cfg="$CFG_LINE" '
    function trim(t) { sub(/^[ \t]+/, "", t); sub(/[ \t]+$/, "", t); return t }
    trim($0) ~ /^(pub(\([a-z]+\))? )?mod crossover( |;|\{)/ || trim($0) ~ /[ \]](pub(\([a-z]+\))? )?mod crossover( |;|\{)/ {
      ok = (trim($0) == cfg " pub mod crossover;") || (trim($0) == "pub mod crossover;" && trim(prev) == cfg)
      if (ok) good++; else bad++
    }
    { prev = $0 }
    END { if (bad > 0) print "bad"; else if (good > 0) print "ok"; else print "none" }
  ' "$LIB")
else
  decl=none
fi
if [ "$decl" = "bad" ]; then
  echo "check-data-rule: src/lib.rs declares the crossover module without $CFG_LINE on the line before" >&2
  gate=1
elif [ -e "$DIR/crossover/mod.rs" ] && [ "$decl" != "ok" ]; then
  echo "check-data-rule: src/crossover/mod.rs needs $CFG_LINE then pub mod crossover; in src/lib.rs" >&2
  gate=1
fi

# The preview release never builds the crossover feature, nor any other
# feature: fails closed when the script is missing. Comment lines are
# left out.
RELEASE_PATTERN='crossover|--all-features|--features|(^|[[:space:]])-F([[:space:]=]|$)|CARGO_FEATURE_|RUSTFLAGS'
if [ ! -f "$RELEASE" ]; then
  echo "check-data-rule: no release script at $RELEASE; cannot check that it never builds crossover" >&2
  gate=1
elif grep -nE "$RELEASE_PATTERN" "$RELEASE" | grep -vE '^[0-9]+:[[:space:]]*#'; then
  echo "check-data-rule: $RELEASE enables a feature (or names crossover); the preview release builds the default features only" >&2
  gate=1
fi

# The preview release bundles without the helper folder: every
# bundle-app.sh call (comment lines left out, `\` continuations joined)
# passes exactly four arguments, and there is at least one (fail closed).
if [ -f "$RELEASE" ]; then
  bundle_calls=$(awk -v q="'" '
    BEGIN { word = "^(\"[^\"]*\"|" q "[^" q "]*" q "|[^ \t\"" q ");|&]+)+" }
    {
      line = buf $0; buf = ""
      if (line ~ /\\$/) { buf = substr(line, 1, length(line) - 1) " "; next }
      t = line; sub(/^[ \t]+/, "", t)
      if (t ~ /^#/) next
      at = index(line, "bundle-app.sh")
      if (at == 0) next
      rest = substr(line, at + length("bundle-app.sh"))
      sub("^[\"" q "]", "", rest)
      n = 0
      while (1) {
        sub(/^[ \t]+/, "", rest)
        if (rest == "" || rest ~ /^[);|&#]/) break
        if (!match(rest, word)) break
        n++
        rest = substr(rest, RLENGTH + 1)
      }
      print NR ":" n
    }
  ' "$RELEASE")
  if [ -z "$bundle_calls" ]; then
    echo "check-data-rule: no bundle-app.sh call in $RELEASE; cannot check that it bundles without the helpers" >&2
    gate=1
  elif printf '%s\n' "$bundle_calls" | grep -vE ':4$'; then
    echo "check-data-rule: $RELEASE calls bundle-app.sh with other than four arguments (line:count above); the preview bundles without the helper folder" >&2
    gate=1
  fi
fi

# Cargo.toml never turns crossover on by default.
MANIFEST="$DIR/../Cargo.toml"
if [ -f "$MANIFEST" ]; then
  default_hit=$(awk '
    /^[[:space:]]*\[/ { features = ($0 ~ /^[[:space:]]*\[features\][[:space:]]*$/); indefault = 0 }
    features && $0 ~ /^[[:space:]]*default[[:space:]]*=/ { indefault = 1 }
    indefault {
      line = $0; sub(/#.*/, "", line)
      if (line ~ /crossover/) { print NR ":" $0 }
      if (line ~ /\]/) { indefault = 0 }
    }
  ' "$MANIFEST")
  if [ -n "$default_hit" ]; then
    echo "$default_hit"
    echo "check-data-rule: $MANIFEST turns crossover on by default" >&2
    gate=1
  fi
fi
if [ "$gate" -ne 0 ]; then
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
# - crossover/bundle_swap.rs: unpacking a verified update into a fresh
#   folder next to the running bundle (crossover build only).
EXEMPT_PROC=(
  'cli.rs|\.and_then\(\|\(\)\| std::os::unix::fs::symlink\(launcher, &link\)\)'
  'cli.rs|let output = std::process::Command::new\("/usr/bin/osascript"\)$'
  'crossover/bundle_swap.rs|let out = std::process::Command::new\("/usr/bin/tar"\)$'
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
    data.rs | bench.rs | crossover/bundle_swap.rs | crossover/notify_socket.rs | crossover/claude_install.rs) ;;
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
    crossover/notify_socket.rs) ;;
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
  echo "check-data-rule: file writes above belong in src/data.rs (DataPaths), network calls in src/themes/catalog.rs, socket binds in src/crossover/notify_socket.rs; links and write helpers only on the named lines" >&2
  exit 1
fi
