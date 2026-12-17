# Changelog

All notable changes to Kimbo are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0/).

## Unreleased

### Added

- **Kimbo 2: What's new.** After an update, Kimbo shows the notes written for the new version, with pictures. Notes are read from the repository, so they can be fixed without a new release. Settings, About opens them again.
- **Kimbo 2: a rebuilt Kimbo, native and faster.** Your settings, themes and tabs come along.
- **Kimbo 2: smaller tabs, if you like them.** Settings, Appearance, Fit tabs to their titles makes each tab only as wide as its title needs. Tabs never get wider than they are now. It is off by default.
- **Kimbo 2: images from Claude Code are drawn in the terminal.** When Claude Code reads an image, like a screenshot, Kimbo 2 now shows a thumbnail of it inline, as Ghostty and kitty do. This needs Claude Code's fullscreen view (`/tui fullscreen`). Other programs that send images with the kitty graphics protocol, like `kitten icat`, work too. Images move with the text as it scrolls and go when the screen is cleared.
- **Kimbo 2: a border around a single pane, if you like it.** Settings, Appearance, Border around a single pane outlines the focused pane even when the tab has only one. It is off by default.
- **Kimbo Next preview: the Kimbo character is back.** The text badge is gone. Kimbo Next shows the same Kimbo picture as this app again, with the same faces, movements, hearts and sparkles, speech bubbles, drag to a corner and right-click menu.
- **Kimbo Next preview: right-click in the terminal shows Copy, Paste and more.** The menu also has Select All, Clear, Split Right, Split Down and Find, each with its shortcut. With mouse reporting on, the right-click still goes to the program; hold Shift to open the menu.

### Changed

- **Kimbo 2: What's new is a bubble next to Kimbo.** After an update, Kimbo tells you the main points in a small bubble in its corner, and you can keep working while it is up. It closes on Nice, or when you start typing. Read all notes opens every note you missed, with pictures. With Kimbo turned off, the bubble sits in Kimbo's corner on its own.
- **Kimbo 2: renaming a tab edits the name in place.** Double click a tab (or right click, Rename) and its name becomes editable right where it is, with no extra box. The tab's outline lights up and the close button steps aside until you press Enter or Escape.
- **Kimbo 2: a thinner ring around the selected card.** The chosen theme or Kimbo in Settings has a slimmer accent ring, closer to the lines around the focused pane and the active tab.
- **Kimbo 2: a calmer outline around the focused pane.** The outline still uses the theme's accent color, but softened, so bright accents like orange no longer shout.
- **Kimbo 2: a new look for Kimbo.** The app icon and the Kimbo character are now neutral black and grey, matching the app's own black, instead of the old blue tint. The dark icon's tile is a little lighter, so its edge shows against a dark Dock and it no longer looks smaller than the icons beside it.
- **Kimbo 2: themes color the tabs and borders again.** A theme's tab colors and border color now show in Kimbo 2, as they did in Kimbo 1. With Jack-o'-Lantern, for example, the active tab's name is orange and the lines between areas are warm brown. Themes that do not set these colors look as before.
- **Kimbo 2: clearer key caps.** Shortcut keys read better: brighter text, a firmer edge and larger ⌘ ⇧ ⌥ symbols. On the Keybindings page each shortcut is one cap that brightens when you point at its row.
- **Kimbo 2: no more "Run a command" box in the tab row.** The tabs get its room. ⌘K still opens the command palette.
- **Kimbo 2 uses less CPU while Claude runs.** Watching for Claude branches and forks no longer starts a login shell every few seconds. Kimbo finds `claude` once and asks it for the session list only when Claude's sessions changed.
- **Kimbo 2 uses less CPU while idle.** The Claude panel no longer lists every process on your Mac every two seconds. It looks only at the programs running in your panes, and reads Claude's settings file again only when it changed.
- **Kimbo 2: calmer notifications.** Toasts now show a single clear icon coloured by meaning instead of a filled ball: a green check for done, a red alert for errors, an info circle for notes. Claude's notifications lose the coloured stripe: finished shows a green check and needs permission shows a yellow shield.
- **Kimbo 2: Choose your Kimbo is on the Kimbo page of Settings.** It was under Appearance.
- **Kimbo 2: window and cursor settings moved to Appearance.** Background opacity and Transparent black background were on General. Cursor style and Cursor blink were on Advanced. They are now in Window and Cursor sections on Appearance. They work as before.

### Fixed

- **Kimbo 2: the Keybindings page keeps its spacing.** On long Settings pages the gap under the description shrank to nothing.
- **Kimbo 2: the breathing tab dot is smooth and stays centred.** The dot shrank in whole pixel steps, so it stuttered, and every other step sat half a pixel up and to the left. It now scales smoothly about its centre.
- **Kimbo 2: no more "U" squares in Settings, Workspaces.** Each scan directory had a square with a letter meant to stand for the folder. For folders stored as full paths it showed "U" (from `/Users`) on every row. The square is gone; each row shows the folder name and its path.
- **Kimbo 2: ⌘W closes the pane, not the whole tab.** Some config files from early Kimbo versions bind Close tab to ⌘W. Kimbo 2 then gave ⌘W to Close tab and left Close pane with no shortcut, so ⌘W in a split closed every pane. A shortcut in the config file can no longer take a key from an action you did not change, the same rule the Keybindings page follows. ⌘W closes the pane again and ⌘⇧W the tab.
- **Kimbo 2 reports its cell size in real pixels.** On a Retina screen it told programs each cell was half as big as it is. Images that programs size to the cell, like Claude Code's thumbnails, now come out at the screen's full sharpness, as in Ghostty.
- **Kimbo 2 tells programs its real name and version.** Asked which terminal it is (XTVERSION), it answered with an internal engine name, `kimbo-vt 0.0.0`. It now answers `kimbo` and the app's version.
- **Kimbo 2: the Settings window has round corners all around.** The side list of pages filled the corners on its side, so they showed square. They now follow the window's rounded edge in Kimbo Dark and Kimbo Light.
- **Kimbo 2: voice input works in programs run in Kimbo.** Claude Code's voice mode and other tools can now ask for the microphone. macOS shows its usual permission prompt the first time.
- **Kimbo 2: block characters and powerline separators fill their cells.** Prompt themes with arrow segments no longer show a fringe where a segment ends, block art (like the Claude Code mascot) has no lines through it, and box-drawing lines meet across rows at any line height.
- **Kimbo Next preview: pasting an image into Claude Code.** With only an image on the clipboard, ⌘V in Claude Code now attaches the image, as it does in this app. Before, nothing happened.
- **Kimbo Next preview: pasting text with Windows line endings.** Each line now presses Enter once, as in this app, not twice. Inside a bracketed paste, line endings are now sent the way this app sends them.
- **Kimbo Next preview: pasting into the find bar, palette and Settings fields.** A copied line that ends in a line break no longer leaves spaces at the end of the field.
- **Kimbo Next preview: copying from the find bar, palette and Settings fields.** ⌘C now copies the selected text of the field, as in this app.

## 1.2.9 - 2026-12-16

### Added

- Kimbo now also saves your interface settings and open tabs as JSON files in its settings folder, so a future version can carry them over.
- **Try Kimbo Next.** Settings > About now has a Kimbo Next section. It downloads a preview of the new Kimbo, rebuilt in Rust, checks that the download is genuine, and opens the installer. Kimbo Next is a separate app. It starts with your current settings, themes and tabs, keeps its own changes in its own folder, and never changes this app's files.
- **Kimbo Next preview: new design.** The preview now uses the new look: Kimbo Dark and Kimbo Light themes, the Geist fonts, a new title bar, pill-shaped tabs, a pane header and a status bar showing the shell's process and folder.

### Fixes

- **The Claude status no longer goes blank now and then.** A status check could drop an answer it had already received when another process started at the same moment.
- **A new tab or pane no longer opens without a shell now and then.** When several terminals started at the same moment, for example while restoring your tabs, one of them could fail to start its shell. Terminals now start one after another.

## 1.2.8 - 2026-12-13

### Added

- **File names without a folder are clickable.** A name like `shot.png` or `watcher.rs` in terminal output now becomes a link when a file by that name exists. Kimbo looks in the pane's working directory first and then in your Downloads, Desktop and Documents folders, so a file Claude Code saved "to your Downloads folder" opens with Cmd+click even though the text never says where it is. If the same name exists in more than one of those places, the working directory wins.

### Fixes

- **A path created after you hovered it becomes clickable.** Kimbo remembered a "not found" answer for as long as the tab lived, so a file or folder that a tool named first and created a moment later stayed unlinked if the pointer had already passed over it. A miss is now forgotten after two seconds.

- **Security and dependency refresh.** serde_json moves to 1.0.157, which fixes three advisories (RUSTSEC-2026-0649, 0650 and 0659). The one that mattered for Kimbo let deeply nested JSON overflow the stack, and Kimbo parses JSON from its local notification socket, so another program on the Mac could have crashed it. Also updated: rustls 0.23.49, tokio 1.54.2, Sentry 11.27 in the browser and Vite 8.4.2. Tauri stays on 2.12 because the Sentry plugin does not support 2.13 yet. 2.12.7 has no known advisories.

### Changed

- **Quieter labels in Settings.** Section headings, the sidebar heading, the theme card badge and the coming soon tag now read in sentence case without the wide letter spacing, at a slightly larger size. Titles in Settings, About and the welcome screen use a lighter weight, and the drop hint over a pane no longer starts with a paperclip emoji.

## 1.2.7 - 2026-11-18

### Performance

- **Hidden tabs no longer hold a GPU renderer.** Every terminal keeps its own WebGL context, and on WKWebView each one is backed by IOSurfaces shared with the GPU process: about 50 MB of graphics memory per tab, kept alive while the tab was out of view. A session now drops its WebGL addon when its tab is hidden and gets it back on the frame the tab is shown again. Ten idle tabs measured 733 MB before and 369 MB after, with the graphics share going from 672 MB to 180 MB.

- **PTY output is flow controlled.** The Rust reader thread used to forward bytes as fast as the shell produced them, while xterm.js parses at a fraction of that rate, so a long `cat` queued tens of megabytes of base64 inside the webview (780 MB peak for a 100 MB stream). The reader now stops at 1 MiB of unacknowledged bytes and resumes once the webview has parsed down to 256 KiB, which fills the PTY and blocks the writer the way a native terminal does. Since macOS hands out about 1 KB per read under that back pressure, the reader also coalesces bulk output into 64 KB chunks before emitting, so there are far fewer events and acks. A 100 MB stream now renders in 7.2 s instead of 8.8 s with a 393 MB peak, and Ctrl-C lands within a fraction of a second of what is on screen.

## 1.2.6 - 2026-11-06

### Fixes

- **Settings no longer lists a shortcut that did nothing.** Settings > Kimbo showed ⌃T for hiding Kimbo, but no key was ever wired to it (and ⌃T is the shell's swap-characters key). To hide Kimbo for the session, right-click it and choose **Hide for this session**.

- **Text no longer vanishes from the terminal for the rest of the session.** After the Mac ran short of memory, most letters could disappear from a pane. The text was still there (selectable, scrollable, copyable) but drew as blank space until Kimbo was quit. macOS had reclaimed the GPU process, and Kimbo rebuilt the renderer but kept its old glyph images, which by then were empty. The glyph atlas is now discarded whenever the renderer is replaced, and the text is back on the next frame. All panes with the same font share that atlas, so every one of them redraws from scratch at that moment; otherwise the other panes would keep drawing from glyph positions that now hold different letters.

- **The vendored copy of tao is gone.** tao 0.37.2 ships the macOS 27 crash fix ([tauri-apps/tao#1354](https://github.com/tauri-apps/tao/pull/1354)) that Kimbo had been carrying as a patched 0.37.1 since 1.2.4, so the app now uses the released crate. The release also brings two upstream fixes for macOS aborts during window and file drags.

- **Routine dependency refresh.** Tauri 2.12.5, wry 0.57.1, the dialog and notification plugins, Sentry 0.49.5 on the Rust side and 11.10 in the browser, Vite 8.3.5 and Vitest 5.1.

### Security

- **Certificate checks for update downloads are patched.** rustls-webpki 0.103.15 could accept a certificate chain through an intermediate that should have been distrusted (RUSTSEC-2026-0382). It sits under the updater's HTTPS client, the one network path that runs what it fetches. Now on 0.103.16.

- **The updater plugin moved to zip 9, so the zip advisories are fixed rather than ignored.** tauri-plugin-updater 2.14.1 replaces zip 4.6.1 with 9.3.0, which clears RUSTSEC-2026-0429 and the newer zip advisories (one rated critical) along with the three that `.cargo/audit.toml` used to ignore. zip is only compiled for the Windows install path, so the macOS app never contained it, but the audit no longer needs any exceptions.

- **tokio 1.54.1.** 1.54.0 had a use-after-free race in `tokio::time::Interval` on the multi-threaded runtime (CVE-2026-115567). Kimbo does not use `Interval` itself, but its dependencies run on the same runtime.

## 1.2.5 - 2026-10-20

### Fixes

- **The macOS 27 crash fix now comes from upstream tao.** The `sendEvent:` change Kimbo vendored in 1.2.4 was merged into tao as [tauri-apps/tao#1354](https://github.com/tauri-apps/tao/pull/1354) on 2026-10-12, extended to the application and window delegates, the view and the run loop callbacks, so any AppKit exception raised beneath one of them reaches the system handler instead of aborting. No tao release includes it yet, so Kimbo now vendors tao 0.37.1 with that exact upstream patch applied. The vendored copy goes away with the first tao release that ships it.

### Security

- **The TLS library used to download updates is patched again.** rustls 0.23.45 carried four advisories published on 2026-10-14, RUSTSEC-2026-0346 to 0349: `Debug` output exposing session secrets, buffered data sent to the outer server after an ECH rejection, a 1 GiB allocation during certificate decompression before authentication, and a downgrade to classical key exchange after an unauthenticated ServerHello. All low to medium, and none known to be reachable through the updater, but it remains the one network path that runs what it fetches. Now on 0.23.46.

- **Three `zip` advisories are recorded as not applicable rather than left red.** cargo audit flags zip 4.6.1 (RUSTSEC-2026-0367 to 0369, SUID bits, symlink targets and permissions during extraction, one of them rated critical). It reaches the tree only through the updater plugin's Windows-only install path, which is never compiled into the macOS app, and the latest updater still requires zip 4, so there is nothing to upgrade to. The three ids are ignored in `.cargo/audit.toml` with that reasoning, so the audit job fails for things that can reach a build and not for this. The older quick-xml ignores are gone, since every dependency has moved past the affected versions.

### Notes

- Tauri 2.11.6 to 2.12.4, with the npm packages and every plugin moved in lockstep (dialog 2.8, notification 2.7, opener 2.7, process 2.4, updater 2.14). Tauri 2.12 stops a capability that denies a command for remote origins from also denying it for the app itself, loads `asset://` files off the event loop thread, and stops queuing large channel payloads for webviews that have closed. The September advisory about the channel fetch command (GHSA-w28w-mhc8-qvjv) was already fixed in 2.11.6, which 1.2.3 shipped.
- Sentry Rust SDK 0.42 to 0.49 and tauri-plugin-sentry 0.5 to 0.8. Client options are now built with setters, and native crash capture uses the SDK's own minidump integration instead of the plugin's. As before, the crash reporter process only starts when telemetry is on.
- Sentry browser SDK 10 to 11 in the webview. Version 11 removed `sendDefaultPii` and collects user info, headers, bodies and query strings by default. Kimbo now switches every one of those categories off explicitly and strips the user and host from each event before it leaves the webview, which is the same promise as before stated in the new vocabulary. Events still travel through the Rust client, which only has a DSN when telemetry is on.
- The rest of the Rust tree refreshed: `dirs` 7, `notify` 8, `toml` 1.1, `window-vibrancy` 0.8, and the unused `nix` dependency removed from both crates that declared it. On the npm side everything within range, which includes the `source-map-js` fix Dependabot had queued in #35 (development-only, GHSA-68fv-2mgg-jv7q).
- CI actions moved to their Node 24 releases (checkout v7, setup-node v7, install-action 2.87.29, current rust-toolchain stable), still pinned by commit SHA. GitHub's runners had started forcing the Node 20 versions onto Node 24 with a deprecation warning on every run.

## 1.2.4 - 2026-10-03

### Fixes

- **Kimbo no longer quits out of nowhere on macOS 27 after you click in the terminal.** macOS 27 shows a small floating helper near the text cursor in text fields, and Kimbo's terminal input counts as one. When that helper went away and the mouse moved back over its spot, macOS tripped over one of its own internal checks. An ordinary Mac app shrugs that off: macOS notes it in the system log and carries on. Kimbo's window layer sat in the way of that safety net and turned it into an instant crash instead. It now lets macOS handle it the way it would anywhere else, so the same moment passes without anything happening.

- **A tab can no longer become unclickable.** Right-clicking a tab, or pressing one and letting go over the terminal, left a half-started drag behind. Moving the mouse across that tab later, with no button held, finished starting it: the tab took on its dragging style, which ignores the mouse entirely, so it lost its hand cursor and stopped responding to clicks while the keyboard still reached it. Clicking any other tab then made it permanent for the rest of the session. Only a left-button press held down now starts a drag, the release is noticed wherever it lands, and a new press always tidies up after the last one.

## 1.2.3 - 2026-09-26

### Security

- **Terminal hyperlinks now only open http, https, mailto and file URLs.** An OSC 8 hyperlink carries its target inside the escape sequence, so the program writing to the pane chooses the URL while the text you see is separate and can say anything else. A line of output could offer you "release notes" and hand the system a custom protocol handler on Cmd+click, of the kind installed apps register for themselves. Anything outside the four schemes is now refused and logged instead of opened. `ls --hyperlink`, eza, bat and git keep working, since those emit file:// links.

- **Opening a file is now limited to the places terminal output actually points at.** Cmd+click on a path was granted the whole filesystem, so a compromised web view could have asked macOS to open anything, including an application under /System or /Applications. The permission now covers your home directory, mounted volumes under /Volumes, and the temp directories, which is where screenshots, project files and build output live. A path outside those roots no longer opens.

- **A Claude session id is checked before it becomes a file name.** The HUD reads per pane statistics from `~/.claude/projects/<cwd>/<session id>.jsonl`, taking the session id straight out of `~/.claude/sessions/<pid>.json` without looking at its shape. An id carrying `..` segments walked back out of that directory, so the numbers shown for a pane could have come from any file your account can read. Only a bare UUID reaches the path now. This needed write access to your own `~/.claude` directory, so it crossed no privilege boundary, but the check belongs there regardless.

- **The TLS library used to download updates is patched.** rustls 0.23.43 accepted TLS 1.3 handshake messages across encryption level boundaries (RUSTSEC-2026-0285, medium). It reaches Kimbo through the updater's HTTP client, which is the one part of the app that fetches something over the network and then runs it, so it is worth naming rather than filing under routine dependency noise. Now on 0.23.45.

- **Shells are started without doing anything unsafe between fork and exec.** A forked child inherits one thread and all of the parent's locks, so the window between `fork()` and `exec()` is limited to a short list of operations the system guarantees are safe there. Kimbo was setting environment variables, formatting strings and allocating in that window, any of which can deadlock the new process against a lock another thread happened to hold at the moment of the fork. The result would have been a pane that opens and then hangs with no shell and no error. Everything the child needs is now prepared in advance, leaving it to change directory and exec.

### Notes

- Dependencies refreshed across both ecosystems: 77 crates and 62 npm packages to their latest semver-compatible versions, plus vitest 5 and jsdom 30. Both test suites pass unchanged on the new majors. `cargo audit` reports no vulnerabilities and `npm audit` none at any severity. Six Rust crates (`sentry`, `tauri-plugin-sentry`, `notify`, `window-vibrancy`, `dirs`, `serial_test`) are a major version behind and still need manifest changes; they are untouched here.

- Every GitHub Actions step in CI is pinned to a full commit SHA rather than a tag or branch, so an upgrade shows up as a diff instead of happening silently between two runs of the same workflow.

## 1.2.2 - 2026-09-21

### Features

- **The tab dot now lights up for codex, not just Claude Code.** A tab whose pane is working has shown a breathing dot for a while, but only ever for Claude Code, because that dot reads Claude's own session state. codex kept animating its spinner inside the tab label instead, so the same idea looked different depending on which tool you ran. codex now gets the same dot, read from the spinner it puts in the terminal title, and the spinner comes out of the label. A tab running both shows whichever state matters more: Claude waiting on you outranks codex merely working. As a side effect the codex tab label stops changing width ten times a second while it thinks.

- **Hovering an image path shows the picture.** Point at a `.png`, `.jpg`, `.gif` or `.webp` path anywhere in the terminal and a thumbnail appears centred just above the link, captioned with the file name. It holds still while you move along the link. Cmd+click still opens it in Preview, Cmd+Shift+click still reveals it in Finder, and any keystroke dismisses it. Nothing about it is anchored to the character grid, so it also works inside full-screen programs like Claude Code, which own every cell and leave no room for a real inline image.

### Fixes

- **Opening a pane and moving the mouse straight over it no longer throws.** For the few milliseconds between the terminal appearing on screen and its shell process being ready, the pane was hoverable but did not yet know its working directory. A hover in that window failed silently in the background instead of underlining anything, and was reported as a crash. It now reads the directory from somewhere that exists for the pane's whole life.

- **The file paths Claude Code prints are clickable again.** Claude Code shows an attachment as `[image]` followed by an absolute path, and lays its transcript out itself: a long path is broken at the pane width with each remainder indented underneath. No part of it could be clicked. The tag was glued to the front of the path, so the first row resolved to nothing, and the indented remainder had no slash in it, so it did not look like a path at all. Kimbo now joins the pieces back up, across as many as three continuation rows, and underlines a join only when the whole path exists on disk. Paths broken by the terminal's own wrapping are joined too.

- **Updating no longer leaves your shells running in the background.** The sweep that hangs up every shell on quit had exactly one caller, the Cmd-Q path, so the updater's restart went around it. Tauri does not run `Drop` on managed state, which meant an in-app update reparented every shell in the window to launchd, along with whatever was running in it. They stayed there: one machine had seven orphaned shells up to 18 hours old, holding 2.2 GB of compressed memory between them, from two earlier updates. Both relaunch paths now sweep first.

- **A blank, unresponsive window after the machine runs low on memory.** WKWebView reports WebGL context loss whenever its GPU process goes away, and Kimbo answered every loss by building a new context on the next window focus. That call is a synchronous IPC to the GPU process, so when the process is up but unable to answer, which is what memory pressure produces since macOS kills it and the replacement cannot get the resources to start, the renderer's main thread parks in the kernel and the window paints nothing and takes no input, at 0% CPU, until the GPU process is killed by hand. The platform offers no way to time-box that call, so the first stall cannot be prevented; what is fixed is the repeat. A context creation that blocks the main thread, or fails outright, now retires the GPU renderer for the session instead of re-entering the same wait on every Cmd-Tab.

- **A hung `claude agents` probe no longer runs forever.** Branch and fork detection asks the CLI what sessions exist by running `claude agents --json` through a login shell, and it waited for the answer with no deadline. A probe that never returned held its thread, a login shell and a ~150 MB Node process for the rest of the session; one was found still resident 47 seconds in, on a machine that was already out of memory. The probe now gives up after five seconds and kills the whole process group, not just the shell: killing only the shell would have left the Node process running and reparented to launchd.

## 1.2.1 - 2026-08-28

### Changed

- **The accent colour now comes from the theme, and the Accent setting is gone.** The setting wrote the accent inline onto the window, where it outranked the theme permanently: you could switch themes all day and the selection, active tab and highlights stayed the colour you picked months ago, with nothing on screen explaining why. The accent now follows the theme's own `panel.activeBorder` — the key theme authors already use to say "this is my colour" — so Claude Red accents in its orange `#d97757`, Matrix in `#00ff41` and Gruvbox in `#fabd2f`, where all three previously borrowed whatever blue their palette happened to carry. Twelve of the twenty-one published themes look different, and more like themselves, as a result. Density and Tab style keep their place in Settings, now under Appearance. If you had a custom accent set, it is retired on next launch; pick a theme whose accent you like, or edit one at [themes.kimbo.tescari.dev](https://themes.kimbo.tescari.dev).

### Features

- **Branching or forking a Claude conversation opens the other side in its own pane.** Run `/branch` and Kimbo splits the pane, resuming the original conversation beside the branch. Run `/fork` and it opens the background session that was created. Settings → Claude Code chooses where it opens: a split beside the pane, a split above and below, or a new tab, and the whole thing can be switched off.

- **Releases are now identified by their source, not just their version.** Every build carries the git commit it was compiled from, shown in Settings → About as `1.2.1 (a2fnd4f)`. A stable release cut from the same commit as the current unstable preview is now automatically released under the version that preview declared, so testing `1.2.1-unstable.3` genuinely means testing `1.2.1`. See [docs/release-identity.md](docs/release-identity.md).

- **Theme previews now show a mock Kimbo window instead of coloured bars.** Each card renders a title bar, a prompt line, output and a block cursor in the theme's own colours, so you can see how text actually reads against the background before switching. Themes you have installed show a genuinely multi-coloured prompt; ones you have not installed yet fall back to fewer colours in the same layout, because the community index only carries four.

### Fixes

- **The terminal scrollbar auto-hides again, and is back to 6px.** xterm 6 replaced the native scrollbar with its own, which silently disabled every scrollbar style and the auto-hide logic at once, leaving a permanently visible 14px bar. It also fixes a longer-standing bug the rewrite exposed: the old thumb was hardcoded white, so on light themes it had been invisible.

### Notes

- Dependencies updated across both ecosystems. `cargo update` clears six RustSec advisories (unsound `anyhow`, `event-listener` and `memmap2`; `rand` 0.7, `scc` and `fxhash` dropped from the tree entirely), taking cargo audit from 24 informational warnings to 18. The rest are the Linux-only GTK3 stack this macOS app never ships. Neither ecosystem reports any vulnerability.

- Major upgrades to xterm 6, Vite 8 (now bundling with Rolldown), TypeScript 7 and `@types/node` 26. CI moves to Node 22 for Vite 8's engine floor.

- A release now refuses to run from a dirty working tree, since the stamped commit would not describe what was built. `KIMBO_ALLOW_DIRTY=1` overrides it.

## 1.2.0 - 2026-08-13

### Features

- **Notifications can now appear at the top of the window.** Settings → Appearance → Notifications switches between bottom (default) and top. The change applies immediately in the current window, including to notifications already on screen.

### Fixes

- **Terminal hyperlinks no longer drift onto unrelated text during long sessions.** Once the scrollback filled up, each new line shifted every stored link position by one without moving the link with it. Ordinary prose would underline as a hyperlink, and Cmd+clicking it could open a URL printed hours earlier. Link positions now follow their line as the buffer scrolls, and are discarded once that line falls out of scrollback.
- **Switching tabs no longer makes the terminal jump and reflow.** Panes in background tabs had their Claude HUD strip removed, so the terminal grew by the strip's height while hidden and shrank again on return. Each change refit the terminal, changed the row count and resized the shell, which showed up as content shifting and flickering for a second or two after every switch. Background panes now keep the strip and skip only the status check.
- **The tab bar no longer flickers or swallows clicks while a TUI animates the terminal title.** Programs like codex update the title with a spinner ~10 times per second; each update used to rebuild the whole tab bar, destroying the tab under the cursor mid-hover and mid-click. Title changes now patch the existing tab label in place.
- Claude notifications now clear after 15 seconds instead of 30, so they no longer read as stuck.

## 1.1.0 - 2026-07-17

### Features

- **You can now follow preview builds from the About window.** Settings → About has an update channel switcher: pick unstable to receive preview releases as they are cut, and use "Reinstall latest stable" to go back. Unstable builds are previews and may be rough. The channel can also be set in config as `updates.channel`, which is `"stable"` unless you change it.
- **Updates install with live progress.** Downloading and installing an update reports streamed progress instead of appearing to hang.
- **The installer window is branded.** The .dmg used to open to a bare white Finder window with no title and visible dot-files. It now has a designed background in the Kimbo palette with a wordmark, a drag arrow, and frosted tiles behind the icons, rendered for retina displays.

### Notes

- `release.sh` gained the unstable channel that publishes those preview builds, and the volume name in the DMG is now "Kimbo".

## 1.0.3 - 2026-07-13

### Fixes

- **The tab bar no longer slides continuously and flashes while you sit on a far-right tab.** With the strip overflowing, three coupled defects fed each other: the scroll arrows were siblings of the scroll region, so toggling them changed the very width used to decide whether they should be visible; every render restarted a smooth scroll animation, including on badge updates and the 2s CWD poll; and every render rebuilt all tab DOM. Arrows are now absolute overlays, scrolling happens only when the active tab is genuinely clipped, and tab buttons are reused rather than wiped.

## 1.0.2 - 2026-07-13

### Notes

- No functional changes. Version bump and rebuild only, with code identical to 1.0.1.

## 1.0.1 - 2026-07-09

### Notes

- No user-facing changes. `cargo audit` in CI now ignores RUSTSEC-2026-0194 and RUSTSEC-2026-0195, two quick-xml advisories reaching Kimbo only transitively through `plist` and the Windows-only `tauri-winrt-notification`, neither of which had an upstream fix available at the time.

## 1.0.0 - 2026-06-29

First stable release. Kimbo is out of beta: the config format, keybindings, and
theme JSON schema are now considered stable for the 1.x line.

### Fixes

- **Closing a secondary window now reaps its shells immediately.** A window opened with ⌘N closes its panes' PTYs (and their whole process trees) the moment the window closes, instead of leaving them running until you quit the app. The global PTY manager is keyed by session rather than window, so the window-close path now tears them down explicitly.

## 0.16.2

### Features

- **Open files from the terminal.** Cmd+click a file path in terminal output to open it in your default app for that file type (your editor for code, Preview for images). Cmd+Shift+click still reveals it in Finder.

### Fixes

- The surviving pane now fills the window after a resize-then-close, instead of leaving a gap.

### Security

- Bumped `rustls-webpki` to 0.103.13 (RUSTSEC-2026-0104).

### Notes

- CI now runs `cargo audit` directly and fails only on actual vulnerabilities.

## 0.16.1

### Security

- Enabled a restrictive Content-Security-Policy for the webview (it was previously disabled), constraining script, style, connect, and image sources.
- Community theme installs now sanitize the theme slug before touching the filesystem and only download over HTTPS from the official `kimbo-themes` host, closing a path-traversal/SSRF gap if the community index were compromised.
- The Claude notify socket is now created with private permissions (`0700` directory, `0600` socket), and the unused shell-open capability/plugin was removed to shrink the IPC surface.

### Performance

- The per-pane Claude HUD process probe now runs only for the visible tab and only when the HUD is enabled, eliminating a continuous `ps` scan across hidden tabs and when the HUD is turned off.

### Notes

- Added GitHub issue and pull-request templates and a Code of Conduct.
- CI now enforces `cargo clippy -D warnings`, `cargo fmt --check`, and a dependency audit.

## 0.16.0

### Features

- **Multiple windows.** ⌘N opens a new window, each with its own tabs and session. New windows start fresh; closing a window that's running a process asks first. (Quitting the app still closes everything.)
- **Terminal bell.** Programs that ring the bell now flash the pane, badge the tab when it's in the background, and can optionally play a short sound. Toggle both in Settings → General → Bell.
- **Rename tabs.** Double-click a tab (or right-click → Rename) to give it a custom name. Custom names survive restart and aren't overwritten by the working directory.
- **Jump between prompts.** ⌘⇧↑ / ⌘⇧↓ scroll to the previous/next command prompt (requires Kimbo shell integration).
- **Click-to-focus on an inactive window.** Clicking a pane in a background Kimbo window now focuses that pane on the first click, so you type where you clicked.

### Fixes

- Hardened the PTY manager and the Claude integration install paths against rare panics, so a poisoned lock or unusual filesystem path can no longer crash the app.
- Session layout is now flushed on quit, so the last layout is never lost.

### Notes

- Kimbo now documents a minimum of **macOS 13 (Ventura)**. Added a `SECURITY.md` with a private vulnerability-disclosure contact.

## 0.15.5

### Fixes

- Restore each tab's working directory on every shell, not just OSC 7-aware ones.

## 0.15.4

### Features

- Settings: keybindings are grouped by category and the whole row is clickable to rebind.

## 0.15.3

### Fixes

- Run blocking Claude Code commands off the main thread, fixing a startup beachball.

## 0.15.2

- Maintenance release.

## 0.15.1

### Fixes

- Light themes are now readable — transparency is only applied when the window is translucent.

## 0.15.0

### Features

- **Opt-in crash reporting.** Sentry-based crash and error reporting for both the Rust backend and the webview, off by default, with a Settings toggle. (#10)
- **Rebindable keybindings.** All shortcuts are rebindable (macOS-aware: the native menu keeps its accelerators), backed by an action registry with chord support, plus a "Reset all settings" action. (#13)
- Clickable file paths: Cmd+click a path in the terminal to reveal it in Finder.

### Fixes

- Settings modal no longer opens twice on first open.

## 0.14.2

### Performance

- Added a comprehensive memory-leak regression suite and fixed the leaks it surfaced: leaked `setInterval` handles across tabs/panes/status-bar, leaked blob URLs on terminal disposal, and unbounded growth of the notification timestamp map. Also optimized the OSC 8 hyperlink hot path.

## 0.14.1

### Fixes

- Claude Code HUD: the top-bar account email and rate-limit usage % no longer go stale after logging out and back in as a different account. The email refreshes automatically when the active account changes (detected via `~/.claude.json`), and a previous account's usage figures are suppressed instead of shown as current. Figures that haven't been refreshed by a recent Claude turn are now flagged inline as stale. (#8, #9)

## 0.14.0

### Features

- ⌘O opens the command palette straight into projects mode (and toggles back out), so the shortcut always means "show me my projects."

## 0.13.9

### Fixes

- Drag-and-drop: route drops by bounding-rect and tolerate Tauri's mixed pixel reporting, so files/folders land in the pane under the cursor.

## 0.13.8

- Documentation updates.

## 0.13.7

### Features

- Claude rate-limit status line now shows the reset time alongside each usage percentage (e.g. `5h 47% (2h30m)`).

## 0.13.6

### Fixes

- Bounded OSC 8 hyperlink tracking so input lag no longer grows over long sessions (tools like `eza` / `ls --hyperlink` previously accumulated unbounded link ranges).
- Closed a terminal focus-listener race when a pane is disposed before its focus promise resolves.

## 0.13.5

- Reordered the Appearance settings for a clearer layout.

## 0.13.4

### Features

- Theme picker: search themes by name, author, or color, with a dark/light filter; the selected mode persists.

### Fixes

- Claude notifications: stopped 60-second idle pings — only real permission prompts now paint a notification.

## 0.13.3

### Fixes

- OSC 1337 inline images now hide when switching to the alternate screen buffer; ships the `imgcat` helper.

## 0.13.2

### Fixes

- Settings: fixed a flash on nav click, a double-open issue, and a broken "open in editor" action.

## 0.13.1

### Fixes

- Claude status line: gate the "update Claude Code" pill on the reported `version` field rather than on missing rate-limit data.

## 0.13.0

### Features

- Claude Code pane notifications: native macOS notifications and in-app toasts when a Claude session stops or asks for permission, including the tab name and working directory. Click a notification to focus the originating pane. Hooks auto-install on first detection; configurable in Settings → Claude Code (stop / permission / sound toggles) with an install-status row.

## 0.12.0

### Features

- Claude Code rate limits in the HUD: a bundled status-line shim (`kimbo-claude-statusline`) captures Claude Code's 5-hour and 7-day usage windows and renders them in the HUD, replacing tokens/cost when fresh. Smart auto-install on the first detected Claude session (never overwrites an existing custom `statusLine` without consent); toggle in Settings.
- Update toast: a clickable toast on launch when a new version is available.

## 0.11.0

- Maintenance release.

## 0.10.1

### Features

- Inline images (OSC 1337): render iTerm2-style inline images directly in the terminal (works with `imgcat`, `fastfetch`), with magic-byte format sniffing (PNG/JPEG/GIF/WebP, SVG rejected) and a size-bounded base64 decoder.

### Fixes

- Restore window translucency on refocus (macOS).

### Tech

- GitHub Actions CI for pull requests and pushes; README badges; CONTRIBUTING documents the green-CI requirement.

## 0.9.1

### Fixes

- Claude account info now resolves the `claude` binary via a login shell so the packaged `.app` finds it (matching the PATH a Terminal session has).

## 0.9.0

### Features

- Claude Code HUD: a per-pane status strip that detects a running Claude Code session and shows the account email, session id, model, token totals, cost estimate, and duration, with click-to-copy affordances. Configurable in a new Settings → Claude Code panel. Adds a general-purpose toast component.
- Reopen-closed-tab now restores each leaf's scrollback and offers a `claude --resume` line for panes that had a Claude session.

## 0.8.1

### Features

- File → Reopen Closed Tab (⌘⇧T) restores closed tabs, including their split layout and scrollback.

### Fixes

- Kill all PTY sessions cleanly on quit.

## 0.8.0

### Features

- Tab drag-and-drop reordering with a live preview, plus a scrollable tab bar with scroll arrows when tabs overflow.

## 0.6.0

### Features

- Background opacity: the "Background opacity" setting in Settings → General → Window is now live on macOS. A native `NSVisualEffectView` mounts behind the transparent webview and the chrome alpha scales with the slider (0–100), giving a real translucent-window aesthetic.
- Vibrancy uses the `Tooltip` material — the thinnest adaptive macOS material — so low slider values show meaningfully more of what's behind the window.
- Window appearance is pinned to the Kimbo theme via a new `set_window_theme` Tauri command so the vibrancy layer follows the app's light/dark theme instead of the system-wide appearance.
- Overlays (settings, command palette, welcome popup, modals) stay fully opaque at any slider value so their text remains readable.

### Fixes

- Corrected a stale `--bg` masking in `.pane`, `#tab-bar`, `#status-bar`, and `.pane-head` so every chrome surface participates in the translucency rather than only the title bar.
- Overrode xterm.js's default opaque `.xterm-viewport` and `.composition-view` fills so the terminal viewport itself sees the window-level translucency.
- Added a CSS audit test (`src-ui/window-opacity.test.ts`) that scans both our stylesheet and the vendored `xterm.css` for any opaque chrome fill not covered by an override, so this class of regression gets caught before shipping.

## 0.1.0 (Beta)

Initial public beta release.

### Features

- Terminal emulation via xterm.js with full color support
- Multi-pane layouts (vertical and horizontal splits)
- Tabbed windows with auto-naming from shell working directory
- Project launcher (Cmd+O) with auto-detection of Rust, Node, Python, Go, Git projects
- JSON themes in VS Code format with 3 built-in themes
- Community theme repository with in-app installation
- Settings UI with 6 categories (General, Appearance, Font, Keybindings, Workspaces, Advanced)
- Customizable keybindings with capture mode
- Native macOS menu bar
- TOML configuration at `~/.config/kimbo/config.toml`
- Clickable URLs (Cmd+click)

### Tech

- Rust + Tauri 2 backend
- Vanilla TypeScript + xterm.js frontend
- Raw PTY management (no alacritty_terminal dependency)
