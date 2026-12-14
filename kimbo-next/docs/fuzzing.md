# Fuzzing kimbo-vt

Three cargo-fuzz targets live in `kimbo-next/fuzz/`, a crate of its own
(excluded from the kimbo-next workspace: it needs nightly Rust, and the
differential target needs Zig 0.17.1 for libghostty-vt).

| Target | What it runs | Fails when |
| --- | --- | --- |
| `feed` | Arbitrary output, resizes (reflow), cold scrollback compression, the link API (`row_id_at`, `row_y`, `row_text`, `line_text`, `hyperlink_at`) and the input encoders (keys, mouse, paste, focus) on one terminal of 1x1 to 160x60, with 10_000 or 64 lines of scrollback and either grapheme width method | a panic; a dumped row that is not `cols` cells; the cursor outside the grid; storage reference counts that disagree with the cells; `compress_cold` changing the dump; `row_y` not giving back the row of `row_id_at` |
| `differential` | Arbitrary bytes through kimbo-vt and Ghostty (vt-1.0.2) at 80x24 with `vt_reference::compare` | any difference that `differences.toml` does not record for exactly that input |
| `scrub` | Arbitrary output with a made-up identity (`jdoe`, `/Users/jdoe`, `jdoe-mbp`, `Jana Roe`, `jana.roe@mail.test`) spliced in at random offsets, plain, upper case, percent-encoded or split by an SGR, in up to three frames with resizes, scrubbed as `vt-record scrub` does | a panic; a frame whose byte length changed; the self-check passing (nothing left in the bytes, nothing on screen) while an independent replay of the output still shows a literal or a four-character piece of `jdoe`, `jdoe-mbp`, `jana roe`, the email's local part `jana.roe` or the end of `/users/jdoe` (`rs/j`, `s/jd`, `/jdo`) at the end of a frame, on the active screen or, while the alternate screen is active, the hidden primary screen |

The input formats of `feed` and `scrub` are in `fuzz/src/lib.rs`
(`run_feed`, `run_scrub`). `differential` takes the bytes as they are.
The `scrub` oracle has tests of its own (`cargo +nightly test --lib` from
`kimbo-next/fuzz`).

## Setup

```sh
rustup toolchain install nightly --profile minimal
cargo +nightly install cargo-fuzz --locked
```

## Running

From `kimbo-next/fuzz`:

```sh
export LIBGHOSTTY_VT_SYS_OPTIMIZE=ReleaseFast
cargo +nightly fuzz run -s none feed corpus/feed seeds/feed -- -max_total_time=600
cargo +nightly fuzz run -s none differential --features ghostty \
    corpus/differential seeds/differential -- -max_total_time=600
cargo +nightly fuzz run -s none scrub corpus/scrub seeds/scrub -- -max_total_time=300
```

New inputs go to `corpus/<target>/` (git-ignored); `seeds/<target>/` is
the committed seed set. A failing input is written to
`artifacts/<target>/` (git-ignored). For a `differential` finding,
`cargo +nightly run --release --features ghostty --bin compare -- <file>`
(or `-- -e '<escaped input>'`) prints the difference lines.

Two settings matter:

- `LIBGHOSTTY_VT_SYS_OPTIMIZE=ReleaseFast`. cargo-fuzz builds with debug
  info, which makes libghostty-vt-sys build Ghostty in Zig's Debug mode
  (page integrity checks on every write): 7 runs a second instead of
  about 1000.
- `-s none` (no AddressSanitizer). Linking libghostty-vt into the default
  ASan build works, but under ASan on macOS the resident memory of every
  target grows with each run (about 0.4 MB per `differential` run and
  1 MB per `feed` run, also with a 16 MB quarantine), so libFuzzer stops
  at its 2 GB limit within minutes. The same inputs run 1000 times in a
  plain release build stay flat (3.0 to 3.2 MB for kimbo-vt, 4.3 to 4.5 MB
  for Ghostty), so it is not a leak in either engine. kimbo-vt and
  vt-record forbid unsafe code, so ASan adds little for them; the targets
  still build with debug assertions (overflow checks) on.

## Seeds

`cargo +nightly run --release --bin make-seeds` writes `seeds/` from the
repository's inputs: Task 9's Unicode corpus
(`crates/kimbo-vt/tests/data/unicode-corpus.txt`) and the glitch text,
Task 4's mixed stream (`tests/support/mixed_stream.rs`), the committed
recording `tests/recordings/synthetic-shell.kvtrec` (as one stream, and for
`feed` frame by frame with its resizes), and a `features` stream that
turns on what those do not reach (alternate screen, scroll regions, OSC 8
links, OSC 7 and 133, kitty keyboard, mouse and paste modes, DECCOLM,
insert mode, no-wrap). `feed` also gets an input that fills scrollback,
compresses, reflows to 20x8 and 120x30 and runs every probe, and one with
the legacy width method at 20x5. `scrub` gets each stream with the
identity spliced in, and a link and title case. 19 files, 88 KB.

## Runs

Run on 2026-12-14 on an Apple Silicon Mac whose load average was 6 to 35
during the runs (other work shared the machine), so the rates below are
lower than the machine gives alone.

| Target | Build | Time | Runs | Result |
| --- | --- | --- | --- | --- |
| `differential` | ASan, Ghostty Debug | 1 min | about 300 | stopped: 7 runs a second (Ghostty in Debug mode), then the ASan memory growth above |
| `differential` | `-s none`, ReleaseFast | 20 s | about 400 | finding 1 |
| `differential` | `-s none`, ReleaseFast | about 360 s | 371_000 | finding 2 |
| `differential` | `-s none`, ReleaseFast | 600 s | 243_866 | no finding |
| `differential` | `-s none`, ReleaseFast, load 6 to 15 | about 60 s | about 25_000 | finding 2 again, in its DECSED form (`CSI ? 22 J`); the filter now accepts it |
| `differential` | `-s none`, ReleaseFast, load 11.3 to 5.2 | 301 s | 99_619 | no finding |
| `feed` | ASan | 2 runs of 1 to 2 min | a few hundred | stopped by the ASan memory growth (no finding) |
| `feed` | `-s none` | 637 s | 16_648 | no failure; 4 slow inputs, finding 3 |
| `feed` | `-s none` | 600 s | 22_359 | no finding |
| `scrub` | ASan | 300 s | 27_353 | no finding |
| `scrub` | `-s none` | 300 s | 67_803 | no finding |

Of the `scrub` corpus after the first run, 2242 inputs passed the
self-check and were then checked by the independent replay, and 166 were
refused by the self-check (the CLI would write nothing).

### Findings

1. **HPR and VPR with an explicit 0 moved one cell** (`CSI 0 a`,
   `CSI 0 e`). Ghostty passes the 0 through to `cursorColRelative` and
   `cursorRowRelative`, which add it: no move. kimbo-vt made it 1. Fixed in
   `terminal/cursor.rs`; regression tests
   `hpr_and_vpr_with_an_explicit_zero_do_not_move`
   (`crates/kimbo-vt/tests/terminal.rs`) and the differential cases
   `HPR zero` and `VPR zero` (`tools/vt-reference/tests/differential_edit.rs`),
   both failing before the fix. A sweep of every CSI final byte with the
   parameters `0`, `0;0`, none, `5` and `1;0` found no other case.
2. **ED 22 on the alternate screen** (minimized: `\x1b[?1049hH\x1b[22J`):
   Ghostty keeps the scrolled rows as alternate screen scrollback, kimbo-vt
   keeps none. This is the approved `alt ED 22` entry of `differences.toml`
   (page-granular pruning of a zero budget in Ghostty). Entries match one
   input exactly, so the `differential` target accepts this class for any
   input: an ED 22 (`CSI 22 J`, or its DECSED form `CSI ? 22 J`) in the
   input, the alternate screen active in kimbo-vt, and the scrollback row
   count, with kimbo-vt at 0, the only difference. Not a new entry; the
   entry's note says so. (A 300 s run at the stage 1 checkpoint hit the
   DECSED form, which the filter first missed: `\x1b[?1049hX\r\nY\x1b[?22J`
   differs the same way.)
3. **Slow `feed` inputs** (3 to 30 s each): the harness, not the engine.
   The link probe called `LineText::cell_at_byte` (a scan of the line) for
   every byte of every row, quadratic per row over 10_000 rows. It now
   probes five offsets per row; the same inputs take 7 to 30 ms.

No panic, invariant failure or scrubber leak was found. Compression is
reached: the 256 history lines of the `reflow-compress-probes` seed at 40
columns already give `compress_cold` 20 KB (64 lines of scrollback) to
62 KB (10_000 lines) to compress.
