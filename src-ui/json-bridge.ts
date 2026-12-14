// Fire-and-forget copies of the UI prefs and the per-window session, sent to
// the Rust side so it can write `ui-prefs.json` and `session.json` for a
// future Kimbo. localStorage stays the source the app reads; a failure here
// must never affect saving or surface repeatedly, so errors are logged once
// per kind and never thrown.

import { invoke } from "@tauri-apps/api/core";

type Kind = "ui-prefs" | "session";
const warned = new Set<Kind>();

/** Writes still waiting on the Rust side, so a quit can wait for them. */
const pending = new Set<Promise<void>>();

function send(kind: Kind, cmd: string, args: Record<string, unknown>): void {
  try {
    const p: Promise<void> = Promise.resolve(invoke(cmd, args))
      .then(() => undefined)
      .catch(() => warnOnce(kind))
      .finally(() => {
        pending.delete(p);
      });
    pending.add(p);
  } catch {
    warnOnce(kind);
  }
}

// Logs only the kind and a fixed reason. The error text can hold the user's
// home path or session values, and Sentry records console.warn breadcrumbs.
function warnOnce(kind: Kind): void {
  if (warned.has(kind)) return;
  warned.add(kind);
  console.warn(`[kimbo.bridge] could not write ${kind} JSON (write failed)`);
}

/** Waits for in-flight bridge writes, at most `timeoutMs`. Never throws.
 *  Called before quit_app, which exits the process without waiting. */
export async function flushBridge(timeoutMs = 300): Promise<void> {
  if (pending.size === 0) return;
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    await Promise.race([
      Promise.allSettled([...pending]),
      new Promise<void>((resolve) => {
        timer = setTimeout(resolve, timeoutMs);
      }),
    ]);
  } catch {
    /* never block a quit */
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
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
