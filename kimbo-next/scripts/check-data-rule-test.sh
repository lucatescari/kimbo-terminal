#!/usr/bin/env bash
# Self-test for check-data-rule.sh: plants one file write at a time in a
# scratch source tree and expects the check to fail on each, then expects
# it to pass on allowed code (data.rs, test modules, read-only opens, the
# named exemptions). Usage: check-data-rule-test.sh
set -euo pipefail
CHECK="$(cd "$(dirname "$0")" && pwd)/check-data-rule.sh"
SCRATCH=$(mktemp -d "${TMPDIR:-/tmp}/check-data-rule-test.XXXXXX")
trap 'rm -rf "$SCRATCH"' EXIT
fail=0

# Writes `body` to src/<file> in a fresh tree and runs the check on it.
run_on() {
  rm -rf "$SCRATCH/src"
  mkdir -p "$SCRATCH/src/$(dirname "$1")"
  printf '%s\n' "$2" >"$SCRATCH/src/$1"
  "$CHECK" "$SCRATCH/src" >/dev/null 2>&1
}

expect_caught() {
  if run_on "$1" "$2"; then
    echo "not caught: $1: $2"
    fail=1
  fi
}

expect_allowed() {
  if ! run_on "$1" "$2"; then
    echo "wrongly caught: $1: $2"
    fail=1
  fi
}

expect_caught a.rs 'fn f() { std::fs::write(p, b"x").unwrap(); }'
expect_caught a.rs 'use std::fs; fn f() { fs::remove_file(p).ok(); }'
expect_caught a.rs 'use std::fs; fn f() { let _ = fs::remove_dir_all(p); }'
expect_caught a.rs 'use std::fs; fn f() { fs::copy(a, b).ok(); }'
expect_caught a.rs 'fn f() { std::fs::create_dir_all(p).ok(); }'
expect_caught a.rs 'fn f() { std::fs::hard_link(a, b).ok(); }'
expect_caught a.rs 'fn f() { std::fs::set_permissions(a, m).ok(); }'
expect_caught a.rs 'fn f() { let _ = std::fs::File::create(p); }'
expect_caught a.rs 'fn f() { std::fs::OpenOptions::new().append(true).open(p).ok(); }'
expect_caught a.rs 'fn f() {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(p);
}'
expect_caught a.rs 'fn f() {
    let f = fs::OpenOptions::new()
        .create(true)
        .open(p);
}'
expect_caught a.rs 'fn f() {
    let f = std::fs::File::options()
        .write(true)
        .open(p);
}'
# Only the report write is exempt in self_test.rs, not the whole file.
expect_caught self_test.rs 'fn f() { std::fs::remove_file(p).ok(); }'

expect_allowed data.rs 'fn f() { fs::write(p, b"x").ok(); fs::remove_file(p).ok(); }'
expect_allowed a.rs 'fn f() {
    let f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(p);
}'
expect_allowed a.rs 'fn f() { let b = std::fs::read(p); let m = fs::metadata(p); }'
expect_allowed a.rs 'fn f() {}
#[cfg(test)]
mod tests {
    fn g() { std::fs::write(p, "x").unwrap(); }
}'
expect_allowed self_test.rs '        .and_then(|bytes| Ok(std::fs::write(&args.out, bytes)?));'

if [ "$fail" -ne 0 ]; then
  echo "check-data-rule-test: FAILED" >&2
  exit 1
fi
echo "check-data-rule-test: ok"
