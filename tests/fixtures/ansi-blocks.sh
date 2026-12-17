#!/bin/sh
# Two full blocks in each ANSI colour: SGR 30 to 37 on row 0, 90 to 97 on
# row 1. Then the cursor parks on row 3, column 0, and the script waits so
# the pane stays open. Used by tests/look_pixels.rs.
stty -echo
for n in 30 31 32 33 34 35 36 37; do
    printf '\033[%sm\342\226\210\342\226\210' "$n"
done
printf '\033[0m\r\n'
for n in 90 91 92 93 94 95 96 97; do
    printf '\033[%sm\342\226\210\342\226\210' "$n"
done
printf '\033[0m\033[4;1H'
exec cat >/dev/null
