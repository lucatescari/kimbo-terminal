# Kimbo

A fast, native terminal for macOS, written in Rust. Tabs and split panes, a command palette, themes, inline images, a Claude Code companion, and Kimbo, a small character who keeps you company in the corner.

<p align="center">
  <a href="https://kimbo.tescari.dev"><img src="https://img.shields.io/badge/website-kimbo.tescari.dev-blue" alt="Website" /></a>
  <a href="https://github.com/lucatescari/kimbo-terminal/actions/workflows/ci.yml"><img src="https://github.com/lucatescari/kimbo-terminal/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="https://github.com/lucatescari/kimbo-terminal/releases/latest"><img src="https://img.shields.io/github/v/release/lucatescari/kimbo-terminal?display_name=tag&sort=semver" alt="Latest release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/lucatescari/kimbo-terminal" alt="License: MIT" /></a>
  <img src="https://img.shields.io/badge/platform-macOS-lightgrey" alt="Platform: macOS" />
</p>

<p align="center">
  <img src="assets/mascot/kimbo_happy.png" alt="Kimbo, happy" width="96" />
  <img src="assets/mascot/kimbo_normal.png" alt="Kimbo" width="96" />
  <img src="assets/mascot/kimbo_surprised.png" alt="Kimbo, surprised" width="96" />
</p>

<p align="center">
  <img src="assets/screenshots/kimbo.png" alt="Kimbo with two panes side by side: a build and git log on the left, a config file on the right, Kimbo in the corner" width="820" />
</p>

## Download

Get the latest `.dmg` from the [Releases](https://github.com/lucatescari/kimbo-terminal/releases/latest) page. Builds are signed and notarized, for Apple Silicon, and need macOS 13 (Ventura) or later. Kimbo updates itself; Settings, About shows the version and lets you pick the stable or the unstable channel.

Coming from Kimbo 1? Kimbo 2 updates over it in place. Your settings, themes, tabs and Claude Code setup come along.

## Features

- **Native and fast.** Drawn on the GPU with Metal through [gpui](https://www.gpui.rs), on Kimbo's own terminal engine (`crates/kimbo-vt`).
- **Tabs and split panes.** Split right (⌘D) or down (⌘⇧D), as deep as you like. Drag tabs to reorder them. Reopen a closed tab with ⌘⇧T.
- **Command palette and projects.** ⌘K runs any command, ⌘O opens a project from your scan folders in a new tab.
- **Find in the terminal.** ⌘F, with regex and case options.
- **Prompt jumps.** ⌘⇧↑ and ⌘⇧↓ move between your shell prompts (with shell integration on).
- **Themes.** Kimbo Dark and Kimbo Light built in, more from the community gallery in one click, or your own JSON file. See [docs/themes.md](docs/themes.md).
- **Inline images.** The kitty graphics protocol and iTerm2's inline images (OSC 1337), so `kitten icat`, `imgcat` and Claude Code's thumbnails show in the terminal.
- **Claude Code companion.** Per pane: the model, the session and your rate limits, and a notification when Claude finishes or needs you.
- **Links and paths.** ⌘-click a URL to open it, a file path to open it in its app, ⌘⇧-click to reveal it in Finder.
- **Session restore.** Tabs, panes, working folders and scrollback come back when you reopen Kimbo.
- **Kimbo.** A character in the corner of your choice who reacts to what happens in your terminal. Drag it to another corner, or turn it off in Settings.
- **What's new.** After an update, Kimbo tells you what changed.
- **Everything is a setting.** Settings (⌘,) covers fonts, themes, window opacity, cursor, keybindings, workspaces, Claude Code and updates, and writes a plain TOML file you can edit too.

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| ⌘K | Command palette |
| ⌘O | Projects |
| ⌘N | New window |
| ⌘T | New tab |
| ⌘⇧T | Reopen closed tab |
| ⌘⇧W | Close tab |
| ⌘D | Split right |
| ⌘⇧D | Split down |
| ⌘W | Close pane |
| ⌘↑ ⌘↓ ⌘← ⌘→ | Move between panes |
| ⌘] and ⌘[ | Next and previous tab |
| ⌘1 to ⌘9 | Go to tab 1 to 9 |
| ⌘F | Find in terminal |
| ⌘L | Clear the terminal |
| ⌘⇧↑ and ⌘⇧↓ | Previous and next prompt |
| ⌘+ and ⌘- | Bigger and smaller text |
| ⌘0 | Text size from Settings |
| ⌘, | Settings |
| ⌘H and ⌥⌘H | Hide Kimbo, hide all other apps |
| ⌘Q | Quit |

Every shortcut but ⌘1 to ⌘9, the text size and hiding can be changed in Settings, Keybindings.

## Configuration

Kimbo keeps everything in `~/Library/Application Support/kimbo/`. The settings live in `config.toml` there; Settings writes it, and Kimbo picks up changes you make by hand right away.

```toml
[font]
family = "JetBrains Mono"
size = 14.0

[theme]
name = "kimbo-dark"

[workspace]
scan_dirs = ["~/Projects"]

[kimbo]
enabled = true
corner = "bottom_right"
```

Themes you add go in the `themes/` folder next to it.

## Building from source

You need macOS 13 or later on Apple Silicon, Xcode 26 or later (for the Metal shader compiler and the app icon) and [Rust](https://rustup.rs). The pinned toolchain in `rust-toolchain.toml` installs itself on the first build.

```sh
git clone https://github.com/lucatescari/kimbo-terminal.git
cd kimbo-terminal
cargo run --release
```

That runs Kimbo straight from the build folder. To make an unsigned `Kimbo.app`, run `./scripts/release.sh unstable --dry-run`; the app lands in `target/release-bundle/`.

## Project layout

```
src/              the app: windows, tabs, panes, settings, palette, Kimbo, updater
tests/            integration and pixel tests (headless Metal, see CONTRIBUTING.md)
crates/
  kimbo-vt/                  the terminal engine
  kimbo-config/              config file, themes and their tokens
  kimbo-terminal/            PTY spawning and reading
  kimbo-workspace/           project detection for ⌘O
  kimbo-claude-statusline/   Claude Code status line helper (bundled)
  kimbo-claude-notify/       Claude Code notification helper (bundled)
assets/           fonts, icons, Kimbo's pictures, built-in themes
packaging/        Info.plist, entitlements, app icon, updater public key
scripts/          release, bundling and test scripts
tools/            update signer, VT recorder and reference
fuzz/             fuzz targets for the engine
whats-new/        the notes Kimbo shows after an update
docs/themes.md    how to write a theme
```

## Contributing

Issues and pull requests are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for how to build, test and send a change. Themes go to the [kimbo-themes](https://github.com/lucatescari/kimbo-themes) repo.

## License

[MIT](LICENSE). Third-party code and assets are listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
