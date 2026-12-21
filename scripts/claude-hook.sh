#!/usr/bin/env bash
# Runs one Claude Code hook (`cargo xtask hook <event>`, see
# .claude/settings.json). Exit 2 blocks and hands stderr to Claude. Any other
# failure, a build error of xtask included, lets the action through: the
# hooks are a speed bump, `cargo xtask verify` and CI are the gate.
cd "$(dirname "$0")/.." || exit 0
input=$(cat)
out=$(printf '%s' "$input" | cargo xtask hook "$1" 2>&1)
status=$?
if [ "$status" -eq 2 ]; then
  printf '%s\n' "$out" >&2
  exit 2
fi
exit 0
