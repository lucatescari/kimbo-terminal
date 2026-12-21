#!/usr/bin/env bash
# Every check and every test target, the ones that open real windows
# included, one after another, with one summary. The window targets take the
# keyboard and catch typing, so run this only with nobody at the machine:
#
#   KIMBO_GUI_OK=1 scripts/test-all.sh
#
# Without the window targets: cargo xtask verify. Logs of failed steps are
# kept in target/xtask-logs/.
set -eu
cd "$(dirname "$0")/.."
exec cargo xtask verify --gui "$@"
