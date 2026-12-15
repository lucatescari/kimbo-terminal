// The "Kimbo Next preview" row in Settings > About (unstable channel only).
//
// renderNextPreviewRow is pure: it builds the status line, progress bar and
// buttons for one RowState. mountNextPreview is the controller: it asks the
// Rust side (src-tauri/src/commands/next_preview.rs) for the preview and the
// installed copy, follows a running download through a Channel, and re-checks
// when the window regains focus so "Opened" turns into "Installed" after the
// user drags the app across.

import { invoke, Channel } from "@tauri-apps/api/core";

export type FailReason = "network" | "verify" | "disk";

/** Why this Kimbo can't download the preview at all (retrying won't help). */
export type SetupReason = "unsigned" | "caches" | "key";

export type RowState =
  | { kind: "checking" }
  | { kind: "none" }
  | { kind: "offline" }
  | { kind: "ready"; version: string; size: number | null }
  | { kind: "downloading"; downloaded: number; total: number | null }
  | { kind: "verifying" }
  | { kind: "opened" }
  | { kind: "installed"; version: string }
  | { kind: "update"; version: string; installed: string }
  | { kind: "failed"; reason: FailReason; detail: string }
  | { kind: "setup"; reason: SetupReason };

export interface RowActions {
  download(): void;
  cancel(): void;
  retry(): void;
  openInstalled(): void;
  reveal(): void;
}

/** `DownloadState` from Rust. The failure kind is `reason` (`kind` is the tag). */
export type DownloadState =
  | { kind: "idle" }
  | { kind: "downloading"; downloaded: number; total: number | null }
  | { kind: "verifying" }
  | { kind: "opened"; path: string }
  | { kind: "failed"; reason: FailReason; detail: string };

export interface NextPreviewInfo {
  available: boolean;
  version: string | null;
  size: number | null;
  installed_version: string | null;
  update_available: boolean;
  state: DownloadState;
}

/** `NextPreviewAttach` from Rust (`next_preview_attach`). */
export interface NextPreviewAttach {
  attached: boolean;
  state: DownloadState;
}

/** `StartError` from Rust: why `next_preview_download` did not start. */
export type StartError =
  | { kind: "none" }
  | { kind: "network"; detail: string }
  | { kind: "setup"; reason: SetupReason; detail: string };

export type NextPreviewEvent =
  | { event: "progress"; data: { downloaded: number; total: number | null } }
  | { event: "verifying" }
  | { event: "opened"; data: { path: string } }
  | { event: "failed"; data: { kind: FailReason; detail: string } }
  | { event: "cancelled" };

const MB = 1_048_576;

export function formatMB(bytes: number, decimals: 0 | 1): string {
  return `${(bytes / MB).toFixed(decimals)} MB`;
}

function statusText(state: RowState): string {
  switch (state.kind) {
    case "checking":
      return "Checking for a preview…";
    case "none":
      return "No preview is available right now.";
    case "offline":
      return "Couldn't check for the preview (offline?)";
    case "ready":
      return state.size != null
        ? `Version ${state.version}, ${formatMB(state.size, 0)}.`
        : `Version ${state.version}.`;
    case "downloading":
      if (state.total != null && state.total > 0) {
        return `Downloading ${percent(state)}%, ${formatMB(state.downloaded, 1)} of ${formatMB(state.total, 1)}`;
      }
      return `Downloading, ${formatMB(state.downloaded, 1)}`;
    case "verifying":
      return "Checking the download…";
    case "opened":
      return "The installer is open. Drag Kimbo Next to Applications.";
    case "installed":
      return `Kimbo Next ${state.version} is installed.`;
    case "update":
      return `Kimbo Next ${state.version} is available. You have ${state.installed}.`;
    case "failed":
      switch (state.reason) {
        case "network":
          return "The download stopped. Check your connection and try again.";
        case "verify":
          return "The download didn't pass its safety check, so Kimbo deleted it. Try again later.";
        case "disk":
          return `Couldn't save the download: ${state.detail}.`;
      }
    case "setup":
      switch (state.reason) {
        case "unsigned":
          return "This Kimbo build is not signed, so it can't install the preview.";
        case "caches":
          return "Couldn't find the caches folder, so Kimbo can't save the download.";
        case "key":
          return "This Kimbo build is missing its update key, so it can't check the download.";
      }
  }
}

function percent(s: { downloaded: number; total: number | null }): number {
  if (!s.total) return 0;
  return Math.min(100, Math.max(0, Math.floor((s.downloaded / s.total) * 100)));
}

function mkButton(label: string, onClick: () => void, variant?: "primary" | "ghost"): HTMLButtonElement {
  const b = document.createElement("button");
  b.type = "button";
  b.className = "btn";
  if (variant) b.classList.add(variant);
  b.textContent = label;
  b.addEventListener("click", onClick);
  return b;
}

function mkBar(pct: number | null): HTMLElement {
  const bar = document.createElement("div");
  bar.className = "next-preview-bar";
  bar.setAttribute("role", "progressbar");
  bar.setAttribute("aria-valuemin", "0");
  bar.setAttribute("aria-valuemax", "100");
  const fill = document.createElement("div");
  fill.className = "next-preview-fill";
  if (pct == null) {
    bar.classList.add("indeterminate");
  } else {
    bar.setAttribute("aria-valuenow", String(pct));
    fill.style.width = `${pct}%`;
  }
  bar.appendChild(fill);
  return bar;
}

/** One row state as DOM. Every manifest string goes in via textContent. */
export function renderNextPreviewRow(state: RowState, actions: RowActions): HTMLElement {
  const root = document.createElement("div");
  root.className = "next-preview-row";
  root.dataset.state = state.kind;

  const status = document.createElement("div");
  status.className = "next-preview-status";
  status.textContent = statusText(state);
  root.appendChild(status);

  if (state.kind === "downloading") {
    root.appendChild(mkBar(state.total != null && state.total > 0 ? percent(state) : null));
  } else if (state.kind === "verifying") {
    root.appendChild(mkBar(100));
  }

  const btns: HTMLButtonElement[] = [];
  switch (state.kind) {
    case "checking": {
      const b = mkButton("Download Kimbo Next", () => {}, "primary");
      b.disabled = true;
      btns.push(b);
      break;
    }
    case "offline":
    case "failed":
      btns.push(mkButton("Try again", () => actions.retry()));
      break;
    case "ready":
      btns.push(mkButton("Download Kimbo Next", () => actions.download(), "primary"));
      break;
    case "downloading":
      btns.push(mkButton("Cancel", () => actions.cancel()));
      break;
    case "opened":
      btns.push(mkButton("Show in Finder", () => actions.reveal(), "ghost"));
      break;
    case "installed":
      btns.push(mkButton("Open Kimbo Next", () => actions.openInstalled(), "primary"));
      break;
    case "update":
      btns.push(mkButton("Download update", () => actions.download(), "primary"));
      btns.push(mkButton("Open Kimbo Next", () => actions.openInstalled(), "ghost"));
      break;
    case "none":
    case "verifying":
    case "setup":
      break;
  }
  if (btns.length > 0) {
    const row = document.createElement("div");
    row.className = "next-preview-actions";
    for (const b of btns) row.appendChild(b);
    root.appendChild(row);
  }
  return root;
}

/** What the row shows when nothing is running in this view. */
function restingState(info: NextPreviewInfo): RowState {
  const have = info.installed_version;
  if (have) {
    if (info.available && info.update_available && info.version) {
      return { kind: "update", version: info.version, installed: have };
    }
    return { kind: "installed", version: have };
  }
  if (!info.available || !info.version) return { kind: "none" };
  return { kind: "ready", version: info.version, size: info.size };
}

export function stateFromInfo(info: NextPreviewInfo): RowState {
  const s = info.state;
  switch (s.kind) {
    case "downloading":
      // The manifest's size is preferred over Content-Length.
      return { kind: "downloading", downloaded: s.downloaded, total: s.total ?? info.size };
    case "verifying":
      return { kind: "verifying" };
    case "failed":
      return { kind: "failed", reason: s.reason, detail: s.detail };
    case "opened":
      // Once the copy in /Applications is current, the installer is done.
      if (info.installed_version && !info.update_available) {
        return { kind: "installed", version: info.installed_version };
      }
      return { kind: "opened" };
    case "idle":
      return restingState(info);
  }
}

/** The row for a typed `next_preview_download` error. */
function stateFromStartError(e: unknown): RowState {
  const err = e as Partial<StartError> | null;
  if (err && typeof err === "object") {
    if (err.kind === "none") return { kind: "none" };
    if (err.kind === "setup" && "reason" in err && err.reason) {
      return { kind: "setup", reason: err.reason };
    }
    if (err.kind === "network" && "detail" in err) {
      return { kind: "failed", reason: "network", detail: String(err.detail) };
    }
  }
  return { kind: "failed", reason: "network", detail: String(e) };
}

/**
 * Drive the row inside `container`: check, attach to a running download,
 * re-check on window focus while `container.isConnected`. Returns a disposer.
 */
export function mountNextPreview(container: HTMLElement): () => void {
  let state: RowState = { kind: "checking" };
  let info: NextPreviewInfo | null = null;
  let attached = false;
  let disposed = false;
  let checkSeq = 0;

  const actions: RowActions = {
    download: () => void startDownload(),
    cancel: () => {
      invoke("next_preview_cancel").catch((e) => console.warn("next_preview_cancel:", e));
    },
    retry: () => {
      if (state.kind === "failed") void startDownload();
      else void check(true);
    },
    openInstalled: () => {
      invoke("next_preview_open_installed").catch((e) =>
        console.warn("next_preview_open_installed:", e),
      );
    },
    reveal: () => {
      invoke("next_preview_reveal").catch((e) => console.warn("next_preview_reveal:", e));
    },
  };

  const show = (next: RowState): void => {
    if (disposed) return;
    state = next;
    container.replaceChildren(renderNextPreviewRow(state, actions));
  };

  const onEvent = (ev: NextPreviewEvent): void => {
    if (disposed) return;
    switch (ev.event) {
      case "progress":
        show({
          kind: "downloading",
          downloaded: ev.data.downloaded,
          total: ev.data.total ?? info?.size ?? null,
        });
        break;
      case "verifying":
        show({ kind: "verifying" });
        break;
      case "opened":
        attached = false;
        show({ kind: "opened" });
        break;
      case "failed":
        attached = false;
        show({ kind: "failed", reason: ev.data.kind, detail: ev.data.detail });
        break;
      case "cancelled":
        attached = false;
        show(info ? restingState(info) : { kind: "none" });
        break;
    }
  };

  const newChannel = (): Channel<NextPreviewEvent> => {
    const channel = new Channel<NextPreviewEvent>();
    channel.onmessage = onEvent;
    return channel;
  };

  /** Start the shared download (or follow it if one already runs). */
  const startDownload = async (): Promise<void> => {
    if (attached) return;
    attached = true;
    show({ kind: "downloading", downloaded: 0, total: info?.size ?? null });
    try {
      await invoke("next_preview_download", { onEvent: newChannel() });
    } catch (e) {
      // An early error keeps no subscription on the Rust side.
      attached = false;
      show(stateFromStartError(e));
    }
  };

  /** Follow a running download; never starts one. */
  const attachIfRunning = async (): Promise<void> => {
    if (attached) return;
    attached = true;
    let res: NextPreviewAttach;
    try {
      res = await invoke<NextPreviewAttach>("next_preview_attach", { onEvent: newChannel() });
    } catch (e) {
      attached = false;
      console.warn("next_preview_attach:", e);
      return;
    }
    if (res.attached || disposed) return;
    // The download ended between the check and the attach.
    attached = false;
    if (info) show(stateFromInfo({ ...info, state: res.state }));
  };

  const check = async (loud: boolean): Promise<void> => {
    const seq = ++checkSeq;
    if (loud) show({ kind: "checking" });
    let fresh: NextPreviewInfo;
    try {
      fresh = await invoke<NextPreviewInfo>("next_preview_check");
    } catch (e) {
      if (seq !== checkSeq || disposed) return;
      console.warn("next_preview_check:", e);
      // A failed quiet re-check keeps what the row already shows.
      if (loud || state.kind === "checking" || state.kind === "offline") show({ kind: "offline" });
      return;
    }
    if (seq !== checkSeq || disposed) return;
    info = fresh;
    // While this view follows a download, its events drive the row.
    if (attached) return;
    const next = stateFromInfo(fresh);
    show(next);
    if (next.kind === "downloading" || next.kind === "verifying") await attachIfRunning();
  };

  const onFocus = (): void => {
    if (!container.isConnected) {
      dispose();
      return;
    }
    void check(false);
  };

  function dispose(): void {
    if (disposed) return;
    disposed = true;
    window.removeEventListener("focus", onFocus);
  }

  window.addEventListener("focus", onFocus);
  void check(true);
  return dispose;
}
