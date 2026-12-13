# Spike 1a report: window chrome on GPUI 0.3.0

Branch `feat/next-window-chrome`. Go or no-go is the owner's call, after the checklist below.

## What the spike shows

Kimbo's window chrome (system title bar replaced by a self-drawn 36 px bar with traffic lights, behind-window vibrancy, opacity) can be built on GPUI 0.3.0 while keeping the real macOS window. The system window corner, shadow, Stage Manager, Mission Control and tiling therefore come from AppKit, not from our code. The open question for the owner is whether the system corner radius is acceptable (see the radius section).

## GPUI API notes in short

Full detail with file and line references is in `docs/gpui-api-notes.md`.

- The kill switch passed. `Window::set_native_titlebar_visibility`, `start_window_move`, `titlebar_double_click` (honours the Desktop & Dock double-click setting), `minimize_window`, `zoom_window` and `toggle_fullscreen` all exist with real macOS implementations. `WindowOptions::app_owns_titlebar_drag` exists under that name.
- `open_window` is async in 0.3.0 (returns a `Task`). A platform backend needs `gpui_platform` with the `font-kit` feature, otherwise no text is drawn.
- `WindowControlArea::Drag` does nothing on macOS. Drag works from a mouse-down handler that calls `start_window_move`.
- The GPUI test platform records no window-control calls (move, minimize and zoom panic), so Kimbo owns a small window-controls seam. Real behaviour is covered by pixel and AppKit tests on a real window.
- Real Metal pixels can be read in tests (`capture_screenshot`, `render_to_image`), which is how the chrome is checked at pixel level.
- The raw window handle is available, but its view is GPUI's own Metal view. Vibrancy is installed in the content view behind it, not on it.
- The crate needs the Rust 1.100.0 toolchain (pinned in `rust-toolchain.toml`).

## Test results

Gate run once before the commit, in `kimbo-next/`: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` all exit 0.

| Suite | Tests | Result |
|---|---|---|
| lib unit tests (geometry, colours, glyphs) | 13 | pass |
| `tests/smoke.rs` | 1 | pass |
| `tests/title_bar.rs` (hover, focus, drag, double-click, theme, resize, shortcuts, menus) | 25 | pass |
| `tests/pixels.rs` (real Metal pixels incl. hover glyphs and theme recolour, fullscreen round trip, resize) | 7 | pass |
| `tests/vibrancy.rs` (view order, refocus, opacity, appearance) | 4 | pass |
| `tests/lifecycle.rs` (real app: quits on last window close and on Quit, stays up with a window left) | 3 | pass |
| `tests/runner_args.rs` (argument parsing of the custom runners) | 7 | pass |

60 tests, 0 failed (after the final review fixes). The pixel and vibrancy tests open real windows, and the fullscreen test takes a Space for about 5 seconds, so a plain `cargo test` is not silent. The lifecycle tests start the app three times in child processes.

## Corner radius

| Source | Radius |
|---|---|
| Tauri Kimbo (reference) | 14 px |
| kimbo-next on this macOS (Darwin 27.0.0), circular-equivalent from the diagonal | 17.1 pt, plausible range about 13.7 to 20.5 pt |
| kimbo-next, first fully opaque pixel along the top row and left column | 24 px (not a radius, see below) |

How it was measured: `scripts/compare-chrome.sh` captures the window with `screencapture -o -l <id>` (no shadow), finds the first fully opaque pixel along the diagonal from the top-left corner (index 5), and converts with R = d / (1 - 1/sqrt 2). At 1x, one pixel of error in that index moves the radius by about 3.4 pt (index 4 gives 13.7 pt, index 6 gives 20.5 pt), so the error is roughly plus or minus 3 pt. The script now prints this range next to the point estimate.

What this does and does not show: the range includes Tauri's 14 px, so this capture cannot show that the system corner is rounder or less round than Tauri's. The 24 px figure is where the continuous curve becomes straight, which is not comparable to a circular 14 px radius. Do not treat the number as decisive. Rerun the script on a Retina display (2x halves the error) and judge the corner by eye in the side-by-side image.

This run was on a 1x display (2560 x 1440). Vibrancy's own corner radius of 14 has no visible effect on this titled window, because the window's corner mask is the larger one.

## Side by side

![Top-left 120 x 60 pt of the window, drawn at 2x](chrome-compare.png)

Live Kimbo was not running, so the image shows kimbo-next only. To get Tauri on the left, start Kimbo yourself and run `kimbo-next/scripts/compare-chrome.sh`. The script never starts or quits Kimbo and sends no keystrokes. It needs Screen Recording permission for the terminal; if the capture fails it prints the exact `screencapture` command to run by hand.

## Owner checklist (by hand)

Run `cd kimbo-next && cargo run`, then:

- [ ] The Window menu has Minimize (Cmd-M), Zoom, Enter Full Screen (Ctrl-Cmd-F) and Close (Cmd-W), each item works, and the menu lists the open window. Note whether macOS adds a second full screen item of its own.
- [ ] Cmd-M minimizes and Cmd-W closes the window.
- [ ] Closing the last window (red light or Cmd-W) quits the app: no Dock icon stays behind. Kimbo > Quit Kimbo and Cmd-Q quit too.
- [ ] The green light and Ctrl-Cmd-F both enter fullscreen, and leaving fullscreen restores the bar and lights at the right place.
- [ ] Stage Manager shows the window correctly.
- [ ] Mission Control works. Window tiling works: drag to the screen edge, and Window > Move & Resize.
- [ ] Dragging from anywhere on the bar except the lights moves the window. Pressing a light never starts a drag.
- [ ] Double-click on the bar follows System Settings > Desktop & Dock > "Double-click a window's title bar" (zoom, minimize or nothing).
- [ ] After a drag starts on the first click, a quick double-click on the bar still registers as a double-click (macOS may not deliver it as one).
- [ ] Hover on an inactive window: lights and glyphs behave sensibly (the unit tests do not prove this by eye).
- [ ] Cmd-Tab away and back: no visible flash from the vibrancy view being re-applied.
- [ ] Cmd-Shift-T cycles the built-in themes and the bar recolours without a restart.
- [ ] Judge the corner radius against Tauri by eye in the side-by-side image and in use, ideally from a Retina rerun of the script.
- [ ] CI question: the `next (macos)` job (its own workflow, `.github/workflows/next.yml`, runs only when `kimbo-next/`, `crates/kimbo-config/` or that file change, 45 minute timeout) needs Metal and a GUI session (native fullscreen) on macos-15. This is unverified until the branch is pushed. If the runner cannot do it, the pixel and vibrancy tests need an opt-out or a self-hosted runner.

## Known gaps against the Tauri chrome

- Hover and glyph fades are linear, not the CSS ease curve.
- Hovering a light darkens its fill only.
- The 1 px divider under the bar is not drawn.
- Cmd-Shift-T is bound in all builds, not only debug builds.
- The opacity test reads the alpha of GPUI's own Metal output and the non-opaque window and layer. It does not capture the desktop through the window, which would need Screen Recording permission.
- `cargo test` takes a fullscreen Space for about 5 seconds and opens real windows, and the refocus test steals focus for a few seconds.
- Tauri's vibrancy extras are not ported (only material, blending, active state and the appearance follow-up are).

## Deferred minor findings

From the task reviews, none blocking:

- Task 1: dropped the `use kimbo_config as _` placeholder when Task 2 used the crate.
- Task 3: hex to colour conversion is repeated in `colors.rs`, `window.rs` and the tests. `cycle_theme` resolves every built-in theme per keypress and matches by display name. `focused` is stored on both `KimboWindow` and `TitleBar`.
- Task 4: the right and bottom edge probes sit 0 px outside while the labels say 1 px. Scale 2.0 is asserted in one test only, not in the capture helper. The custom test runner treats a `--skip` value as a filter and exits 0 on zero matches. `tests/support` has a blanket `#![allow(dead_code)]`. The past-width press assertion is weak at 600 px (the grow step catches it).
- Task 5: no test of vibrancy at open without activation (the code path applies it unconditionally in `KimboWindow::new`). The refocus identity test compares a raw address without retaining the old view, so it could fail falsely. A vibrancy failure is logged at debug where Tauri logs at warn. A failing vibrancy test leaves its windows open. `setAppearance` from `render` relies on GPUI deferral and needs a comment.
