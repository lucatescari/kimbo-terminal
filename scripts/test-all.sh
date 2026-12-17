#!/usr/bin/env bash
# Run every kimbo test target one after another and print one summary.
#
# `cargo test` alone hides the suites that use their own runner
# (harness = false) behind its "test result" lines, and running GUI suites in
# parallel makes them steal focus from each other. This runs the gates, the
# library tests, kimbo-vt, and each tests/*.rs target in turn, then prints
# PASS or FAIL per target. Exit code is non-zero if anything failed.
#
# Usage: scripts/test-all.sh
#   Logs for failed targets are kept in $TMPDIR/kimbo-test-all/.
set -u
cd "$(dirname "$0")/.."

logdir="${TMPDIR:-/tmp}/kimbo-test-all"
rm -rf "$logdir" && mkdir -p "$logdir"
results=()
failed=0

run() {
  local name="$1"; shift
  local log="$logdir/$name.log"
  local start=$SECONDS
  if "$@" >"$log" 2>&1; then
    results+=("PASS  $name ($((SECONDS - start)) s)")
    rm -f "$log"
  else
    results+=("FAIL  $name ($((SECONDS - start)) s)  log: $log")
    failed=1
  fi
  printf '%s\n' "${results[${#results[@]}-1]}"
}

run fmt cargo fmt --all --check
run clippy cargo clippy --workspace --all-targets -- -D warnings
run clippy-alacritty cargo clippy --all-targets --features engine-alacritty -- -D warnings
run data-rule ./scripts/check-data-rule.sh
run data-rule-test ./scripts/check-data-rule-test.sh
run lib cargo test --lib
run lib-alacritty cargo test --lib --features engine-alacritty
run crates cargo test -p kimbo-vt -p kimbo-config -p kimbo-terminal -p kimbo-workspace -p kimbo-claude-statusline -p kimbo-claude-notify -p vt-record -p sign-update
for file in tests/*.rs; do
  name="$(basename "$file" .rs)"
  run "test:$name" cargo test --test "$name"
done
run "test:engine_alacritty+feature" cargo test --test engine_alacritty --features engine-alacritty

echo
echo "Summary"
printf '  %s\n' "${results[@]}"
if [ "$failed" -ne 0 ]; then
  echo "Some targets failed."
  exit 1
fi
echo "All targets passed."
