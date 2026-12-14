# kimbo-vt performance checkpoint 1

First measurement of kimbo-vt against Ghostty and alacritty_terminal, at the
end of plan 1 Task 5 (storage, parser and the basic terminal operations only:
every character is one column wide, no modes, no reflow).

- Machine: Apple M4 Pro, 12 cores, 48 GB, macOS 27.0.1.
- Toolchain: Rust 1.100.0, Zig 0.17.1 (Homebrew).
- kimbo-vt: branch `feat/kimbo-vt-core`, on top of 784f57c (checkpoint 1)
  and after the Task 5b print-path commits (throughput section of Task 5b
  and the memory table).
- Ghostty: libghostty-vt vt-1.0.2, commit
  573c4a21e02311ae87844af26b6a7a179f82858e, built `ReleaseFast` by the
  `libghostty-vt` crate at git revision 1f92d006 (see "The Ghostty reference
  build" below).
- alacritty_terminal 0.26.0.

## Throughput

Every engine gets a fresh 80x24 terminal with 10_000 lines of scrollback per
iteration (created outside the timed part) and the input in 64 KiB chunks,
the size of the app's PTY reads. Inputs are generated in code
(`crates/kimbo-vt/benches/inputs.rs`), identical for all three engines.
Criterion medians, MiB/s:

| bench | input | kimbo-vt | Ghostty | alacritty |
|---|---|---|---|---|
| `parse_ascii` | 16 MiB of printable ASCII lines, 0 to 120 columns | 212 | 1122 | 176 |
| `parse_sgr_heavy` | 16 MiB of `ls --color -l` style output | 146 | 331 | 192 |
| `parse_unicode` | 16 MiB of CJK, emoji, accented and Greek/Cyrillic text | 169 | 478 | 130 |
| `feed_cat_238mb_equivalent` | 238 MB of a mix (70 % ASCII, 20 % SGR, 10 % Unicode) | 189 | 731 | 185 |

Peak memory during `feed_cat_238mb_equivalent`: kimbo-vt 6.5 MiB
(`memory_bytes`), Ghostty 6.6 MiB (`resident_bytes`).

`parse_unicode` matters because kimbo-vt's parser prints non-ASCII one code
point at a time; with every character still one column wide it is 20 % slower
than ASCII, while Ghostty is 2.3 times slower on it than on its own ASCII
path. Width and grapheme handling (Task 9) will cost kimbo-vt more here.

The table above is checkpoint 1. Task 5b made the print path faster; see
"Print-path throughput (Task 5b)" below for the current numbers.

Run them:

```sh
cd kimbo-next
# kimbo-vt only, no Zig
cargo bench -p kimbo-vt --bench throughput
# all three, needs Zig (vt-reference is its own workspace)
cargo bench --manifest-path tools/vt-reference/Cargo.toml --bench engines
```

## Print-path throughput (Task 5b)

Same benches, same machine, all three engines in one run of
`cargo bench --manifest-path tools/vt-reference/Cargo.toml --bench engines`
(Criterion medians, MiB/s).
"Before" is kimbo-vt at ec948ca measured on the same day. The machine was
not idle during these runs (load average 8 to 14 from other work), so
individual numbers move by several percent between runs; the
`feed_cat_238mb_equivalent` pair comes from a rerun of that group alone,
because the first run of it was disturbed (kimbo-vt spread 271 to 449 MiB/s).

| bench | kimbo-vt before | kimbo-vt after | Ghostty (same run) | after / Ghostty time | alacritty |
|---|---|---|---|---|---|
| `parse_ascii` | 222 | 959 | 1107 | 1.15x | 129 |
| `parse_sgr_heavy` | 147 | 291 | 319 | 1.10x | 194 |
| `parse_unicode` | 172 | 253 | 454 | 1.80x | 75 |
| `feed_cat_238mb_equivalent` | 195 | 573 | 721 | 1.26x | 182 |

The target was at most 1.5 times Ghostty's time on `parse_ascii` and
`feed_cat_238mb_equivalent` with no regression elsewhere: met, with
`parse_sgr_heavy` and `parse_unicode` also faster than before. Ghostty
still does width and grapheme work on `parse_unicode` that kimbo-vt does
not do yet (Task 9).

Peak memory during `feed_cat_238mb_equivalent`: kimbo-vt 6.56 MiB
(`memory_bytes`, was 6.51), Ghostty 6.64 MiB. These two kimbo-vt numbers
are from before the Task 17 fix to `memory_bytes`, which counted some
page structs twice; the corrected figure is 0.08 MiB lower (6.48 MiB, see
the stage 1 checkpoint below). The extra 50 KiB is the
per-page list of recent styles (136 bytes a page, counted for every page
slot the page deque has reserved).

### Profiles

Tool: Instruments Time Profiler through `xctrace record --template 'Time
Profiler'` (1 ms sampling), on the bench binary built with debug info
(`CARGO_PROFILE_BENCH_DEBUG=true`) and run with `--profile-time`, then
self time per function from `xctrace export`. Inlined code counts toward
the function it was inlined into (`Terminal::feed` or `Parser::advance`
hold the parser, the stream dispatch and the terminal's print loop).

Before, `parse_ascii`:

| self time | function |
|---|---|
| 29.6 % | `Page::release_cell` (once per printed cell) |
| 28.6 % | `Page::set_char` (once per printed cell) |
| 17.9 % | `Page::acquire_style` (once per printed cell) |
| 16.1 % | `Parser::advance` (parser, dispatch, print loop inlined) |
| 1.4 % | `PageList::enforce_limit` |
| 1.1 % | `PageList::push_row` |

So three quarters of the time went to per-cell storage bookkeeping:
releasing the old cell, taking a style reference and marking the row dirty,
for every byte. The parser itself was a sixth.

After, `parse_ascii` (the remaining 15 % is input generation in the
profiling harness):

| self time | function |
|---|---|
| 35.5 % | `Parser::advance` (parser, dispatch, print loop inlined) |
| 18.4 % | `Page::write_ascii` (one call per row segment) |
| 10.3 % | `PageList::enforce_limit` (scrollback eviction, once per line) |
| 4.8 % | `PageList::push_row` |
| 3.6 % | `memset` (blank rows scrolled in) |
| 1.9 % | `Page::acquire_style` |

After, `feed_cat_238mb_equivalent`:

| self time | function |
|---|---|
| 43.3 % | `Parser::advance` |
| 13.6 % | `Page::write_ascii` |
| 8.0 % | `Page::acquire_style` |
| 4.7 % | `PageList::enforce_limit` |
| 4.5 % | `Parser::advance_csi_param` |
| 3.2 % | `apply_sgr` |
| 3.1 % | `PageList::push_row` |
| 2.3 % | `Page::write_chars` |
| 1.2 % | SipHash (style interning misses) |

### What changed

- ASCII runs are written a row segment at a time (`Page::write_ascii`):
  the old cells are checked for references in one branch-free pass and
  released only if any holds one, the style is acquired once with a
  reference count of the run length, and the row is marked dirty once.
  Erase does the same.
- A `Cell` is one `u64` internally (still 8 bytes, same accessors), so a
  run is a template ORed with each byte and the reference check is a mask;
  both loops vectorize.
- Well-formed non-ASCII UTF-8 is decoded in one pass (checked against std
  for every lead and second byte) and handed to the terminal in batches
  through `Perform::print_chars`, written like an ASCII run. Ill-formed or
  cut-off sequences still go through the DFA decoder.
- A page remembers its eight most recent styles instead of one, so output
  that cycles through a few styles rarely hashes.
- `ESC [` enters csi_entry directly and csi_entry digits, `;` and final
  bytes take the csi_param fast path; a test checks this against the
  transition table byte by byte.

What is left, for later passes: per-line costs (scrollback eviction and
blank-row setup, about 15 % on `parse_ascii`), and the stream dispatch
inside `Parser::advance`. Ghostty reuses page rows on scroll; kimbo-vt
appends a row and evicts one, which the profile shows is now the largest
cost after the parser.

## Memory

`cargo run --manifest-path tools/vt-reference/Cargo.toml --release --example memory`.
Two sizes (80x24 and a wide 200x50 window), 10_000 lines of scrollback,
two loads: an idle shell (a coloured prompt, no history) and full
scrollback (8 MiB of the `cat` mix, far more than 10_000 lines).

How each engine is measured:

- kimbo-vt: `Terminal::memory_bytes()` (allocated capacity of pages, row
  metadata, intern tables and the spare page). A counting global allocator
  agrees within 1 %.
- Ghostty: its own memory query (`resident_bytes`, both screens). Its pages
  do not come from Rust's allocator, so this is the only view. Page-granular.
- alacritty: live heap bytes the terminal added, from a counting global
  allocator. It has no memory query.

Bytes per cell divides by the rows the engine kept (scrollback plus screen)
times the columns.

The kimbo-vt full-scrollback rows use the corrected `memory_bytes` of
Task 17 (each page struct counted once, equal to the counting allocator's
heap delta); before that fix they read 6.56 MiB and 15.91 MiB.

| engine | size | load | memory | rows kept | bytes/cell |
|---|---|---|---|---|---|
| kimbo-vt | 80x24 | idle | 0.04 MiB | 24 | (23.7, fixed overhead) |
| Ghostty | 80x24 | idle | 0.39 MiB | 24 | (213, one whole page) |
| alacritty | 80x24 | idle | 2.09 MiB | 24 | (1141) |
| kimbo-vt | 80x24 | full | 6.48 MiB | 10_024 | 8.5 |
| Ghostty | 80x24 | full | 6.64 MiB | 9_873 | 8.8 |
| Ghostty | 80x24 | full, compressed | 1.58 MiB | 9_873 | 2.1 |
| alacritty | 80x24 | full | 20.90 MiB | 10_024 | 27.3 |
| kimbo-vt | 200x50 | idle | 0.10 MiB | 50 | (10.7) |
| Ghostty | 200x50 | idle | 0.39 MiB | 50 | (41.0) |
| alacritty | 200x50 | idle | 2.46 MiB | 50 | (258) |
| kimbo-vt | 200x50 | full | 15.83 MiB | 10_050 | 8.3 |
| Ghostty | 200x50 | full | 16.41 MiB | 9_977 | 8.6 |
| Ghostty | 200x50 | full, compressed | 2.01 MiB | 9_977 | 1.1 |
| alacritty | 200x50 | full | 48.75 MiB | 10_050 | 25.4 |

"Compressed" is Ghostty after `compress(Full)`, its cold-scrollback
compression. kimbo-vt had none at this checkpoint; Task 14b added it (see
"Compressed cold scrollback (Task 14b)" below: 1.05 MiB and 1.28 MiB).

Ten tabs, engine only (10 x one tab with full scrollback): kimbo-vt 65 MiB at
80 columns, 158 MiB at 200 columns uncompressed. With Ghostty-style
compression the same would be about 16 MiB and 20 MiB; with kimbo-vt's own,
since Task 14b, 10.5 MiB and 12.8 MiB.

## Is kimbo-vt on track?

- **Cell storage: yes.** A cell is 8 bytes; with row metadata and intern
  tables a full scrollback costs 8.3 to 8.5 bytes per cell, slightly below
  Ghostty uncompressed and a third of alacritty. An idle tab is tiny (40 KiB
  at 80x24).
- **Throughput: yes, after Task 5b** (stage 1 numbers: "Stage 1
  checkpoint (Task 17)" below). At checkpoint 1 kimbo-vt reached 150
  to 210 MiB/s, a factor of five behind Ghostty on ASCII. After the
  print-path pass it was within 1.15 times Ghostty's time on plain ASCII
  (Task 5b). At the stage 1 checkpoint, with every stage 1 feature on the
  print path, it is 1.30 times on plain ASCII, 1.16 times on SGR heavy
  output, 1.33 times on the `cat` mix and 1.8 times on Unicode (now with
  width and grapheme work), 257 to 869 MiB/s; the checkpoint bar of 1.25
  times on ASCII is missed (see the checkpoint section).
- **"10 tabs under 200 MB" with full scrollback: needs compression.** The
  pass bar counts the whole app, and an idle tab may already use up to
  120 MB. That leaves about 80 MB for nine more tabs, under 9 MB a tab for
  engine, renderer and everything else. Full scrollback is 6.5 MiB a tab at
  80 columns (barely fits, with nothing left for rendering) and 15.8 MiB at
  200 columns (does not fit: the engines alone would need 158 MiB). So full
  scrollback cannot meet the bar without compression, and per the design,
  compressed cold scrollback moves into stage 1 (a new task after Task 14).
  Ghostty's numbers show the size of the win: 1.6 to 2 MiB a tab compressed.
  Task 14b did it: a hidden, idle tab with full scrollback is 1.05 MiB at 80
  columns and 1.28 MiB at 200 after `compress_cold`, below Ghostty's
  compressed size.

## Compressed cold scrollback (Task 14b)

`Terminal::compress_cold()` compresses every page that is entirely history
(no row in the active area) and frees the spare page; the app calls it when
a tab is hidden and idle. Nothing compresses on its own. How it works is in
the module docs of `crates/kimbo-vt/src/storage/compress.rs`; in short:

- Codec: `lz4_flex` 0.14.2, block format, with only the `safe-encode` and
  `safe-decode` features (plus `alloc`), so the crate itself forbids unsafe
  code. No other codec was measured: LZ4 with byte planes already lands
  below Ghostty's compressed size.
- A cold page keeps its row metadata (16 bytes a row: id, wrap and prompt
  marks) uncompressed, so row ids, `row_y`, eviction, the row index and
  prompt walks never decode. Cells, the intern tables (values, reference
  counts, free lists, hash index) and the hyperlink map are serialised
  explicitly and compressed as one LZ4 block.
- Cells go in as eight byte planes (each cell's lowest byte, then each
  cell's second byte, and so on). Without the planes the same full tab
  compresses to 1.68 MiB at 80 columns and 2.04 MiB at 200, instead of
  1.05 and 1.28.
- Reading a cold page's cells decodes it into a copy the page keeps, so a
  hover over old history costs one page (about 41 KiB of cells at 80
  columns plus its tables) and later reads of that page are free; a full
  dump decodes everything. `memory_bytes` counts the copies, and the next
  `compress_cold` drops them without compressing again. Writing to a cold
  page makes it hot for good (only the newest history row is ever written).
  Evicting a cold page frees it without decoding.
- Resizes work page by page: a width change without reflow decodes,
  changes and recompresses one page at a time; a reflow decodes one old
  page at a time and compresses each new page once it is full and all its
  rows came from compressed pages.

Memory, from

    cargo run --manifest-path tools/vt-reference/Cargo.toml --release --example memory

(same workloads as the memory table above; deterministic, measured at any
load):

| size | load | kimbo-vt | kimbo-vt compressed | Ghostty | Ghostty compressed |
|---|---|---|---|---|---|
| 80x24 | idle | 0.04 MiB | 0.04 MiB | 0.39 MiB | |
| 80x24 | full | 6.48 MiB | 1.05 MiB (16 %, 1.4 bytes a cell) | 6.64 MiB | 1.58 MiB |
| 200x50 | idle | 0.10 MiB | 0.10 MiB | 0.39 MiB | |
| 200x50 | full | 15.83 MiB | 1.28 MiB (8 %, 0.7 bytes a cell) | 16.41 MiB | 2.01 MiB |

An idle tab has no page that is entirely history, so nothing changes. Of
the 1.05 MiB at 80 columns, 0.16 MiB is the uncompressed row metadata. The
counting allocator's heap delta agrees with `memory_bytes` within 0.01 MiB.
Reflowing the compressed full tab to one
column less peaks at 1.58 MiB of heap at 80 columns (2.02 MiB at 200) and
leaves 1.20 MiB (1.37 MiB): history stays compressed through the resize
instead of growing back to 6.5 MiB.

The test `compress_cold_shrinks_memory` (link-heavy input: a link on most
rows) asserts at most 35 % and measures 19.8 % at 80 columns and 11.9 % at
200.

Timings, `cargo bench -p kimbo-vt --bench compress` (Criterion medians):

Run started at a 1-minute load of 3.7; other work pushed it to 17.8 by the
end, so the 200x50 rows (run last, wide spreads) are noisy. 10_024 and
10_050 rows are 157 pages.

| bench | 80x24 | 200x50 |
|---|---|---|
| `compress_10k_lines` (one `compress_cold` of a full tab) | 2.13 ms (14 us a page) | 3.66 ms (23 us a page) |
| `decompress_on_scroll/cold` (text of every history row, newest first, all pages compressed) | 10.43 ms | 20.4 ms (17.8 to 24.0) |
| `decompress_on_scroll/hot` (same walk, uncompressed) | 3.53 ms | 6.58 ms (5.9 to 7.5) |
| decode cost, (cold minus hot) / 157 pages | 44 us a page | about 88 us a page |
| `hover_one_row/cold` (one row's text, its page compressed) | 45.8 us | 62.7 us |
| `hover_one_row/hot` | 1.4 us | 0.43 us |

So compressing a hidden tab takes 2 to 4 ms, and the first read of a
compressed page (a hover, or the renderer reaching it while scrolling
back) costs about 45 to 90 us once, well inside a frame; scrolling back
through the whole compressed history costs about 7 to 14 ms of decoding
in total.

## Stage 1 checkpoint (Task 17)

All three engines re-benched at the end of plan 1, on
`feat/kimbo-vt-core` after the profiling pass below. Same machine and
toolchain as above.
`cargo bench --manifest-path tools/vt-reference/Cargo.toml --bench engines`
was run three times in a row and each number is the best of the three
Criterion medians. The 1-minute load average was 3.97 at the start of the
first run, 3.72 and 3.36 between runs and 3.60 at the end (the bar for
trusted numbers is below 4); the three runs agree within 1 to 3 %.

New workload, `parse_status_line`: 16 MiB of the ASCII lines with a
scrolling region over every row but the last (`CSI 1;23 r`), and every
eighth line the last row redrawn in reverse video (save cursor, move there,
write, erase to the end, restore), as a shell prompt or tmux status line
does while output scrolls above it. It is in the throughput bench, the
three-engine bench and the memory example.

Times (ms) and MiB/s, with the change since checkpoint 1 (Task 5):

| bench | kimbo-vt | Ghostty | kimbo-vt / Ghostty time | alacritty | kimbo-vt at Task 5 | change since Task 5 |
|---|---|---|---|---|---|---|
| `parse_ascii` | 18.42 ms, 869 MiB/s | 14.17 ms, 1129 MiB/s | 1.30x | 87.7 ms, 183 MiB/s | 212 MiB/s | 4.1 times faster |
| `parse_sgr_heavy` | 55.6 ms, 288 MiB/s | 48.1 ms, 333 MiB/s | 1.16x | 83.1 ms, 193 MiB/s | 146 MiB/s | 2.0 times faster |
| `parse_unicode` | 62.2 ms, 257 MiB/s | 34.5 ms, 464 MiB/s | 1.80x | 122.9 ms, 130 MiB/s | 169 MiB/s | 1.5 times faster |
| `parse_status_line` | 42.7 ms, 375 MiB/s | 19.1 ms, 836 MiB/s | 2.23x | 91.6 ms, 175 MiB/s | (new) | |
| `feed_cat_238mb_equivalent` | 416 ms, 546 MiB/s | 312 ms, 727 MiB/s | 1.33x | 1252 ms, 181 MiB/s | 189 MiB/s | 2.9 times faster |

`parse_unicode` now includes width and grapheme work (Task 9), which it did
not at Task 5. Peak memory during `feed_cat_238mb_equivalent`: kimbo-vt
6.48 MiB (`memory_bytes`, after the fix that counts each page struct
once), Ghostty 6.64 MiB.

Against the bar the owner set for this checkpoint (`parse_ascii` within
1.25 times Ghostty's time, `parse_unicode` at most 63 ms): `parse_unicode`
is under 63 ms (62.2), and `parse_ascii` is 1.30 times Ghostty's time,
over the 1.25 bar. The previous
measurement, at a021a57 under a load of 2.4 to 5.8, was 18.28 ms and about
1.27 times; kimbo-vt has not moved, Ghostty measured slightly faster here.

### Profiling pass

Tool: Instruments Time Profiler through `xctrace record --template 'Time
Profiler'`, same method as the Task 5b profiles (bench binary built with
`CARGO_PROFILE_BENCH_DEBUG=true`, run with `--profile-time 10`, self time
per function from `xctrace export`).

`parse_status_line` before the fix (99.6 ms on the three-engine bench at a
1-minute load of 5.3, Ghostty 19.4 ms in the same run):

| self time | function |
|---|---|
| 28.4 % | `Page::move_cells` |
| 10.1 % | `Parser::advance` |
| 10.3 % | SipHash (row index map) |
| 5.2 % | `Page::write_ascii` |
| 4.7 % | `Page::erase` |
| 4.6 % | `RowIndex::rebuild` |
| 4.5 % | `RowIndex::remove_at` |
| 3.1 % | `PageList::row_meta` (rebuild reads) |

`scroll_above`, the scroll under a pinned row, told the row index about
each row it moved down and then about the new blank row. So every line that
reached history went into the index's map of moved rows, which filled and
was rebuilt from every row again and again. What changed:

- `scroll_above` tells the row index one insertion: the new row continues
  the run of history above it and only the rows below it (the status row)
  change places. History stays one run; no rebuild runs at all. A new test,
  `region_scroll_under_a_status_line_keeps_history_in_one_run`, failed
  before with 279,841 rebuild row reads over 40,000 lines.
- The row index map and the hyperlink cell map hash their keys (row ids,
  handed out in order, and cell indexes within one page: values the engine
  makes, not ones a program picks) with one multiply instead of SipHash.
  `RowIndex::remove_at` skips the lookup when the map is empty, the usual
  case.
- A whole-row move between two rows checks the destination for references
  in one branch-free pass and only then releases; the source's hyperlink
  check no longer stops at the first linked cell (a search loop that does
  not vectorize).
- The new blank row is not erased a second time when the pen has the
  default style: its cells are already empty.

Step by step, `parse_status_line` on the kimbo-vt only bench: 99.6 ms
before (the three-engine run above: both benches use the bench id
`parse_status_line/kimbo-vt` in the same Criterion folder, so it was also
the kimbo-only baseline), 63.9 ms after the multiply hash, the
`remove_at` shortcut and the destination check (load 3.95), 52.5 after the
row index insertion (load 5.7), 45.5 after skipping the second erase (load
4.05), 42.6 after the hyperlink check (load 3.94). Loads are the 1-minute
average read next to each run.

Before and after in one sitting, to take the load out of the comparison:
the bench binary built at 13f863c (before) and at 820e3b4 (after), run
alternately three times each with `--warm-up-time 1 --measurement-time 4`,
best median of three, 1-minute load 6.8 to 9.4 throughout (the machine was
busy):

| bench | before (13f863c) | after (820e3b4) |
|---|---|---|
| `parse_status_line` | 96.6 ms | 42.8 ms (2.26 times faster) |
| `parse_ascii` | 19.09 ms | 18.52 ms (3 % faster) |

After, `parse_status_line`:

| self time | function |
|---|---|
| 19.3 % | `Parser::advance` |
| 11.0 % | `Page::move_cells` (the status row copied down one row per line) |
| 9.4 % | `Page::write_ascii` |
| 5.4 % | `memmove` |
| 4.3 % | `Page::acquire_style` |
| 4.2 % | `memset` |
| 3.2 % | `PageList::append_row_cells` |
| 3.1 % | `PageList::evict_oldest` |

What is left there: Ghostty rotates row pointers inside a page, while
kimbo-vt keeps a page's cells in row order and so copies the status row
down by one row on every line.

`parse_ascii` (profile after the changes):

| self time | function |
|---|---|
| 41.1 % | `Parser::advance` (parser, dispatch, print loop inlined) |
| 17.0 % | `Page::write_ascii` |
| 8.4 % | `PageList::evict_oldest` |
| 7.8 % | `PageList::append_row_cells` |
| 4.1 % | `Perform::execute` (CR, LF) |
| 3.6 % | `memset` (the new row's cells) |
| 3.1 % | `PageList::append_row` |
| 3.1 % | `PageList::scroll_up` |
| 2.4 % | `Page::acquire_style` |

No single function stands out. The per-line work (append a row, clear its
cells, evict the oldest row, keep the row index) is about a quarter of the
time, spread over small functions whose cost is mostly touching the oldest
page's memory. Getting `parse_ascii` under 1.25 times Ghostty means reusing
the evicted row in place, as Ghostty does, instead of appending and
evicting: a change to how the page list grows, left for stage 2 rather than
done at the checkpoint.

### Memory with the status-line workload

`cargo run --manifest-path tools/vt-reference/Cargo.toml --release --example memory`,
8 MiB of the status-line input, 10,000 lines of scrollback:

| size | kimbo-vt | kimbo-vt compressed | Ghostty | Ghostty compressed | alacritty |
|---|---|---|---|---|---|
| 80x24 | 6.48 MiB (8.5 B a cell) | 0.91 MiB | 6.64 MiB | 1.67 MiB | 20.90 MiB |
| 200x50 | 15.84 MiB (8.3 B a cell) | 1.30 MiB | 16.41 MiB | 2.18 MiB | 48.75 MiB |

The same as full scrollback of the plain mix: the pinned row costs nothing
extra once history is one run in the row index.

`memory_bytes` correction at this checkpoint: it counted the `Page` struct
of every uncompressed page and of the spare page twice (once in the slot or
list size, once in the page's own count), a deferred Task 2 minor. Fixed,
with a test; `memory_bytes` now equals the counting allocator's heap delta.
The full-scrollback rows of the tables above were measured before the fix
and read 0.08 MiB high; they now show the corrected numbers, 6.48 MiB at
80x24 (8.5 bytes a cell) and 15.83 MiB at 200x50 (8.3), and the
`feed_cat_238mb_equivalent` peak is about 6.48 MiB.
Compressed sizes and idle tabs do not change (0.04 MiB, 0.10 MiB).

## The Ghostty reference build

`tools/vt-reference` uses the `libghostty-vt` crate (uzaaft/libghostty-rs),
which builds Ghostty from source with Zig and links it statically. It is
its own workspace with its own lockfile, outside the kimbo-next workspace,
so building the app never fetches that git dependency or needs Zig.

- The published `libghostty-vt` / `libghostty-vt-sys` 0.2.2 build Ghostty
  a887df42c56f6de86c0fe6da9c4eeca37931e083 (July 2026, 1.3.2-dev, 2333
  commits before vt-1.0.2, Zig 0.15), and their checked-in bindings do not
  match the vt-1.0.2 C API (the `Style`, `StyleColor` and `GridRef` layouts
  and 54 functions differ, checked by regenerating the bindings from the
  vt-1.0.2 headers with the crate's own `gen-bindings` tool). Linking 0.2.2
  against vt-1.0.2 would be unsound.
- So the dependency is the crate's git revision
  1f92d006287fd02db4c38f2d466b35289bd3ab86 ("vt-sys: update to vt-1.0.2"),
  whose `build.rs` pins Ghostty 573c4a21e02311ae87844af26b6a7a179f82858e and
  whose bindings declare the same functions as the vt-1.0.2 headers. The
  build clones that exact commit; `git rev-parse HEAD` in its
  `OUT_DIR/ghostty-src` gives 573c4a21, and the test
  `reference_is_ghostty_vt_1_0_2` checks the linked library reports 1.0.2.
- Zig: Ghostty vt-1.0.2 requires 0.17.x (`minimum_zig_version = "0.17.0"`;
  its `requireZig` accepts the same major and minor, patch at least 0). We
  use **0.17.1**: `brew install zig` (Homebrew's `zig` is 0.17.1) locally,
  `mlugg/setup-zig` with `version: 0.17.1` in CI (job `vt-reference (macos)`
  in `.github/workflows/next.yml`). The build also fetches Ghostty's Zig
  package dependencies, so it needs the network the first time.

## The differential harness

`vt_reference::compare(cols, rows, bytes)` and
`differential_case(name, cols, rows, bytes)` run both engines and diff their
`GridDump`s. Notes on what is compared:

- Scrollback (by design): kimbo-vt keeps exactly N lines. Ghostty vt-1.0.2
  removes whole pages from the top while its history is over N, so once
  past the limit it keeps fewer than N (between N minus one page and N; at
  8 columns a page holds about 5000 rows). The design assumed Ghostty keeps
  at least N. `compare_dumps_at_limit` allows for exactly that case: when
  kimbo-vt is at the limit and Ghostty holds fewer rows, the newest rows
  both kept are compared. Any other history length difference is reported.
- `differences.toml` entries record the exact diff lines of their case; any
  other line fails it. Pending entries pass but are printed and listed by
  `pending_differences_are_listed`.
- Not compared (`GridDump` has no field for them yet): the protected flag,
  semantic prompt marks, Kitty images, pending wrap. Ghostty's unfocused
  `BlockHollow` cursor reads as `Block`.
