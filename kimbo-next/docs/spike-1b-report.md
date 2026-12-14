# Spike 1b report: Kimbo's own engine in the GPUI app

Branch `feat/spike-1b-engine-in-app`. Spike 1b puts kimbo-vt, Kimbo's own
terminal engine, behind a real terminal in kimbo-next: a shell on a PTY,
drawn by GPUI, with keyboard, paste, mouse, scrolling, resize and tabs. The
alacritty engine is built in beside it as a safety net, behind a cargo
feature, so the same app and tests can run on either.

## Verdict

With real frames (commit a83773f, screen unlocked, bench window focused,
load 2.40 to 2.77, kimbo-vt) all five bars pass. One passes only at the
edge:

| Bar | kimbo-vt, real frames | Margin |
|---|---|---|
| At least 60 MB/s end to end, best of 3 | 107.6 MB/s | plenty |
| 1 idle tab under 120 MB | 54.5 MB | 65 MB |
| 10 idle tabs under 200 MB | 56.6 MB | 143 MB |
| 10 tabs with full scrollback under 200 MB | 180.7 MB | 19 MB |
| 238 MB `cat` peaks under 200 MB | 199.3 MB | **0.7 MB** |

- **The `cat` peak is not reliably under 200 MB.** The three throughput
  runs push a 200 MB file through the same path and peaked at 194.0, 204.1
  and 206.3 MB. Treat this bar as at the limit, not as a clear pass.
- **Where the peak comes from: the GPU driver.** While a Metal app draws,
  Apple's driver holds about 110 MB in the process, whatever the window
  size (113 MB for a 16 x 16 target, 126 MB at this window's size). It
  gives the memory back about a second after the last frame. A bare Metal
  program without gpui does the same, so neither gpui nor Kimbo causes it,
  and it is real memory that Activity Monitor shows while output streams.
  Kimbo's own share of the `cat` peak is therefore about 90 MB.
- **Decision (owner, 2026-12-14):** the bar stays as defined (total
  footprint), spike 1b counts as passed with this bar at the limit, and
  cutting Kimbo's own share is a phase 2 item, starting with the freed
  memory the history storage does not give back (bench doc, follow-up 1).
- **Real presenting cost what the earlier estimate said.** It adds 12 to
  24 MB over the forced-draw numbers below, inside the estimated 20 to
  35 MB. That run had idle1 at 42.1 MB, full10 at 160.0 MB and the cat
  peak at 175.8 MB.
- **Frames were real.** Every run had `window active` True and 0 forced
  draws, with 263 frames during the `cat` run. Idle runs draw only when
  something changes (2 and 11 frames).
- **alacritty was not rerun.** Its forced-draw result below already fails
  the 10 full tabs bar.

The earlier forced-draw verdict follows for reference.

| Bar | kimbo-vt | alacritty (safety net) | Verdict |
|---|---|---|---|
| At least 60 MB/s end to end, best of 3 | 111.9 MB/s (load 2.78) | 87.1 MB/s (load 2.87) | pass, both. CPU side of drawing only, no GPU present |
| 1 idle tab under 120 MB | 42.1 MB (load 3.50) | 45.0 MB (load 2.71) | provisional pass, both |
| 10 idle tabs under 200 MB | 44.4 MB (load 3.54) | 49.1 MB (load 2.74) | provisional pass, both |
| 10 tabs with full scrollback under 200 MB | 160.0 MB (load 3.14) | 331.9 MB (load 3.03) | kimbo-vt provisional pass, **alacritty fails** |
| 238 MB `cat` peaks under 200 MB | 175.8 MB (load 3.04) | 181.0 MB (load 2.64) | provisional pass, both |

All runs were at a 1-minute load under 4, on an Apple M4 Pro with 48 GB,
macOS 27.0.1, release build, commit 5792235 with a clean tree. MB is
decimal. Footprint is macOS `footprint` of the whole kimbo-next process.
Full tables and raw output are in `docs/spike-1b-bench.md`.

Why the memory bars are provisional: the Mac's screen was locked during the
runs. A locked screen occludes every window, so gpui stops drawing. The
bench therefore called gpui's `Window::draw` itself at 120 Hz (layout,
paint, row copies, text shaping) but nothing reached Metal. The footprint
leaves out the drawable pool (two or three window-sized textures, about
10 MB each on a Retina display) and gpui's in-flight instance buffers, which
together are roughly 20 to 35 MB. The margins of `cat238` (24 MB) and
`full10` (40 MB) are inside that range, so either could fail once frames are
really presented. `idle1` and `idle10` have room to spare. The throughput
number carries the same caveat: it includes the CPU side of drawing at
120 Hz but not the GPU encode and present.

### What closes spike 1b

One attempt was made with the screen unlocked (commit b0f752a, load 2.35
to 2.66). It drew 0 or 1 frames per scenario with `window active` false:
the bench window opens unfocused so typing elsewhere cannot reach its
shell, and gpui does not draw an inactive window, so that run counts as
no draw at all. Its numbers (throughput 114.1 MB/s best of 3, 238 MB cat
peak 155.4 MB, 10 full tabs 79.1 MB) are not a verdict. `--draw real` now
passes `--bench-focus`, so each run's window takes focus and draws, and a
real-draw line whose window was not active prints NO VERDICT.

Unlock the screen, leave the bench window uncovered (a covered window is
occluded and draws nothing), do not type or click while it runs (the
window has focus), and run from `kimbo-next/`:

```sh
cd kimbo-next
scripts/bench-1b.sh --draw real
```

It builds the release binary, waits for load under 4, runs both engines and
prints a PASS or FAIL line per bar. Look at three things:

- The five kimbo-vt bar lines must say `PASS` without the word
  `provisional`. The alacritty `10 full tabs` line is expected to say FAIL
  (it cannot compress history), so the script exits non-zero; that is not a
  regression.
- In the table, the `window active` column and the `frames` column: frames
  should be in the hundreds for `idle10` and `cat238`, and `forced draws`
  should be 0. If frames stay at 1, the screen was still locked or the
  window was covered, and the numbers mean nothing.
- `cat238` footprint peak and `full10` footprint final for kimbo-vt, the two
  with the thinnest margins (bars 200 MB each). If either fails, the
  follow-ups below (freed-memory fragmentation and the startup GPU peak) are
  where the missing megabytes are.

### Window tests that need an unlocked screen

Five real-window tests fail whenever the screen is locked (macOS never
makes the window active, which they need). They passed earlier in the
branch with the screen unlocked, and they passed again in the final gate
run after the review fixes, with the screen unlocked at a load of about 10
(see Tests). On the branch base they failed while the Mac was under heavy
load. They are the four
tests in `tests/vibrancy.rs` and
`native_buttons_hidden_after_fullscreen_round_trip` in `tests/pixels.rs`.
After unlocking, rerun them alone at a load under 4:

```sh
cd kimbo-next
cargo test --test vibrancy
cargo test --test pixels native_buttons_hidden_after_fullscreen_round_trip
```

## What was built

- **kimbo-vt gained a per-row render read** (`read_row`, `RenderRow`,
  `RenderCell`), narrower public storage, stable row ids and hyperlink ids,
  so a view can draw only what changed and keep a scrolled-back viewport
  still while output arrives.
- **A `TerminalEngine` trait** with two implementations (kimbo-vt, and
  alacritty behind the `engine-alacritty` feature), one conformance suite
  that both pass, and `KIMBO_NEXT_ENGINE` to choose at run time.
- **A pane**: PTY plus reader thread, bounded feeding of the engine, writes
  that never block the UI thread, and a drop that wakes and ends the reader
  at once. The engine lock is handed over fairly: after each feed of at
  most 64 KiB the reader lets a waiting UI thread in first, so a flood
  cannot starve the UI (a plain mutex let the reader win the race again
  and again, which is what made the flood test flaky under load). The
  engine's replies go to the program after every hold of the engine lock,
  not only after a feed, so the size report after a resize (mode 2048)
  and the colour scheme report after a theme change (mode 2031) reach a
  program that is only reading.
- **A terminal view** drawing the grid with a per-row cache, with the
  cursor styles, text attributes, wide characters, synchronized output
  (with the one second timeout), viewport scrolling and resize.
- **Input**: keyboard (legacy and kitty keyboard protocol), bracketed paste
  with a pending-input buffer, mouse reporting in every format the engine
  supports, wheel scrolling, alternate scroll.
- **Tabs** with ⌘T, ⌘W, ⌘1 to ⌘9 and Ctrl-Tab, and hibernation of hidden
  tabs (the engine compresses its history; a shown tab is pixel identical to
  before it was hidden).
- **The bench harness** `scripts/bench-1b.sh` and `kimbo-next --bench`.

## What the app needed from the engine

Spike 1b is the first time a real program drove the engine, and it asked for
more than the stage 1 checkpoint gave:

- **Row reads with stable ids.** The renderer reads one row at a time,
  including history above the screen, and wants an id that stays with a row
  as lines scroll. That is how a scrolled-back view stays put (kimbo-vt),
  and how the row cache avoids reshaping text (alacritty has no ids, so its
  cache can miss; one such bug was found and fixed).
- **Hyperlinks as small integers.** Cells carry a `u32` link id, resolved on
  demand. The id table is filled when a row is read, not when text is
  written, because keeping every link in history uncompressed cost 2.6 MB
  per full tab, more than the compressed history itself.
- **Effective colours.** The view needs the colours a program set with
  OSC 4, 10, 11 and 12, not only the theme, so the trait exposes them and
  announces changes.
- **Shared key, paste and mouse encoding.** Both engines use kimbo-vt's
  encoders, with the old Kimbo key table kept for programs that do not ask
  for the kitty protocol. A test compares it against the legacy table over
  1776 inputs.
- **Ending a synchronized hold.** The renderer owns the one second timeout,
  so the trait has a way to end a hold that timed out. Without it a later
  `?2026h` never started a new hold.
- **Hibernation and memory reporting.** `hibernate()` compresses history of
  a hidden tab and `memory_bytes()` reports what the engine holds. One full
  10,000-line tab goes from 6.7 MB to 0.46 MB on kimbo-vt (down 93 percent).
  It runs on the UI thread holding the engine lock: at most 5.6 ms in the
  full-scrollback run, so no background thread is needed yet.
- **Two small decisions made on the way.** A program's OSC 52 clipboard read
  gets an empty answer until a permission setting exists (Ghostty's denied
  behaviour, and a program never hangs waiting). While scrolled back, mouse
  clicks on history rows are not sent to the program, and the ones on live
  rows are reported with the right row number.

## What the alacritty adapter measured

The safety net works: it passes the same conformance suite, pane tests and
pixel tests as kimbo-vt. Measured against it:

- Throughput 87.1 MB/s against kimbo-vt's 111.9 MB/s, so kimbo-vt is 28
  percent faster in the app. The engine alone runs at about 573 MiB/s, so
  the app path (cat, PTY, reads, lock holds, drawing) sets the rate.
- It cannot compress history. Ten full tabs hold 259.3 MB in the engine
  (about 26 MB a tab) against 14.3 MB for kimbo-vt after hibernation, and
  the process footprint is 331.9 MB, 132 MB over the bar. As a stand-in
  engine it is fine for one or two tabs, not for ten busy ones.
- Known gaps: no mouse modes 1015, 1016, 9 and 2048; a colour query is
  answered from the state at the end of the chunk it arrived in; it
  reshapes rows when output scrolls them (no stable ids); its 2 MiB
  synchronized-output buffer per engine stays resident once used.

## Open items

Carried into later work, with the numbers where there are any:

1. **Freed history stays resident (kimbo-vt).** After `full10` the process is
   at 160.0 MB while the engines hold 14.3 MB. About 95 MB are freed
   small-allocation pages that stay dirty because live allocations sit
   between them. `malloc_zone_pressure_relief` did not help. The fix is in
   kimbo-vt's history storage: allocate pages and compressed history in
   large blocks of their own, so freeing them returns whole pages. This is
   also where the margin for real presenting would come from.
2. **Startup GPU peak.** Every start peaks at about 146 MB for about one
   second, 98 MB of it GPU memory, then falls to 43 MB. It sets the floor
   under every peak. Profile gpui's Metal start-up before 1c.
3. **Fill peak.** Opening ten busy tabs peaks at 258.8 MB while they fill,
   before hibernation. No bar covers it, but a user would see it.
4. **Drawing costs.** The cursor glyph is shaped again every frame, and
   alacritty reshapes rows when output scrolls them. A scrolled-back view of
   a hibernated tab decodes compressed pages again on every frame with
   output.
5. **Input gaps.** Keypad keys are not told apart from the main keys and
   left and right Option are not told apart (gpui 0.3.0 does not report
   either). Ctrl+[ sends ESC when no kitty flags are active, on purpose:
   vim and readline users rely on it, but it differs from Ghostty's legacy
   encoding for that one key. No horizontal wheel reporting, no key release
   events, and XTSHIFTESCAPE is not consulted.
6. **Clipboard.** OSC 52 reads are answered empty until a permission setting
   exists.
7. **Smaller parked items.** A test that showing a tab cancels its
   hibernate timer; shell name stored per tab; an 8 MiB guard on OSC 52
   payloads for alacritty; a shortcut for Close Window now that ⌘W closes a
   tab; no bell in the front tab yet; the last-reported mouse cell is not
   reset on every mode change path; a pane whose shell has a background job
   holding the PTY stays open; temp directories left behind by some tests;
   the 50 to 60 s debug-build flood test runs twice in CI; the font family
   is looked up in the list of every installed font on each measure (cache
   it later); input that would queue past 1 MiB behind a pending write the
   program is not reading is refused whole, with a beep.
8. **Spike 1c:** styling, chevron tabs, blur over a live terminal, theme hot
   reload.
9. **Spike 1d:** IME, dead keys, VoiceOver.

## Tests

Gate run in `kimbo-next/` on 2026-12-14 after the final review fixes,
with the screen unlocked and a 1-minute load of about 10:
`cargo fmt --all --check` and `cargo clippy --workspace --all-targets -- -D warnings`
are clean, and `cargo test --manifest-path tools/vt-reference/Cargo.toml`
passes (all suites ok). `cargo test --no-fail-fast`:

| Suite | Tests | Result |
|---|---|---|
| lib unit tests | 34 | pass |
| `tests/engine.rs` (conformance on kimbo-vt, keys, mouse, paste) | 20 | pass |
| `tests/pane.rs` (PTY, flood, replies made outside a feed, write and drop timing) | 17 | pass (see below for the flood test) |
| `tests/term_view.rs`, `tests/term_input.rs` | 8, 20 | pass |
| `tests/term_pixels.rs` (real Metal pixels of terminal output) | 12 | pass |
| `tests/tabs.rs` (tabs, hibernation, pixel identical return) | 10 | pass |
| `tests/title_bar.rs`, `tests/lifecycle.rs`, `tests/smoke.rs`, `tests/bench_cli.rs`, `tests/runner_args.rs` | 25, 3, 1, 2, 7 | pass |
| `tests/pixels.rs` (chrome pixels) | 7 | pass |
| `tests/vibrancy.rs` | 4 | pass |
| `tests/engine_alacritty.rs`, and `tests/pane.rs` on alacritty (feature `engine-alacritty`, as CI runs them) | 27, 17 | pass |

The pane flood test, which checks that a flood of output keeps memory bounded
and the UI responsive, failed once in the full parallel run and passed
alone (55.9 s, load 6.5). The cause was found in the final review: the
engine lock was a plain mutex, and the reader, which relocks it within
microseconds after each feed, kept winning it over a waiting UI thread.
Under artificial load (six `yes` processes, 1-minute load 9 to 12, debug
build) the old code failed one run in three, waiting 110.8 ms for the lock
against the test's 50 ms bound, and another run reached 48.3 ms. With the
lock handed over fairly, four runs in the same conditions all passed, the
longest wait 10.6 ms.

The pixel tests read real Metal pixels on a real window, and tab
hibernation has a test that the shown tab has 0 differing pixels after it
was hidden, hibernated and shown again. The window tests open real windows
and take a Space for fullscreen, so `cargo test` is not silent and needs an
unlocked screen.

## Owner checklist (by hand)

This runs kimbo-next, not your Kimbo. Start it with:

```sh
cd kimbo-next
cargo run --release
```

It starts your normal login shell (zsh with your oh-my-zsh setup, your
config and your history), so commands you type really run. It does not read
or write your Kimbo data or settings. Quit it with ⌘Q when you are done.
Do not run it while a test or benchmark is running.

- [ ] The prompt appears at once, in the right colours, with the theme's
  background. Typing is instant and nothing is lost when you type fast
  (mash keys, hold a key down, paste a long line).
- [ ] oh-my-zsh: the prompt, git status segment, tab completion menu and
  history search (Ctrl-R) all look and behave as in Kimbo.
- [ ] `claude` (Claude Code): it starts, its colours and box drawing are
  right, the input accepts text and Shift-Enter, and it redraws cleanly
  while it streams a long answer.
- [ ] `vim`: open a file, move, type, `:q`. Colours are right, Esc and
  Ctrl+[ both leave insert mode, the alternate screen restores your
  scrollback on exit.
- [ ] `htop`: draws a full screen, updates smoothly, the mouse selects a
  process, F-keys work, `q` quits and your screen comes back.
- [ ] `less` on a long file: space and arrows scroll, the mouse wheel
  scrolls too, `q` quits.
- [ ] `seq 1 100000` and `cat` of a big file: it stays responsive and ends
  with the prompt, with no garbled rows.
- [ ] Scroll back with the wheel while output is arriving: the lines under
  your eyes stay still. Typing returns you to the bottom.
- [ ] Resize the window slowly and quickly, narrow and wide: the shell and
  vim re-wrap and redraw without leftover characters, and the size is
  right in `stty size`.
- [ ] ⌘T opens a tab with its own shell; ⌘1 to ⌘9 and Ctrl-Tab switch;
  ⌘W closes a tab and the last one closes the window. The red light also
  closes the window.
- [ ] Start something that keeps printing in one tab (`yes | head -n
  1000000` or `htop`), switch away for ten seconds, switch back: the tab
  is exactly as you left it, scrollback included.
- [ ] Clipboard and interrupt checks: ⌘V pastes (try a multi-line paste in zsh and in
  vim), ⌘C is not sent to the program, Ctrl-C still interrupts.
- [ ] Activity Monitor: kimbo-next stays small with several tabs open.
  Note the number with three tabs after a minute idle.
