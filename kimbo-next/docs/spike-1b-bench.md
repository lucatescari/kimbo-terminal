# Spike 1b bench: footprint and throughput

The pass bar of spike 1b, measured on the release build of kimbo-next with
`scripts/bench-1b.sh` (Task 9), on kimbo-vt and on the alacritty safety
net side by side. All numbers below are from one run of the committed
harness (commit 5792235, clean tree).

| bar | kimbo-vt | alacritty | verdict |
|---|---|---|---|
| at least 60 MB/s end to end (best of 3) | 111.9 MB/s | 87.1 MB/s | pass, both (CPU side only, see below) |
| 1 idle tab under 120 MB | 42.1 MB | 45.0 MB | provisional pass, both |
| 10 idle tabs under 200 MB | 44.4 MB | 49.1 MB | provisional pass, both |
| 10 tabs with full scrollback under 200 MB | 160.0 MB | 331.9 MB | kimbo-vt provisional pass, alacritty fails |
| 238 MB `cat` peaks under 200 MB | 175.8 MB | 181.0 MB | provisional pass, both |

Every run was at a 1-minute load under 4 (2.64 to 3.54, per row below).
MB is decimal (1,000,000 bytes). Footprint is macOS `footprint`
(`phys_footprint`) of the kimbo-next process, which is the whole app: there
is no WebContent process to add.

**The memory verdicts are provisional, and the 1b memory bars are not
closed by this run.** The screen was locked and nothing was presented (next
section), so the footprint leaves out what presenting costs: the
CAMetalLayer drawable pool (usually two or three window-sized BGRA
textures, about 10 MB each on a Retina display) and gpui's in-flight
instance buffers (2 MiB). The numbers may therefore be optimistic by
roughly 20 to 35 MB. `cat238` (24 MB under its bar) and `full10` (40 MB
under) are within that range and could fail with real presenting; `idle1`
and `idle10` have room to spare. A rerun with `scripts/bench-1b.sh --draw
real` on an unlocked screen is required to close them.

## Real-draw run (screen unlocked, window focused)

`scripts/bench-1b.sh --draw real --engine kimbo-vt`, commit a83773f,
Apple M4 Pro, 48 GB, macOS 27.0.1, load 2.40 to 2.77.

| scenario | run | load | seconds | MB/s | frames | footprint final MB | footprint peak MB (sampled) | phys_footprint_peak MB | window active | forced draws |
|---|---|---|---|---|---|---|---|---|---|---|
| idle1 | 1 | 2.43 | 3.319 | 0.0 | 2 | 54.5 | 157.5 | 157.6 | True | 0 |
| idle10 | 1 | 2.40 | 6.680 | 0.0 | 11 | 56.6 | 159.7 | 159.7 | True | 0 |
| full10 | 1 | 2.56 | 6.683 | 1.8 | 12 | 180.7 | 279.6 | 279.6 | True | 0 |
| cat238 | 1 | 2.62 | 2.226 | 106.9 | 263 | 98.6 | 199.3 | 199.3 | True | 0 |
| throughput | 1 | 2.49 | 1.862 | 107.4 | 219 | 91.0 | 194.0 | 194.0 | True | 0 |
| throughput | 2 | 2.77 | 1.863 | 107.4 | 219 | 98.8 | 204.1 | 204.1 | True | 0 |
| throughput | 3 | 2.71 | 1.859 | 107.6 | 221 | 101.0 | 206.3 | 206.3 | True | 0 |

```
PASS kimbo-vt throughput best of 3: 107.6 MB/s (bar >= 60 MB/s)
PASS kimbo-vt 1 idle tab footprint: 54.5 MB (bar < 120 MB)
PASS kimbo-vt 10 idle tabs footprint: 56.6 MB (bar < 200 MB)
PASS kimbo-vt 10 full tabs footprint: 180.7 MB (bar < 200 MB)
PASS kimbo-vt 238 MB cat footprint peak: 199.3 MB (bar < 200 MB)
```

The `cat` bar passes by 0.7 MB, and two of the three 200 MB throughput
runs peaked above 200 MB, so that bar is at the limit. One idle tab
already peaks at 157.5 MB during start-up: the start-up GPU peak
(follow-up 2) is where the room has to come from. The forced-draw tables
below are kept for comparison.

## Read this first: the screen was locked

The Mac's screen was locked for these runs. gpui draws a window only while
AppKit reports it visible, and a locked screen occludes every window, so
the bench window would have drawn one frame and nothing after it (see
`docs/gpui-api-notes.md`, "Frames on a locked screen"). The script saw the
lock and ran with `--draw forced`: the bench calls gpui's `Window::draw`
itself at 120 Hz, which runs layout and paint (the terminal view copies its
rows from the engine under the engine lock and shapes them, as for a real
frame, and glyphs go into the atlas), but never reaches the Metal renderer:
no drawable is taken, nothing is encoded or presented. The "forced draws"
column counts those frames; the window was never active.

So the throughput numbers include the CPU side of drawing at 120 Hz but
exclude the GPU encode and present, and the footprint numbers exclude the
drawable pool and instance buffers. An earlier version of the harness
(timing from the first output byte) gave the same throughput with and
without forced draws (kimbo-vt 114.9 MB/s with no frames, 114.8 MB/s with
184 forced frames); that comparison was taken at load 10 to 12, above the
trusted load of 4, and covers the CPU side only.

When the bench forces draws: only while it polls (waiting for prompts,
output and hibernation), not during the settle time before the result or
the hold before quitting. `idle1` waits for nothing after its first frame,
so it forces none (forced draws 0, frames 1).

In forced mode the bench window is shown but never focused, and the app
is never activated, so a user typing elsewhere cannot send keys into the
bench shell. gpui does not draw an inactive window, so `--draw real`
passes `--bench-focus`: each run activates the bench and focuses its
window. Nobody may type or click during such a run, and the window must
stay uncovered on an unlocked screen. A real-draw memory line whose window
was not active prints NO VERDICT instead of a pass or fail.

## How it measures

`kimbo-next --bench <scenario> --bench-out <file.json> --data-dir <tmp>`
opens one real window, runs the scenario, writes
`{scenario, bytes, seconds, frames, engine_memory_bytes, ...}` and quits.
Every pane runs `/bin/sh` with an empty `ENV` and a `HOME` in the temporary
data dir. Tabs open one at a time, and each draws its first frame (fitting
its grid to the window, 106x33 here) before anything runs in it.

- `idle1`, `idle10`: idle shells; in `idle10` the nine hidden tabs are
  hibernated (hidden 5 s, idle 2 s) before the result is taken.
- `full10`: each of ten tabs runs `cat` of 12,000 lines (20 to 159
  characters, every fourth coloured, a wide character in every seventh, as
  kimbo-vt's `full_scrollback` bench), so all ten hold their 10,000 lines of
  history; the nine hidden tabs are then hibernated, the front one stays
  visible.
- `cat238`, `throughput`: one tab runs `cat` of a 238 MB or 200 MB file of
  kimbo-vt's `feed_cat` mix (70 % ASCII lines, 20 % `ls --color` style SGR,
  10 % Unicode), generated by `kimbo-next --bench-gen cat`. The time runs
  from typing the command into the pane to the title the command sets after
  `cat` ends (`kimbo-bench-done`), so it covers cat, the PTY, the reader, the
  engine and the CPU side of drawing. MB/s is the file size over that time.

During a run the bench reads every engine's `memory_bytes()` on the UI
thread every 250 ms, taking each engine's lock. In the `cat` scenarios that
competes with the reader thread for the lock, so it can only lower the
measured throughput, never raise it.

The script samples `footprint -f bytes --noCategories -p <pid>` every
250 ms. "Footprint final" is the sample about 0.5 s after the result was
written (the app holds 2 s before quitting); a run without that sample
counts as failed, never as a 0 MB pass. The sampled peak is the largest
sample; `phys_footprint_peak` is the kernel's own lifetime peak of the
process, which the `cat238` bar uses.

## Raw output

`scripts/bench-1b.sh --wait 900` (both engines), 2026-12-14, commit
5792235 with a clean tree.

```
# kimbo-next spike 1b bench
date: 2026-12-14 18:28:54
commit: 5792235
machine: Apple M4 Pro, 48 GB, macOS 27.0.1
screen locked: yes; drawing: forced (bench draws at 120 Hz, no present: memory verdicts provisional)
load at start (1 min): 3.50
load at end (1 min): 2.73

| engine | scenario | run | load | seconds | MB/s | frames | engine MB | engine peak MB | history min | hibernated | hibernate ms max/mean | footprint final MB | footprint peak MB (sampled) | phys_footprint_peak MB | window active | forced draws |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| kimbo-vt | idle1 | 1 | 3.50 | 3.238 | 0.0 | 1 | 0.1 | 0.1 | 0 | 0 | 0.0/0.0 | 42.1 | 145.1 | 145.5 | False | 0 |
| kimbo-vt | idle10 | 1 | 3.54 | 6.519 | 0.0 | 544 | 0.6 | 0.6 | 0 | 9 | 0.0/0.0 | 44.4 | 147.2 | 147.3 | False | 542 |
| kimbo-vt | full10 | 1 | 3.14 | 6.567 | 1.8 | 545 | 14.3 | 89.0 | 10000 | 9 | 5.6/3.9 | 160.0 | 258.8 | 258.8 | False | 544 |
| kimbo-vt | cat238 | 1 | 3.04 | 2.163 | 110.1 | 229 | 8.9 | 8.9 | 10000 | 0 | 0.0/0.0 | 73.1 | 175.7 | 175.8 | False | 228 |
| kimbo-vt | throughput | 1 | 3.20 | 1.799 | 111.2 | 193 | 8.9 | 8.9 | 10000 | 0 | 0.0/0.0 | 67.8 | 169.7 | 170.3 | False | 193 |
| kimbo-vt | throughput | 2 | 3.02 | 1.792 | 111.6 | 192 | 8.9 | 8.9 | 10000 | 0 | 0.0/0.0 | 71.2 | 169.1 | 169.2 | False | 192 |
| kimbo-vt | throughput | 3 | 2.78 | 1.787 | 111.9 | 190 | 8.9 | 8.9 | 10000 | 0 | 0.0/0.0 | 65.8 | 168.4 | 168.4 | False | 190 |
| alacritty | idle1 | 1 | 2.71 | 3.248 | 0.0 | 1 | 0.2 | 0.2 | 0 | 0 | 0.0/0.0 | 45.0 | 148.0 | 148.4 | False | 0 |
| alacritty | idle10 | 1 | 2.74 | 6.577 | 0.0 | 543 | 1.7 | 1.7 | 0 | 9 | 0.0/0.0 | 49.1 | 152.0 | 152.0 | False | 542 |
| alacritty | full10 | 1 | 3.03 | 6.617 | 1.8 | 535 | 259.3 | 259.3 | 10000 | 9 | 0.0/0.0 | 331.9 | 434.7 | 434.8 | False | 534 |
| alacritty | cat238 | 1 | 2.64 | 2.741 | 86.8 | 292 | 25.9 | 25.9 | 10000 | 0 | 0.0/0.0 | 78.1 | 181.0 | 181.0 | False | 292 |
| alacritty | throughput | 1 | 2.75 | 2.303 | 86.8 | 247 | 25.9 | 25.9 | 10000 | 0 | 0.0/0.0 | 78.1 | 180.6 | 180.9 | False | 247 |
| alacritty | throughput | 2 | 2.69 | 2.350 | 85.1 | 252 | 25.9 | 25.9 | 10000 | 0 | 0.0/0.0 | 78.7 | 180.9 | 181.5 | False | 252 |
| alacritty | throughput | 3 | 2.87 | 2.296 | 87.1 | 246 | 25.9 | 25.9 | 10000 | 0 | 0.0/0.0 | 77.6 | 180.3 | 180.5 | False | 246 |

PASS kimbo-vt throughput best of 3: 111.9 MB/s (bar >= 60 MB/s) (load 3.20, 3.02, 2.78)
PASS (provisional: forced draws, no present) kimbo-vt 1 idle tab footprint: 42.1 MB (bar < 120 MB) (load 3.50)
PASS (provisional: forced draws, no present) kimbo-vt 10 idle tabs footprint: 44.4 MB (bar < 200 MB) (load 3.54)
PASS (provisional: forced draws, no present) kimbo-vt 10 full tabs footprint: 160.0 MB (bar < 200 MB) (load 3.14)
PASS (provisional: forced draws, no present) kimbo-vt 238 MB cat footprint peak: 175.8 MB (bar < 200 MB) (load 3.04)
PASS alacritty throughput best of 3: 87.1 MB/s (bar >= 60 MB/s) (load 2.75, 2.69, 2.87)
PASS (provisional: forced draws, no present) alacritty 1 idle tab footprint: 45.0 MB (bar < 120 MB) (load 2.71)
PASS (provisional: forced draws, no present) alacritty 10 idle tabs footprint: 49.1 MB (bar < 200 MB) (load 2.74)
FAIL alacritty 10 full tabs footprint: 331.9 MB (bar < 200 MB) (load 3.03)
PASS (provisional: forced draws, no present) alacritty 238 MB cat footprint peak: 181.0 MB (bar < 200 MB) (load 2.64)
```

The script's exit status was 1: it exits non-zero when any bar fails,
here the alacritty `full10` line.

## Hibernation on the UI thread

Review carry-over from Task 8: `hibernate()` runs on the UI thread holding
the engine lock. In `full10` above (release, a full 10,000-line tab of 106
columns, load 3.14) one call took at most 5.6 ms, mean 3.9 ms over the nine
tabs; earlier runs the same evening gave 5.9, 6.3 and 6.7 ms at most. That
is under the 16 ms frame budget, so moving compression off the UI thread is
not needed for 1b. alacritty has nothing to compress (0.0 ms).

## What the numbers show

- Throughput: 111.9 MB/s on kimbo-vt, nearly twice the bar, and 28 % ahead
  of alacritty (87.1 MB/s). The engine alone runs `feed_cat` at about
  573 MiB/s (`docs/kimbo-vt-perf.md`), so the app path (cat, the PTY, the
  64 KiB coalesced reads, the 1 MiB lock holds and the drawing) is what sets
  the rate, not the engine. GPU encode and present are not in it.
- 10 full tabs: kimbo-vt's engines hold 14.3 MB after hibernation (89.0 MB
  before), alacritty's 259.3 MB (about 26 MB a tab, nothing to compress).
  The safety net misses this bar by 132 MB; it would need its own way to
  shed history before it could stand in for kimbo-vt with many full tabs.

## Follow-ups, with numbers

1. **Freed history stays in the footprint (kimbo-vt `full10`).** In the
   table's run the process ends at 160.0 MB while its engines hold 14.3 MB.
   A separate `full10` run (18:19 the same evening, footprint 152 MB at the
   end) was inspected: 126 MB of its footprint was "Malloc Small", while
   `heap` counted only 30.4 MB of live allocations in all malloc zones.
   About 95 MB are freed small-zone pages that stay dirty because live
   allocations sit between them. `malloc_zone_pressure_relief(NULL, 0)`
   after each hibernation did not change it (tried and reverted: 152 MB,
   126 MB Malloc Small). The fix belongs in the engine's history storage:
   allocate pages and compressed history in large blocks of their own (or a
   dedicated zone or mmap), so that freeing them returns whole pages to the
   system. That would also give back the margin real presenting takes. The
   fill itself peaks at 258.8 MB (engines 89.0 MB before hibernation),
   which no bar covers but a user opening ten busy tabs would see.
2. **Startup peak.** Every run peaks at about 146 MB in its first second:
   in a separate `idle1` run 98 MB of it was "Owned physical footprint
   (unmapped) (graphics)", GPU memory that is released after about 1 s,
   when the footprint falls to 43 MB. It sets the floor under every peak
   (the `cat238` peak is 175.8 MB). Profile gpui's Metal start-up
   (instance buffers, atlas, pipeline compiles) before spike 1c.
3. **Rerun unlocked (required to close the memory bars).** Confirm all
   five bars with real presented frames: `scripts/bench-1b.sh --draw real`
   on an unlocked screen, with the bench window left uncovered and
   nobody typing (the window takes focus for each run).

## Running it

```sh
cd kimbo-next
scripts/bench-1b.sh                       # both engines, waits for load < 4
scripts/bench-1b.sh --engine kimbo-vt --scenarios "idle1 throughput" --runs 5
scripts/bench-1b.sh --draw real           # unlocked screen, real frames, takes focus: hands off
scripts/bench-1b.sh --force               # run at any load, labelled
```

One scenario by hand:

```sh
target/release/kimbo-next --bench-gen cat --bench-out /tmp/t.bin --bench-bytes 200000000
target/release/kimbo-next --bench throughput --bench-file /tmp/t.bin \
  --bench-out /tmp/t.json --data-dir "$(mktemp -d)" --bench-draw 120
```
