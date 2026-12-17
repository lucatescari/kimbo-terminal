# Security policy

## Supported versions

Only the latest stable release, and the current unstable build, get security fixes.

## Reporting a vulnerability

Please report security problems privately by email to **luca@tescari.dev**, not in a public issue. Include what the problem is, how to reproduce it and the Kimbo version and build id from Settings, About. Kimbo is maintained by one person, so replies are best effort, but every report is read.

## How updates are verified

Kimbo checks every update before it replaces itself. The download must match the minisign signature in the release manifest, made with the key whose public half is in `packaging/updater.pub` and compiled into the app, and the new app must carry a valid Apple Developer ID signature with the same bundle id. An update that fails either check is thrown away.

## Telemetry

Crash reports through Sentry are off unless you turn them on in Settings. When on, Kimbo sends panic reports only, with paths and other personal details removed first. Kimbo works the same with them off.
