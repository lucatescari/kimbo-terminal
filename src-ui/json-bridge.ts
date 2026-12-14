// Fire-and-forget copies of the UI prefs and the per-window session, sent to
// the Rust side so it can write `ui-prefs.json` and `session.json` for a
// future Kimbo. localStorage stays the source the app reads; a failure here
// must never affect saving or surface repeatedly, so errors are logged once
// per kind and never thrown.

import { invoke } from "@tauri-apps/api/core";

type Kind = "ui-prefs" | "session";
const warned = new Set<Kind>();

function send(kind: Kind, cmd: string, args: Record<string, unknown>): void {
  try {
    invoke(cmd, args).catch((e: unknown) => warnOnce(kind, e));
  } catch (e) {
    warnOnce(kind, e);
  }
}

function warnOnce(kind: Kind, e: unknown): void {
  if (warned.has(kind)) return;
  warned.add(kind);
  console.warn(`[kimbo.bridge] could not write ${kind} JSON:`, e);
}

/** `prefsJson` is the exact string stored under `kimbo-ui-prefs-v1`. */
export function bridgeWriteUiPrefs(prefsJson: string): void {
  send("ui-prefs", "bridge_write_ui_prefs", { prefs: prefsJson });
}

/** `snapshotJson` is the exact string stored for this window's session. */
export function bridgeWriteSession(label: string, snapshotJson: string): void {
  send("session", "bridge_write_session", { label, snapshot: snapshotJson });
}

/** For tests. */
export function resetBridgeWarningsForTest(): void {
  warned.clear();
}
