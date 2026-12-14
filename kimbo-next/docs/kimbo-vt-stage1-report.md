# kimbo-vt stage 1 checkpoint

The end of plan 1 (engine core). This report is for the owner: what stage 1
reached against the design targets, what is left, and what plan 2 must know.
Numbers come from `docs/kimbo-vt-perf.md`, which has the full tables and how
they were taken.

## Verdict

Stage 1 meets the design targets for memory, compression and parity, and
reaches Ghostty's order of throughput; one sharper checkpoint bar for plain
ASCII (1.25 times Ghostty's time) is missed by a little.

- **Memory per cell: met.** A cell is 8 bytes. A tab with full scrollback
  (10,000 lines) costs 8.5 bytes per cell at 80 columns and 8.3 at 200,
  row metadata and intern tables included: slightly below Ghostty (8.8 and
  8.6) and a third of alacritty_terminal (27.3 and 25.4). An idle tab is
  40 KiB at 80x24 (Ghostty 0.39 MiB, alacritty 2.09 MiB).
- **Compression: met, and it had to be in stage 1.** With `compress_cold`
  (Task 14b) a hidden tab with full scrollback is 1.05 MiB at 80 columns
  and 1.28 MiB at 200, below Ghostty's own compressed size (1.58 and
  2.01 MiB). Ten such tabs are 10.5 to 12.8 MiB of engine memory, against
  65 to 158 MiB uncompressed.
- **Throughput against Ghostty: met in order, one bar missed by a
  little.** kimbo-vt runs at 257 to 869 MiB/s, within 1.16 to 1.33 times
  Ghostty's time on plain text, coloured output and the `cat` mix, and
  1.8 times on Unicode. The checkpoint bar for plain ASCII is
  1.25 times Ghostty; kimbo-vt is at 1.30 (18.4 ms against 14.2). A
  profiling pass found and fixed a real problem (a scroll region under a
  pinned status line was 5 times slower than Ghostty at a load of 5.3,
  now 2.2 times) but
  found no single cause for the ASCII gap; closing it needs a change to how
  rows are recycled, proposed for stage 2. alacritty_terminal is 1.5 to 4.8
  times slower than kimbo-vt on every workload.
- **Parity: met for ported tests, random streams and fuzzing; recordings
  of the daily programs pending.** Every Ghostty test in the files stage 1
  owns is ported, skipped with a reason, or marked for a later stage or
  plan 2; none is left open. The differential harness runs the ported byte
  streams, random streams and fuzzing through Ghostty. The known
  differences are the entries of `differences.toml` (below), all approved
  by the owner, each from a deliberate choice or from how Ghostty prunes
  scrollback by whole pages. Only a synthetic shell recording is committed
  so far; the recordings of zsh, Claude Code and the other daily programs,
  which the design also counts for parity, are the owner's next step.

## Throughput

Criterion medians, best of three runs of
`cargo bench --manifest-path tools/vt-reference/Cargo.toml --bench engines`
(80x24, 10,000 lines of scrollback, input in 64 KiB chunks). The 1-minute
load average stayed between 3.4 and 4.0 through the three runs, and the
runs agree within 1 to 3 %.

| bench | kimbo-vt | Ghostty | kimbo-vt / Ghostty time | alacritty | kimbo-vt at Task 5 |
|---|---|---|---|---|---|
| `parse_ascii` | 18.42 ms (869 MiB/s) | 14.17 ms | 1.30x | 87.7 ms | 212 MiB/s |
| `parse_sgr_heavy` | 55.6 ms (288 MiB/s) | 48.1 ms | 1.16x | 83.1 ms | 146 MiB/s |
| `parse_unicode` | 62.2 ms (257 MiB/s) | 34.5 ms | 1.80x | 122.9 ms | 169 MiB/s |
| `parse_status_line` (new) | 42.7 ms (375 MiB/s) | 19.1 ms | 2.23x | 91.6 ms | |
| `feed_cat_238mb_equivalent` | 416 ms (546 MiB/s) | 312 ms | 1.33x | 1252 ms | 189 MiB/s |

The design asks for parser throughput "in the same order as Ghostty's
(hundreds of MB/s)": kimbo-vt reaches 257 to 869 MiB/s on every workload.
The owner set a sharper bar for this checkpoint: `parse_ascii` within
1.25 times Ghostty's time and `parse_unicode` at most 63 ms.
`parse_unicode` is 62.2 ms, inside the bar (it now includes the width
and grapheme work Ghostty also does). `parse_ascii` is 1.30 times, over the
bar; the last measurement before this task, at a021a57, was about 1.27
times with nearly the same kimbo-vt time (18.28 ms).

The profiling pass (Instruments Time Profiler through `xctrace`, details in
the perf doc) found that the new status-line workload, a scrolling region
over every row but a pinned last row, was 5 times slower than Ghostty
(99.6 ms against 19.4 at a 1-minute load of 5.3):
every line that reached history was recorded in the row index's map of
moved rows, which was then rebuilt again and again. That is fixed
(`parse_status_line` 99.6 ms to 42.7 ms; run alternately in one sitting
at a load of 6.8 to 9.4, the commit before and the fix measure 96.6 and
42.8 ms, and `parse_ascii` 19.09 and 18.52 ms). The fix is checked
against Ghostty by five more ported `cursorScrollAbove` tests across
kimbo-vt's page boundary and by a status-line differential (10x5, 10 to
200 lines, a background pen and OSC 8 links, scrollback 0, 7 and 10,000),
and the random resize differential now includes the same region
(`CSI 1;4 r`). On `parse_ascii` the
profile shows no single hot spot left: the parser and the print loop are
about 60 % of the time, and the per-line work (adding a row, evicting the
oldest, clearing the new row) about a quarter, spread over a few small
functions. Closing the rest of the gap to Ghostty means reusing evicted
rows in place, as Ghostty does, which is a change to the page list, not a
tweak; it is listed for stage 2 below.

## Memory

`cargo run --manifest-path tools/vt-reference/Cargo.toml --release --example memory`
(deterministic):

| size | load | kimbo-vt | kimbo-vt compressed | Ghostty | Ghostty compressed | alacritty |
|---|---|---|---|---|---|---|
| 80x24 | idle shell | 0.04 MiB | 0.04 MiB | 0.39 MiB | | 2.09 MiB |
| 80x24 | full scrollback | 6.48 MiB (8.5 B a cell) | 1.05 MiB | 6.64 MiB | 1.58 MiB | 20.90 MiB |
| 80x24 | status line | 6.48 MiB (8.5 B a cell) | 0.91 MiB | 6.64 MiB | 1.67 MiB | 20.90 MiB |
| 200x50 | idle shell | 0.10 MiB | 0.10 MiB | 0.39 MiB | | 2.46 MiB |
| 200x50 | full scrollback | 15.83 MiB (8.3 B a cell) | 1.28 MiB | 16.41 MiB | 2.01 MiB | 48.75 MiB |
| 200x50 | status line | 15.84 MiB (8.3 B a cell) | 1.30 MiB | 16.41 MiB | 2.18 MiB | 48.75 MiB |

`memory_bytes` now counts each page's own struct once (it counted the
struct of every uncompressed page and of the spare page twice, a deferred
Task 2 minor fixed in this task), so it equals the counting allocator's
heap delta; the full-scrollback numbers are 0.08 MiB lower than before
the fix (the perf doc's tables now use the corrected numbers).

## Compression must be part of stage 1

Yes, and it is. The design's 1b pass bar is 10 tabs under 200 MB for the
whole app, with an idle tab allowed up to 120 MB. That leaves about 80 MB
for nine more tabs, engine and renderer together. Uncompressed full
scrollback is 6.5 MiB a tab at 80 columns and 15.8 MiB at 200, so the
engines alone would take 58 to 142 MiB of those 80. Compressed it is 1.05
to 1.28 MiB a tab. Task 14b built it in stage 1 and it is measured above;
nothing compresses on its own, the app calls `compress_cold` when a tab is
hidden and idle.

## Ported Ghostty tests

`PORTED.md` lists every test in the Ghostty vt-1.0.2 files kimbo-vt follows,
1831 in all, and `scripts/port-index.sh --check` passes. No test is left
open (`[ ]`). Per file:

| Ghostty file | ported | ported, partial | skip | later: stage 2 | later: stage 3 | later: plan 2 | todo |
|---|---|---|---|---|---|---|---|
| `input/key_encode.zig` | 105 | 0 | 0 | 0 | 0 | 0 | 0 |
| `input/mouse_encode.zig` | 24 | 0 | 0 | 0 | 0 | 0 | 0 |
| `input/paste.zig` | 11 | 0 | 3 | 0 | 0 | 0 | 0 |
| `terminal/PageList.zig` | 89 | 20 | 111 | 54 | 3 | 40 | 0 |
| `terminal/Parser.zig` | 25 | 0 | 0 | 0 | 0 | 0 | 0 |
| `terminal/Screen.zig` | 90 | 24 | 44 | 63 | 0 | 11 | 0 |
| `terminal/Tabstops.zig` | 6 | 0 | 1 | 0 | 0 | 0 | 0 |
| `terminal/Terminal.zig` | 452 | 16 | 25 | 3 | 9 | 6 | 0 |
| `terminal/modes.zig` | 15 | 0 | 1 | 0 | 0 | 0 | 0 |
| `terminal/osc.zig` | 6 | 0 | 1 | 0 | 0 | 0 | 0 |
| `terminal/osc/kitty_metadata.zig` | 0 | 0 | 0 | 0 | 2 | 0 | 0 |
| `terminal/osc/parsers/change_window_icon.zig` | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/change_window_title.zig` | 7 | 0 | 0 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/clipboard_operation.zig` | 5 | 0 | 0 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/color.zig` | 12 | 1 | 0 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/hierarchical_context.zig` | 0 | 0 | 0 | 20 | 0 | 0 | 0 |
| `terminal/osc/parsers/hyperlink.zig` | 8 | 0 | 0 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/iterm2.zig` | 18 | 0 | 1 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/kitty_clipboard_protocol.zig` | 0 | 0 | 0 | 0 | 27 | 0 | 0 |
| `terminal/osc/parsers/kitty_color.zig` | 4 | 0 | 1 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/kitty_desktop_notification.zig` | 0 | 0 | 0 | 0 | 58 | 0 | 0 |
| `terminal/osc/parsers/kitty_dnd_protocol.zig` | 0 | 0 | 0 | 0 | 5 | 0 | 0 |
| `terminal/osc/parsers/kitty_text_sizing.zig` | 0 | 0 | 0 | 0 | 9 | 0 | 0 |
| `terminal/osc/parsers/mouse_shape.zig` | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/osc9.zig` | 62 | 0 | 0 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/program_status.zig` | 0 | 0 | 0 | 17 | 0 | 0 | 0 |
| `terminal/osc/parsers/report_pwd.zig` | 2 | 0 | 0 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/rxvt_extension.zig` | 1 | 0 | 0 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/semantic_prompt.zig` | 65 | 0 | 0 | 0 | 0 | 0 | 0 |
| `terminal/osc/parsers/unknown.zig` | 0 | 0 | 13 | 0 | 0 | 0 | 0 |
| `terminal/page.zig` | 17 | 7 | 37 | 3 | 3 | 0 | 0 |
| `terminal/sgr.zig` | 23 | 7 | 1 | 0 | 0 | 0 | 0 |
| `terminal/stream.zig` | 46 | 1 | 30 | 10 | 7 | 0 | 0 |
| `terminal/style.zig` | 3 | 1 | 2 | 35 | 0 | 0 | 0 |
| total | 1098 | 77 | 271 | 205 | 123 | 57 | 0 |

What the marks mean:

- **ported, partial**: the test is ported but part of Ghostty's assertions
  checks something kimbo-vt does not have the same way (a tracked pin, a
  page layout detail); the note on each line says what.
- **skip**: kimbo-vt does not have the thing the test checks, by design
  (Ghostty's page memory layout, its style table capacity, its pin
  structures, OSC commands it does not act on). Each has its reason.
- **later: stage 2**: selection, clone, line iteration, the stream's
  continuation snapshots, style table details tied to them, and the OSC
  hierarchical context and program status commands.
- **later: stage 3**: kitty graphics, clipboard, notifications, drag and
  drop, text sizing and APC bulk tests.
- **later: plan 2**: app or renderer state: the viewport (34 viewport
  tests, kept for the renderer rather than skipped), the renderer's
  damage contract, Cmd+K clear screen, and changing the scrollback limit
  at runtime.

The two files finished in this task: 22 `stream.zig` dispatch tests and 35
`Screen.zig` and `Terminal.zig` tests were ported through the byte stream,
and `tools/vt-reference/tests/differential_ports.rs` runs the same streams
through Ghostty to check the expectations. In review, five
`cursorScrollAbove` tests first skipped as layout-specific were ported as
partial (their screen, background and dirty-row checks, with the rows
placed at kimbo-vt's 64-row page boundary), and the nine PageList "scroll
to pin" and "invalidates viewport offset cache" skips became
`[later: plan 2]` (viewport state).

## Differences from Ghostty

`kimbo-next/crates/kimbo-vt/tests/differences.toml` records every known
difference; all are approved by the owner (2026-12-14), so none is
pending.

1. **`xtversion` (approved).** What differs: kimbo-vt answers the XTVERSION
   query (`CSI > q`) with `kimbo-vt <version>`; Ghostty's library answers
   `libghostty`, the name it uses when its embedder sets none. Why: programs
   read this name to detect the terminal, and kimbo-vt should not be taken
   for Ghostty or libghostty and get behaviour meant for them. The app can
   change the string with `Config::xtversion`. (Plan 2 may want the app to
   answer `Kimbo <app version>` instead; that is a config value, not an
   engine change.)
2. **`alt ED 22` (approved).** On the alternate screen, `CSI 22 J` moves
   the screen into history in Ghostty, which keeps a few rows there because
   it prunes a zero scrollback budget by whole pages; kimbo-vt gives the
   alternate screen no scrollback. The differential fuzz target accepts
   this class for any input that contains an ED 22 or its DECSED form
   `CSI ? 22 J` (a fuzz run at this checkpoint found the DECSED form,
   which differs the same way), and the entry says so.
3. **Zero-scrollback reflow (approved).** With a scrollback limit of 0
   lines, a long soft-wrapped line that scrolled off the top comes back in
   Ghostty when the screen is widened (its page could not be pruned whole,
   so the rows were still there); kimbo-vt keeps exactly 0 lines and does
   not bring them back, and the next output lands at a different column.
   Same root cause as entry 2. Kimbo's default scrollback is 10,000 lines,
   so the app only meets this if a user sets the limit to 0. It is
   recorded in two entries of a new kind, `steps` (a case of feeds and
   resizes with its own scrollback limit, one entry per compared step that
   differs, judged line for line like every other entry); the case is
   `zero_scrollback_reflow` in
   `tools/vt-reference/tests/differential_ports.rs`.

## Performance work left for stage 2

- Reuse evicted rows in place on scroll instead of appending a row and
  evicting the oldest, for the last part of the `parse_ascii` gap.
- `parse_status_line` is still 2.2 times Ghostty's time: kimbo-vt copies
  the pinned row down a row on every line where Ghostty swaps row pointers.
- `parse_unicode` is at 1.8 times Ghostty's time, inside the checkpoint's
  63 ms bar. The print profile there is the UTF-8 decode and the width batch
  (`print_utf8` and `print_batch`, over 80 % of the time); a profile of
  Ghostty's loop would show where its lead comes from.

## What plan 2 must know

Plan 2 wires the engine into the app (PTY, the `TerminalEngine` trait, the
GPUI renderer, hibernation tier 1, the footprint and throughput harness)
and keeps a small alacritty_terminal adapter as the safety net.

The first task of plan 2 is a cell read for the renderer:

- **There is no cheap way to read the grid yet.** `Terminal` exposes cells
  only through `dump()`, which copies the whole scrollback with one
  `String` per cell (about 2 million strings for a full 200-column tab),
  and through `row_text`, which has text but no styles. The renderer needs
  a per-row read of the visible rows and of an app-owned viewport into
  history: each cell's text, style, wide and spacer flags and hyperlink
  id, and the row's dirty flag. Design it together with the
  `TerminalEngine` trait so the alacritty_terminal adapter can implement
  the same read.
- **Narrow the public storage surface with it.** `pub mod storage` and
  `pub mod parser` export `PageList` with all its mutating methods and
  `RowMut`. Nothing reaches them from a `Terminal` today, so no invariant
  can be broken through them, but the app must not grow a dependency on
  them. When the row read lands, re-export `RowId`, `PromptKind`,
  `Style`, `Color` and `Cell` from the crate root and make `PageList` and
  `RowMut` internal. Stage 1 left them public because the read API that
  decides what the renderer needs does not exist yet.

Done in plan 2 task 1 (`crates/kimbo-vt/src/render.rs`):
`Terminal::read_row(y, &mut RenderRow)` reads one row of history or the
screen into a reused buffer (text, style, width and a terminal-wide link
id per cell), `Terminal::history_len` gives the history length and
`Terminal::hyperlink_by_id` resolves a link id. Damage already says which
rows changed, so the row read carries no dirty flag. The link ids come
from a table the terminal fills as reads meet links, behind a `Mutex`,
because a table filled when links are written would keep an uncompressed
copy of every link in history (the `render` module docs give the
numbers). `storage` is now internal; `RowId`, `PromptKind`, `Style`,
`StyleFlags`, `Underline`, `Color` and `SemanticContent` are re-exported
from the crate root. `Cell` is not: the renderer reads `RenderCell`. Only
`ROWS_PER_PAGE`, `HyperlinkId` and `Terminal::active_hyperlink` stay
public, hidden from the docs, for the ported Ghostty tests. The PageList
reflow tests moved into the crate (`src/storage/reflow_pagelist_tests.rs`).

App duties the engine cannot do itself:

- **Drain the reply and event buffers after every feed.** Replies to the
  program (`take_pty_output`) and events (`drain_events`) grow until the
  app takes them; 100,000 `CSI c` queries left about 900 KB waiting. The
  engine does not cap them, because dropping a reply would break the
  program that asked. The app drains both after each `feed`.

- **Default colours before the first PTY read.** Call
  `set_default_foreground`, `set_default_background` and the cursor colour
  setter at startup, or OSC 10, 11 and 12 queries get no reply. Also call
  `set_cell_pixel_size` and `set_color_scheme` before the first read so
  pixel size reports and colour scheme queries answer correctly. On a font
  change use `resize_with_cell_size`.
- **Synchronized output hold.** The engine reports mode 2026 through
  `Terminal::synchronized()`. The renderer owns the 1 second timeout: while
  held it keeps drawing its last frame and polls `synchronized()` after each
  feed.
- **OSC 1337 File (inline images).** The app must take these out of the
  byte stream before the engine, as `src-ui/osc1337-preprocess.ts` does
  today; the engine does not handle them.
- **Keyboard.** The app needs a macOS keycode to `Key` table. Kimbo's
  Shift+Enter (`\x1b\r`, which Claude Code expects) is an app key binding
  choice; Ghostty's encoder sends `\x1b[27;2;13~`. Kimbo's Option as Meta
  setting maps to `OptionAsAlt`. The encoders take option structs from
  `Terminal::key_options()` and append to a `Vec<u8>`, not the
  shape the plan first sketched.
- **Mouse.** Keep the last reported cell per pane (motion reports only on a
  cell change), and add the shift-capture setting.
- **Prompt click to move.** `prompt_click_move` takes active-area
  coordinates; convert viewport clicks first.
- **Links and hover.** Before acting on a hover or click, read `row_text`
  again by row id: the row may have scrolled or changed since it was drawn.
- **Compression.** Call `compress_cold` when a tab is hidden and idle, and
  again after any background read of a hidden tab (a read decodes pages into
  kept copies, and nothing caps them yet). Add an LRU cap when search or
  serialisation reads whole histories.
- **Runtime scrollback changes and Cmd+K.** Ghostty's runtime scrollback
  setter and its clear screen (erase the active area, keep the prompt row)
  have no engine API yet; their ported tests are marked `[later: plan 2]`.
  Plan 2 adds them with the app feature.
- **Damage.** `take_damage` reports the rows changed since the last call,
  and full damage on scroll. Cursor moves mark rows only when the cursor
  changes row; the renderer draws the cursor itself and must redraw its
  old and new cell on a move along the row. The renderer plan confirms
  this contract; the ported damage tests are `[later: plan 2]`.
- **The viewport is app state.** Scrolling back, the scroll position on new
  output and the 34 viewport tests belong to the renderer.

For the alacritty_terminal safety net adapter:

- It is 3 to 4 times kimbo-vt's memory per cell (27 bytes against 8.5) and
  has no compression, so with it the 10-tab bar holds only with short
  scrollback; tabs should cap scrollback lower while it runs.
- It is 4.8 times slower than kimbo-vt on plain ASCII, 1.5 times on
  SGR-heavy output and 3 times on the `cat` mix (181 MiB/s). That is still
  above the 1b bar of 60 MB/s end to end, so the adapter can host the app,
  just not at Kimbo's speed.
- It has no stable row ids, OSC 133 prompt marks or OSC 7 working
  directory as kimbo-vt exposes them, so features built on those (prompt
  jumps, click to move, hover links by row id) need a fallback or stay off
  under the adapter. The trait should make them optional.
- The differential harness only covers kimbo-vt against Ghostty; nothing
  checks the adapter's grid, so it should be treated as best effort.

Recordings: the recording tool and its scrubber are ready (Task 15 and 16),
and only a synthetic shell recording is committed. The owner records the
daily programs next; each scrubbed file is committed only after the owner
approves it.

## Deferred review minors

Fixed in this task:

- The differential fuzz target's `alt ED 22` filter now also requires an
  ED 22 in the input (`CSI 22 J` or `CSI ? 22 J`), and the
  `differences.toml` entry notes that the target accepts the class.
- The scrub fuzz oracle checks cross-punctuation windows of the email
  local part and the home folder after `/Users/`, and reads the primary
  screen while the alternate screen is active.
- The `make-seeds` run command matches `docs/fuzzing.md`.
- The `PUBLIC_TLDS` doc comment and `docs/recording-sessions.md` are
  re-wrapped.
- Task 14b: the compressed twin test has a seed with 2,000 lines of
  scrollback, in a test of its own so it runs beside the other seeds; the
  rewidth comment is softened. `memory_bytes` already counted
  `size_of::<Page>()` for a kept decoded copy (`Page::memory_bytes` starts
  with it), so the doc comment now says so instead of adding it twice.
- Task 2: `size_of::<Page>()` counted twice: true for every uncompressed
  page and the spare page, which are stored inline. Fixed with a test;
  `memory_bytes` now equals the heap delta (see Memory).
- Task 6: `scroll_above` cost per line with a status line (fixed by the
  profiling pass above).

Carried to plan 2:

- Task 4: damage includes vertical cursor moves only; the renderer plan
  confirms the contract.
- Task 7: `scrolls_into_scrollback` keys on the alternate screen being
  active, not on "no scrollback"; revisit with the runtime scrollback setter.
- Task 8: no differential case for app-set default colours followed by an
  OSC 10, 11 or 12 query; the app sets them, so plan 2 tests it end to end.
- Task 14b: no cap on decoded copies of compressed pages; plan 2 calls
  `compress_cold` again and adds an LRU cap with search.

Carried to stage 2:

- Task 6: reusing rows in place on scroll (the rest of the `parse_ascii`
  gap, see above).
- Task 9: port-index misses ports without a `// Ghostty:` comment (41
  parser lines) and path-qualified names; worth fixing when stage 2 adds
  more ports.
- Task 10: `new_page_stride` is quadratic in the page count for a
  scrollback of 0 (bounded by the screen height, so a few pages).
- Task 10 (kimbo-vt keeps exactly N lines of scrollback by design):
  `compare_dumps_at_limit` accepts a shorter Ghostty history whenever
  kimbo-vt is at its limit, which could hide a `CSI 3 J` difference
  within one page; stage 2's resize form for
  `differences.toml` is the place to tighten it.
- Task 13: XTSHIFTESCAPE is not in the state differential, and the paste
  differential builds `PasteOptions` by hand; both are covered by ported
  tests and unit tests.

Accepted (no change), with the reason:

- Task 1: the port-index mark regex stops at the first `]`, write mode
  drops stale marks silently, and the awk keys on a trailing `" {`: the
  index is regenerated with `port-index.sh` and checked by
  `port-index.sh --check` (also the `port_index` test), and a mangled mark
  fails that check.
- Task 2: intern tables hash with a fixed-key SipHash: styles and links are
  program input, but a collision only costs a duplicate entry, never a
  wrong cell. The row index and hyperlink cell map now use a faster
  multiply hash: their keys are row ids the engine hands out in order and
  cell indexes within one page, values a program does not pick.
- Task 2: erase clamps out-of-range columns while `set_char` panics: the
  terminal layer clamps before either is called.
- Task 3: a redundant `run_keep` in one test and the CAN and SUB execute
  note: test-only and documented in the parser.
- Task 4: the interim resize copied rows: superseded by Task 10's resize
  and reflow, which keep row ids and work page by page.
- Task 4: `Config` literals in tests and a double `Style` compare: the
  tests now build `Config` with `..Config::default()`; the compare is not
  on a hot path.
- Task 5: `benches/inputs.rs` is also a bench target (autobenches), MiB/s
  against MB/s wording, the `BlockHollow` comment and the weak two-terminal
  memory check: cosmetic; the perf doc says MiB/s throughout and the
  memory example measures each engine on its own.
- Task 5b: style table batch against per-cell divergence (documented),
  stale duplicates in the recent-styles cache (harmless, a cache), test
  comment wording, a dirty mark on an empty run (a redraw of an unchanged
  row at most).
- Task 6: `debug_check_integrity`: `assert_refs_consistent` and the row
  index checks in the twin and random-edit tests cover the same ground.
- Task 6, 8 and 10: `needless_update` allows in test helpers: the helpers
  spell out every field on purpose.
- Task 7: duplicate ports (full reset, per-screen saved cursor), the
  `print_invoke_charset_single` G2 port marked partial, the tab stop
  capacity proxy, unique entry names in `differences.toml` and the alt
  shrink on resize: the duplicates test the same thing twice, the rest is
  covered by ported tests and the differential resize suite.
- Task 8: `set_default_*` docs should say no `ColorsChanged` event fires:
  true and minor; plan 2 reads the code.
- Task 9: a zero-width character attached with mode 2027 off dirties its
  row, and `print` goes through a one-element `print_chars`: a redundant
  redraw and a few nanoseconds on a rare path.
- Task 10: `BG_FILL` carried through `with_content`, `RowMut::set_wide`
  public, header nits: correct as they are.
- Task 11: `Page::decorate` clones the link per run (only for linked text),
  and a test helper uses `Redraw::True` instead of the default.
- Task 13: the 57 second input differential stays one test: it runs on the
  `vt-reference (macos)` CI job only, and splitting it would not shorten
  that job.
- Task 14b: the 200x50 compression timings were noisy (load during the
  run); the 80x24 numbers carry the conclusion.
- The root `kimbo-next` GUI window tests flake under load: the controller
  reruns them; they do not touch the engine.
