# Security policy

## Supported versions

Only the latest stable release, and the current unstable build, get security fixes.

## Reporting a vulnerability

Please report security problems privately by email to **luca@tescari.dev**, not in a public issue. Include what the problem is, how to reproduce it and the Kimbo version and build id from Settings, About. Kimbo is maintained by one person, so replies are best effort, but every report is read.

## How updates are verified

Kimbo checks every update before it replaces itself. The download must match the minisign signature in the release manifest, made with the key whose public half is in `packaging/updater.pub` and compiled into the app, and the new app must carry a valid Apple Developer ID signature with the same bundle id. An update that fails either check is thrown away.

## What Kimbo sends over the network

Kimbo has no account and no usage statistics. What you type and what your programs print never leaves your Mac through Kimbo. Kimbo saves the scrollback of your open tabs to disk, in `~/Library/Application Support/kimbo`, so it can bring them back; only your user account can read these files. It goes online by itself in these cases only, always over HTTPS:

| When | Where | How to turn it off |
|---|---|---|
| Shortly after launch, to look for an update | GitHub releases of this project | Settings, About, Auto-update |
| Shortly after launch, to read the What's new notes | `whats-new/` in this repository | Cannot be turned off yet |
| When you open the theme gallery or install a theme | The [kimbo-themes](https://github.com/lucatescari/kimbo-themes) repository on GitHub | Do not open the gallery |
| When Kimbo crashed and you turned crash reports on | Sentry, in the EU | Off unless you turn it on |

GitHub sees your IP address with these requests, as with any download. Programs you run in Kimbo, Claude Code included, make their own connections.

## Telemetry

Crash reports through Sentry are off unless you turn them on in Settings. When on, Kimbo sends panic reports only, with paths and other personal details removed first. Kimbo works the same with them off.
