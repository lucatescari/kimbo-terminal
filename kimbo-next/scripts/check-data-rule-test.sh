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
# Links and the helper programs that write, deletes or unpack.
expect_caught a.rs 'fn f() { std::os::unix::fs::symlink(a, b).ok(); }'
expect_caught a.rs 'use std::os; fn f() { os::unix::fs::symlink(a, b).ok(); }'
expect_caught a.rs 'use std::os::unix; fn f() { unix::fs::symlink(a, b).ok(); }'
expect_caught a.rs 'fn f() { Command::new("/usr/bin/osascript").arg("-e").output().ok(); }'
expect_caught a.rs 'fn f() { std::process::Command::new("/bin/ln").arg("-s").status().ok(); }'
expect_caught a.rs 'fn f() { std::process::Command::new("/bin/rm").arg(p).status().ok(); }'
expect_caught a.rs 'fn f() { std::process::Command::new("/usr/bin/tar").arg("-xzf").status().ok(); }'
expect_caught a.rs 'fn f() { std::process::Command::new("rm").arg(p).status().ok(); }'
# Also in folders the file-write rule leaves alone.
expect_caught updater/x.rs 'fn f() { std::os::unix::fs::symlink(a, b).ok(); }'
expect_caught data.rs 'fn f() { Command::new("/bin/rm").arg(p).status().ok(); }'
expect_caught updater/bundle_swap.rs 'fn f() { Command::new("/bin/ln").status().ok(); }'
# The named exemption covers its own line, not the rest of the file.
expect_caught cli.rs 'fn f() { std::os::unix::fs::symlink(other, &here).ok(); }'
# Only the report write is exempt in self_test.rs, not the whole file.
expect_caught self_test.rs 'fn f() { std::fs::remove_file(p).ok(); }'

# The shared paths: named only in the files that write them.
expect_caught a.rs 'const P: &str = "/Users/x/.kimbo/notify.sock";'
expect_caught claude/mod.rs 'const P: &str = "~/.claude/settings.json";'
expect_allowed claude/notify_socket.rs 'const DIR: &str = ".kimbo/";'
expect_allowed claude/claude_install.rs 'const SETTINGS: &str = "settings.json";'

# Binding a Unix socket: only the notify listener may.
expect_caught a.rs 'fn f() { let l = std::os::unix::net::UnixListener::bind(p); }'
expect_caught a.rs 'use std::os::unix::net::UnixListener; fn f() { UnixListener::bind(p).ok(); }'
expect_caught claude/claude_install.rs 'fn f() { UnixListener::bind(p).ok(); }'
expect_caught a.rs 'fn f() { std::os::unix::net::UnixDatagram::bind(p).ok(); }'
expect_allowed claude/notify_socket.rs '        UnixListener::bind(&path).with_context(|| format!("binding {}", path.display()))?;'
expect_allowed a.rs 'fn f() {}
#[cfg(test)]
mod tests {
    fn g() { UnixListener::bind(p).unwrap(); }
}'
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
expect_allowed a.rs 'fn f() { let m = std::fs::symlink_metadata(p); }'
expect_allowed a.rs 'fn f() {}
#[cfg(test)]
mod tests {
    fn g() { std::os::unix::fs::symlink(a, b).unwrap(); }
}'
expect_allowed cli.rs '        .and_then(|()| std::os::unix::fs::symlink(launcher, &link));'
expect_allowed cli.rs '    let output = std::process::Command::new("/usr/bin/osascript")'
expect_allowed updater/bundle_swap.rs '    let out = std::process::Command::new("/usr/bin/tar")'

if [ "$fail" -ne 0 ]; then
  echo "check-data-rule-test: FAILED" >&2
  exit 1
fi
echo "check-data-rule-test: ok"
