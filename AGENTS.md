# Instructions for coding agents

Read by Claude Code (via `CLAUDE.md`), Codex, Cursor and other agents. People
contributing follow the same rules, see [CONTRIBUTING.md](CONTRIBUTING.md).

Kimbo is a native macOS terminal in Rust. The UI is drawn with
[gpui](https://www.gpui.rs) on Metal; the terminal engine is
`crates/kimbo-vt`. One Cargo workspace at the repo root.

## Commands

```sh
cargo xtask verify --changed     # fmt, clippy, data rule and tests of what you touched
cargo xtask verify               # everything that opens no window, plus cargo deny
cargo test --test <target>       # one file in tests/
KIMBO_GUI_OK=1 ./scripts/test-all.sh   # also the window targets, one at a time
```

`verify` runs every step and prints one summary line per step; the logs of
failed steps are kept in `target/xtask-logs/`. Per change, run
`verify --changed`. Run `test-all.sh` once before merging a larger change,
only with nobody at the machine (see below).

## Hooks: checks while you work

Claude Code runs the hooks in `.claude/settings.json` (`cargo xtask hook`):

- after each edit of a Rust file: rustfmt, and the added lines are checked
  for a suppression without a reason, `unsafe` without `// SAFETY:`, a
  comment the rules below ban and an em dash in a string;
- before a turn ends: fmt, clippy, the data rule and the lib tests of the
  packages you edited, plus edited headless test targets; tests that lost
  assertions or gained `#[ignore]`, and a looser lint table, are flagged;
- on shell commands: `--no-verify`, CI skip markers, pushes to `main`, and
  window-opening test targets or `cargo run` without `KIMBO_GUI_OK=1` are
  blocked;
- the lint and deny configs and the hook settings can't be edited: fix the
  code, or tell the person what you would change.

A block explains itself. Fix the cause; never route around a hook.
`KIMBO_HOOKS=off` turns them off for a person who needs to.
`cargo xtask install-hooks` adds git hooks for people: pre-commit and
pre-push run `verify --changed --fast`. Run `verify --changed` yourself
before you push; a pre-push that ran the tests would outlast GitHub's
SSH timeout.

## Testing: prove the behaviour, not the call

A green run proves only what the tests look at.

1. **Test what the user would see.** If a change affects what is drawn,
   assert on pixels or rendered bounds. The `*_pixels.rs` targets render
   real frames with headless Metal; use `tests/whats_new_pixels.rs` or
   `tests/theme_pixels.rs` as the pattern. A spy alone is not proof.
2. **Shared state needs two instances.** Anything module-global (glyph and
   font caches, registries, settings) is tested with two windows or panes,
   checking the one you did not touch.
3. **Show the test fails without the fix.** Run a new bug-fix test against
   the unfixed code and confirm it fails for the right reason. Say so in
   the PR.
4. **Never weaken a test to make it pass.** No skipping, looser assertions
   or new mocks to get green. If a test is wrong, explain why in the PR.

## Test targets that open windows

These run a real gpui `Application` and open real windows:
`*_appkit.rs`, `accessibility.rs`, `bench_cli.rs`, `blur_probe.rs`,
`lifecycle.rs`, `pixels.rs`, `term_ime.rs`, `vibrancy.rs` and
`window_menu.rs`. They can take the keyboard and catch the user's own
typing, and they fail when someone else uses the screen. Do not run them
while someone is working at the machine unless they agreed. Never run two
of them at once. The other targets, `*_pixels.rs` included, are headless
and safe.

## Layers

Each top-level module of `src/` sits in a layer, and imports only its own
layer or a lower one. Views do not import other views: the shell composes
them.

| Layer | Modules, for example |
|---|---|
| 0 helpers | `actions`, `links`, `log_err` |
| 1 adapters | `engine`, `pane`, `data`, `host`, `platform` |
| 2 services | `settings`, `session`, `claude`, `updater`, `keys`, `notice` |
| 3 kit | `look`, `ui`, `themes` |
| 4 views | `term_view`, `chrome`, `palette`, `settings_ui`, `toast`, ... |
| 5 shell | `window`, `tabs`, `panes`, `menus`, `startup` |

`xtask/src/layers.rs` has the full table; a new module goes in it.
`cargo xtask layers` checks the imports (`verify` and the stop hook run
it). There are no exceptions: move the code down, or have the shell pass it
in.

Decisions that need no window (what closing asks, which dialog may open,
which tab comes to front) live in `crates/kimbo-core`, which does not know
gpui, with plain unit tests. The shell carries them out.

`cargo xtask structure` (also in `verify` and the stop hook) keeps the rest
in shape:

- no crate in `crates/` depends on gpui, and each one builds only on the
  crates its line in `xtask/src/structure.rs` allows;
- a source file has at most 700 lines of code, tests and comments not
  counted. The few longer ones are listed with a limit they may not
  outgrow: put the new part in a module of its own;
- the kit, the views and the shell write no colour as numbers (tokens from
  `src/look/`, fixed macOS colours in `look::system`) and touch no files,
  programs or network. A service does that work and tells them the result.

Raising a limit or adding an exception to get past a check is the owner's
decision, like the lint configs.

## Adding a feature

Decide where each part goes before writing it, from the bottom up:

1. **Bytes and escape sequences:** `crates/kimbo-vt`. It parses and answers,
   and raises a typed event. It knows no feature by name.
2. **Rules and decisions** (which pane is next, may this file open, how a
   state changes): `crates/kimbo-core`, or `crates/kimbo-claude` for what
   Claude Code writes. Plain types, plain unit tests.
3. **Disk, processes, network, macOS:** a service or adapter (layers 1 and
   2), off the UI thread, writing only through `DataPaths`.
4. **What is drawn:** a view from the kit and the tokens. It gets its data
   from the shell and emits typed events.
5. **Joining them:** the shell. It stays thin: no rules of its own.

A setting goes in `kimbo-core`'s settings with a default, in Settings, and
in the tests of both. An action goes in `src/actions.rs`, the key registry,
the menu and the palette. When a part fits no layer, or a second copy of
something looks easier than moving it, stop and move the shared part down
first, in its own pull request.

## How modules talk

- **Down:** the shell gives a view what it draws. App-wide state (settings,
  look) is a `Global`; readers use its `current(cx)` or observe it.
- **Up:** a view emits a typed event (`EventEmitter`) or calls the handler
  it was given; its owner reacts. Nothing below the shell names
  `KimboWindow`; what a service needs from the windows goes through
  `src/host.rs`.
- **Toasts:** raise them with `notice::show` or `show_in`, from anywhere.
- **Keys:** each view defines its own `key_bindings`; `src/lib.rs` lists
  them.

## Known traps

- **Write files only through `DataPaths` (`src/data.rs`).**
  `scripts/check-data-rule.sh` fails on any other file write, network call,
  socket bind or shell-out outside the places it exempts.
- **Never block the UI thread.** Shelling out, network and disk reads go on
  the background executor (`cx.background_executor().spawn`).
- **Key events only reach elements on the focus path.** A key listener on
  a view that never has focus (an overlay, a bubble) never fires; listen on
  the window root (`capture_key_down`) instead.
- **Paint order is child order.** A later child draws over an earlier one.
  When two elements overlap on purpose (a callout tail over a card's edge),
  order them so the right one draws last.
- **`rise()` and similar helpers set `relative()` and `top()`.** Do not apply
  them to an absolutely placed element; wrap the content instead.
- **A test instance needs its own home.** Run a second Kimbo with both
  `HOME` and `CFFIXED_USER_HOME` pointing at a temporary folder, or it reads
  and overwrites the real settings and tabs.
- **Never drop a `Result` silently.** `let _ =` on one is a clippy error.
  Write `.ok()` for a failure that is expected and means nothing (a
  window that closed, a temp file already gone) and `.log_err()`
  (`crate::log_err::ResultExt`) for one worth knowing: it logs the error
  with the caller's file and line.
- **Menu items take their shortcuts from the live keymap** (`src/menus.rs`,
  `src/keys/`). A key that no menu item claims can fall through to a
  macOS default, so ⌘W or ⌘Q would act on their own.

## Comments

Default to none. Code says what it does; a comment says what it cannot:
a non-obvious reason, a constraint, a workaround or an edge case. Check an
existing comment against the code before you trust it, and fix or delete
it when it is wrong.

- `///` docs on public items are welcome: they are the crate's API docs.
  Say what the item is for and what the caller must know, not how it is
  built.
- No TODO, FIXME, XXX or HACK: follow-ups go to the issue tracker.
- No commented-out code, no divider lines, no `Step N:` labels and no
  comment after code on the same line: put it on its own line above.
- No references to plans, notes, tickets or decisions in code comments.
  They go stale; the commit message and the PR carry that history.
- `// SAFETY:` above every `unsafe` block says why it is sound (clippy
  checks that it is there).

`cargo xtask comments` checks the mechanical rules on every tracked Rust
file; `verify` runs it, and the post-edit hook checks each edit.

## Writing

- User-facing text (UI copy, changelog, PR descriptions): plain sentences,
  no em dashes.
- Add a `CHANGELOG.md` entry under `## Unreleased` for user-facing changes.
- One fix or feature per PR.
- New UI is built from the kit in `src/ui/` and the tokens in `src/look/`.
  Keep views split into small functions or components, one job each.
