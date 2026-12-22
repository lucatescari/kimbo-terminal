# Contributing to Kimbo

Thanks for helping. Bug reports, fixes, features and themes are all welcome.

## Setting up

You need a Mac with Apple Silicon on macOS 13 or later, Xcode 26 or later and [Rust](https://rustup.rs). The toolchain pinned in `rust-toolchain.toml` installs itself.

```sh
git clone https://github.com/lucatescari/kimbo-terminal.git
cd kimbo-terminal
cargo run
```

`cargo run` starts Kimbo from the build folder with your real settings in `~/Library/Application Support/kimbo/`. To try a change without touching them, give it its own home:

```sh
HOME=/tmp/kimbo-home CFFIXED_USER_HOME=/tmp/kimbo-home cargo run
```

Both variables are needed: macOS reads the home folder from `CFFIXED_USER_HOME` for some paths.

## How the code is organised

- `src/` is the app. `window.rs` holds a window's state, and `window/` what it does with its tabs, panes and overlays; `ui/` is the component kit every screen draws with (buttons, cards, menus, tags, the callout tail); `look/` holds the design tokens, text styles and metrics. Feature folders (`palette/`, `settings_ui/`, `mascot/`, `whats_new/`, `updater/`, `claude/` and the rest) each own one part of the app.
- `crates/kimbo-vt` is the terminal engine. `crates/kimbo-config` reads and writes the config file and resolves themes into tokens.
- `assets/` is compiled into the binary. `packaging/` is what the app bundle needs around it.

Build new UI from the kit in `src/ui/` and the tokens in `src/look/`, not from raw colours and sizes, so every theme works. [AGENTS.md](AGENTS.md) says which layer each part of a new feature belongs to; `cargo xtask layers` and `cargo xtask structure` check it.

## Tests

```sh
cargo test --lib                 # unit tests
cargo test --test whats_new      # one integration target
cargo xtask verify               # every check and every target that opens no window
KIMBO_GUI_OK=1 ./scripts/test-all.sh   # also the window targets, with nobody typing
```

There are three kinds of integration targets in `tests/`:

- **Behaviour tests** run on gpui's headless test platform. No window opens.
- **Pixel tests** (`*_pixels.rs`) render real frames with Metal, headless, and check the pixels. No window opens either. Pass `KIMBO_SHOTS=<folder>` to many of them to save the frames as PNGs.
- **Window tests** (`*_appkit.rs`, `accessibility.rs`, `bench_cli.rs`, `blur_probe.rs`, `lifecycle.rs`, `pixels.rs`, `term_ime.rs`, `vibrancy.rs`, `window_menu.rs`) open real windows and need the window server. Do not type while they run: they would catch your keystrokes.

Rules for tests, for people and coding agents alike:

1. **Test what the user sees.** If a change affects what is drawn, assert on pixels or on the rendered layout, not on "a function was called".
2. **Shared state needs two instances.** Anything module-global (font caches, registries) is tested with at least two windows or panes, checking the one you did not touch.
3. **Show the test fails without the fix.** Run a new bug-fix test against the unfixed code first and say in the PR that it failed for the right reason.
4. **Never weaken a test to make it pass.** No skipping, no looser assertions. If a test is wrong, explain why in the PR.

## Before you open a pull request

```sh
cargo xtask verify --changed
```

It runs fmt, clippy, the data rule and the tests of the packages your change touches. To run it on its own, install the git hooks once with `cargo xtask install-hooks`: pre-commit and pre-push then check fmt, clippy and the data rule. The tests stay with `verify --changed`, which you run before you push, because a push waiting on the test suites would outlast GitHub's connection timeout. CI runs `cargo xtask verify --changed` on a Mac for each pull request, the same checks for what the pull request touches, and a quick Linux job for the crates with no UI. The targets that open windows do not run in CI: on shared runners they fail at random. Run `KIMBO_GUI_OK=1 ./scripts/test-all.sh` on a Mac nobody is using before a larger change merges. A change to the workspace files or to CI checks everything; a change to Markdown or `notes/` alone starts no CI. Then:

- one fix or feature per pull request
- a test for new behaviour, and for a bug fix a test that failed before it
- an entry under `## Unreleased` in `CHANGELOG.md` for anything a user would notice
- user-facing text (UI copy, changelog, PR descriptions) in plain sentences, without em dashes

CI runs the same checks on pull requests (`.github/workflows/ci.yml`), and the Ghostty differential tests when `kimbo-vt`, `tools/vt-reference` or `fuzz` change (`.github/workflows/vt-reference.yml`).

## The data rule

Kimbo writes files only through `DataPaths` in `src/data.rs`, which keeps every write inside `~/Library/Application Support/kimbo/` and refuses paths that lead out of it. `scripts/check-data-rule.sh` fails the build when other code writes files, opens network connections or shells out to tools like `rm`, except in the places it lists. If your change needs one of those, add it to the script's exemptions with a comment saying why.

## Themes

A new theme goes to the [kimbo-themes](https://github.com/lucatescari/kimbo-themes) repo. [docs/themes.md](docs/themes.md) describes the format.

`theme-tokens.json` at the repo root lists every token a theme may set; `crates/kimbo-config` checks it against the code. kimbo-themes keeps a copy to validate submissions. If you change it here, copy it there too (`node scripts/sync-contract.mjs` in a kimbo-themes checkout) in a follow-up pull request.

## What's new notes

`whats-new/unstable.md` and `whats-new/stable.md` hold the notes Kimbo shows after an update. Kimbo reads them from `main` on GitHub, so a fix there reaches people within minutes. The top of `unstable.md` explains the format.

## Branches and releases

`main` is the only long-lived branch. Work happens on short branches that merge back into it.

Releases come from `main` with `scripts/release.sh` (maintainer only):

- `./scripts/release.sh unstable` publishes `X.Y.Z-unstable.N` to the rolling `unstable` pre-release.
- `./scripts/release.sh stable` publishes `X.Y.Z` as a new release tagged `vX.Y.Z` and marked latest, with the `## Unreleased` section of `CHANGELOG.md` as its notes. Released from the same commit as the current unstable build, it takes that build's version. When it is newer than the unstable channel's build, unstable users get it too.
- `--dry-run` builds and checks everything, signs with a throwaway key and publishes nothing. The app lands in `target/release-bundle/`.

`X.Y.Z` is the workspace version in `Cargo.toml`. After a stable release, rename `## Unreleased` to the version and date, and raise the version for the next unstable builds.

It needs a clean tree, `gh`, `jq`, `cargo-audit`, the Developer ID certificate, the notary key and the updater key and password in `.env` (see `.env.example`). The script does not edit `CHANGELOG.md`: rename `## Unreleased` to the version after a stable release.

## Reporting a bug

Open an issue with what you expected, what happened, how to make it happen, your macOS version and Kimbo's version and build id from Settings, About (like `2.0.0 (a2fd4f1)`), and the update channel. Kimbo's own warnings and errors are in `kimbo.log` in `~/Library/Application Support/kimbo/`; it holds no terminal content, but look through it before you attach it. Security problems go by email, see [SECURITY.md](SECURITY.md).
