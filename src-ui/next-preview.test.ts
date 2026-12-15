// @vitest-environment jsdom
//
// The Kimbo Next preview row: the pure renderer (copy, buttons, progress bar)
// and the controller that drives the Rust next_preview commands. The backend
// is a fake that keeps ONE shared download, like NextPreviewState does: every
// view that calls next_preview_download while one runs only subscribes.

import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";

type Ev = { event: string; data?: unknown };

const fake = vi.hoisted(() => ({
  subscribers: [] as Array<{ onmessage: ((e: unknown) => void) | null }>,
  starts: 0,
  running: false,
  checks: [] as Array<unknown>,
  nextCheck: null as null | (() => unknown),
  downloadError: null as null | string,
  calls: [] as string[],
}));

vi.mock("@tauri-apps/api/core", () => {
  class Channel<T> {
    onmessage: ((e: T) => void) | null = null;
  }
  return {
    Channel,
    invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
      fake.calls.push(cmd);
      if (cmd === "next_preview_check") {
        if (!fake.nextCheck) throw new Error("no check configured");
        return fake.nextCheck();
      }
      if (cmd === "next_preview_download") {
        if (fake.downloadError) throw fake.downloadError;
        fake.subscribers.push(args!.onEvent as { onmessage: ((e: unknown) => void) | null });
        if (!fake.running) {
          fake.running = true;
          fake.starts += 1;
        }
        return undefined;
      }
      return undefined;
    }),
  };
});

import {
  renderNextPreviewRow,
  mountNextPreview,
  formatMB,
  stateFromInfo,
  type RowState,
  type RowActions,
} from "./next-preview";

const flush = async (): Promise<void> => {
  for (let i = 0; i < 10; i++) await Promise.resolve();
};

function emit(ev: Ev): void {
  const terminal = ["opened", "failed", "cancelled"].includes(ev.event);
  if (terminal) fake.running = false;
  for (const s of fake.subscribers) s.onmessage?.(ev);
  if (terminal) fake.subscribers.length = 0;
}

const info = (over: Record<string, unknown> = {}) => ({
  available: true,
  version: "0.1.4",
  size: 43125760,
  installed_version: null,
  update_available: false,
  state: { kind: "idle" },
  ...over,
});

const noop: RowActions = {
  download() {},
  cancel() {},
  retry() {},
  openInstalled() {},
  reveal() {},
};

const text = (el: Element): string => el.querySelector(".next-preview-status")!.textContent!;
const buttons = (el: Element) =>
  Array.from(el.querySelectorAll<HTMLButtonElement>("button")).map((b) => ({
    label: b.textContent,
    primary: b.classList.contains("primary"),
    ghost: b.classList.contains("ghost"),
    disabled: b.disabled,
  }));
const btn = (el: Element, label: string): HTMLButtonElement => {
  const b = Array.from(el.querySelectorAll<HTMLButtonElement>("button")).find(
    (x) => x.textContent === label,
  );
  if (!b) throw new Error(`no button "${label}" in: ${el.textContent}`);
  return b;
};

beforeEach(() => {
  document.body.innerHTML = "";
  fake.subscribers.length = 0;
  fake.starts = 0;
  fake.running = false;
  fake.nextCheck = null;
  fake.downloadError = null;
  fake.calls.length = 0;
});

afterEach(() => {
  document.body.innerHTML = "";
});

describe("renderNextPreviewRow", () => {
  const cases: Array<[string, RowState, string, ReturnType<typeof buttons>]> = [
    ["checking", { kind: "checking" }, "Checking for a preview…",
      [{ label: "Download Kimbo Next", primary: true, ghost: false, disabled: true }]],
    ["none", { kind: "none" }, "No preview is available right now.", []],
    ["offline", { kind: "offline" }, "Couldn't check for the preview (offline?)",
      [{ label: "Try again", primary: false, ghost: false, disabled: false }]],
    ["ready", { kind: "ready", version: "0.1.4", size: 43125760 }, "Version 0.1.4, 41 MB.",
      [{ label: "Download Kimbo Next", primary: true, ghost: false, disabled: false }]],
    ["downloading", { kind: "downloading", downloaded: 15_938_355, total: 42_991_616 },
      "Downloading 37%, 15.2 MB of 41.0 MB",
      [{ label: "Cancel", primary: false, ghost: false, disabled: false }]],
    ["verifying", { kind: "verifying" }, "Checking the download…", []],
    ["opened", { kind: "opened" }, "The installer is open. Drag Kimbo Next to Applications.",
      [{ label: "Show in Finder", primary: false, ghost: true, disabled: false }]],
    ["installed", { kind: "installed", version: "0.1.4" }, "Kimbo Next 0.1.4 is installed.",
      [{ label: "Open Kimbo Next", primary: true, ghost: false, disabled: false }]],
    ["update", { kind: "update", version: "0.1.5", installed: "0.1.4" },
      "Kimbo Next 0.1.5 is available. You have 0.1.4.",
      [
        { label: "Download update", primary: true, ghost: false, disabled: false },
        { label: "Open Kimbo Next", primary: false, ghost: true, disabled: false },
      ]],
    ["failed network", { kind: "failed", reason: "network", detail: "reset" },
      "The download stopped. Check your connection and try again.",
      [{ label: "Try again", primary: false, ghost: false, disabled: false }]],
    ["failed verify", { kind: "failed", reason: "verify", detail: "sha256 mismatch" },
      "The download didn't pass its safety check, so Kimbo deleted it. Try again later.",
      [{ label: "Try again", primary: false, ghost: false, disabled: false }]],
    ["failed disk", { kind: "failed", reason: "disk", detail: "No space left on device" },
      "Couldn't save the download: No space left on device.",
      [{ label: "Try again", primary: false, ghost: false, disabled: false }]],
  ];

  it.each(cases)("renders each state's copy and buttons: %s", (_name, state, copy, btns) => {
    const el = renderNextPreviewRow(state, noop);
    expect(text(el)).toBe(copy);
    expect(buttons(el)).toEqual(btns);
    for (const b of el.querySelectorAll("button")) expect(b.classList.contains("btn")).toBe(true);
  });

  it("shows 'Downloading 37%, 15.2 MB of 41.0 MB'", () => {
    const el = renderNextPreviewRow(
      { kind: "downloading", downloaded: 15_938_355, total: 42_991_616 }, noop);
    expect(text(el)).toBe("Downloading 37%, 15.2 MB of 41.0 MB");
    const bar = el.querySelector<HTMLElement>("div.next-preview-bar")!;
    expect(bar.getAttribute("role")).toBe("progressbar");
    expect(bar.getAttribute("aria-valuenow")).toBe("37");
    expect(bar.classList.contains("indeterminate")).toBe(false);
    expect(bar.querySelector<HTMLElement>("div.next-preview-fill")!.style.width).toBe("37%");
  });

  it("shows 'Version 0.1.4, 41 MB.' for size 43125760", () => {
    expect(formatMB(43125760, 0)).toBe("41 MB");
    const el = renderNextPreviewRow({ kind: "ready", version: "0.1.4", size: 43125760 }, noop);
    expect(text(el)).toBe("Version 0.1.4, 41 MB.");
  });

  it("shows an indeterminate bar without a total", () => {
    const el = renderNextPreviewRow({ kind: "downloading", downloaded: 15_938_355, total: null }, noop);
    expect(text(el)).toBe("Downloading, 15.2 MB");
    expect(el.querySelector(".next-preview-bar")!.classList.contains("indeterminate")).toBe(true);
  });

  it("shows a full bar while verifying", () => {
    const el = renderNextPreviewRow({ kind: "verifying" }, noop);
    expect(el.querySelector<HTMLElement>(".next-preview-fill")!.style.width).toBe("100%");
  });

  it("puts manifest text in as text, not HTML", () => {
    const el = renderNextPreviewRow({ kind: "ready", version: "<img src=x>", size: null }, noop);
    expect(el.textContent).toContain("<img src=x>");
    expect(el.querySelector("img")).toBeNull();
    const failed = renderNextPreviewRow({ kind: "failed", reason: "disk", detail: "<b>x</b>" }, noop);
    expect(failed.querySelector("b")).toBeNull();
    expect(text(failed)).toBe("Couldn't save the download: <b>x</b>.");
  });

  it("shows the safety-check copy for an unsigned Kimbo build, not a blank", () => {
    const el = renderNextPreviewRow(
      { kind: "failed", reason: "verify", detail: "this Kimbo build is not signed" }, noop);
    expect(text(el)).toBe(
      "The download didn't pass its safety check, so Kimbo deleted it. Try again later.");
    expect(btn(el, "Try again")).toBeTruthy();
  });
});

describe("stateFromInfo", () => {
  it("maps the backend info to a row state", () => {
    expect(stateFromInfo(info({ available: false, version: null, size: null }) as never))
      .toEqual({ kind: "none" });
    expect(stateFromInfo(info() as never)).toEqual({ kind: "ready", version: "0.1.4", size: 43125760 });
    expect(stateFromInfo(info({ installed_version: "0.1.4" }) as never))
      .toEqual({ kind: "installed", version: "0.1.4" });
    expect(stateFromInfo(info({ version: "0.1.5", installed_version: "0.1.4", update_available: true }) as never))
      .toEqual({ kind: "update", version: "0.1.5", installed: "0.1.4" });
    expect(stateFromInfo(info({ state: { kind: "downloading", downloaded: 1, total: null } }) as never))
      .toEqual({ kind: "downloading", downloaded: 1, total: 43125760 });
    expect(stateFromInfo(info({ state: { kind: "verifying" } }) as never)).toEqual({ kind: "verifying" });
    expect(stateFromInfo(info({ state: { kind: "opened", path: "/x.dmg" } }) as never))
      .toEqual({ kind: "opened" });
    expect(stateFromInfo(info({ state: { kind: "opened", path: "/x.dmg" }, installed_version: "0.1.4" }) as never))
      .toEqual({ kind: "installed", version: "0.1.4" });
    // The failure kind comes in as `reason` (`kind` is the serde tag).
    expect(stateFromInfo(info({ state: { kind: "failed", reason: "disk", detail: "full" } }) as never))
      .toEqual({ kind: "failed", reason: "disk", detail: "full" });
  });
});

describe("mountNextPreview", () => {
  function mount(): HTMLElement {
    const c = document.createElement("div");
    document.body.appendChild(c);
    mountNextPreview(c);
    return c;
  }

  it("shows Checking, then the ready state", async () => {
    let resolve!: (v: unknown) => void;
    fake.nextCheck = () => new Promise((r) => (resolve = r));
    const c = mount();
    expect(text(c)).toBe("Checking for a preview…");
    resolve(info());
    await flush();
    expect(text(c)).toBe("Version 0.1.4, 41 MB.");
  });

  it("Download shows progress, then the opened state", async () => {
    fake.nextCheck = () => info();
    const c = mount();
    await flush();
    btn(c, "Download Kimbo Next").click();
    await flush();
    expect(fake.starts).toBe(1);
    emit({ event: "progress", data: { downloaded: 15_938_355, total: 42_991_616 } });
    expect(text(c)).toBe("Downloading 37%, 15.2 MB of 41.0 MB");
    emit({ event: "verifying" });
    expect(text(c)).toBe("Checking the download…");
    emit({ event: "opened", data: { path: "/tmp/Kimbo-Next_0.1.4.dmg" } });
    expect(text(c)).toBe("The installer is open. Drag Kimbo Next to Applications.");
    btn(c, "Show in Finder").click();
    await flush();
    expect(fake.calls).toContain("next_preview_reveal");
  });

  it("Cancel returns to Ready", async () => {
    fake.nextCheck = () => info();
    const c = mount();
    await flush();
    btn(c, "Download Kimbo Next").click();
    await flush();
    emit({ event: "progress", data: { downloaded: 15_938_355, total: 42_991_616 } });
    btn(c, "Cancel").click();
    await flush();
    expect(fake.calls).toContain("next_preview_cancel");
    emit({ event: "cancelled" });
    expect(text(c)).toBe("Version 0.1.4, 41 MB.");
  });

  it("Open Kimbo Next opens the installed app", async () => {
    fake.nextCheck = () => info({ installed_version: "0.1.4" });
    const c = mount();
    await flush();
    btn(c, "Open Kimbo Next").click();
    await flush();
    expect(fake.calls).toContain("next_preview_open_installed");
  });

  it("offline shows Try again, which checks again", async () => {
    fake.nextCheck = () => { throw new Error("network down"); };
    const c = mount();
    await flush();
    expect(text(c)).toBe("Couldn't check for the preview (offline?)");
    fake.nextCheck = () => info();
    btn(c, "Try again").click();
    await flush();
    expect(text(c)).toBe("Version 0.1.4, 41 MB.");
    expect(fake.calls.filter((x) => x === "next_preview_check")).toHaveLength(2);
  });

  it("Try again after a failure restarts the download", async () => {
    fake.nextCheck = () => info();
    const c = mount();
    await flush();
    btn(c, "Download Kimbo Next").click();
    await flush();
    emit({ event: "failed", data: { kind: "network", detail: "reset" } });
    expect(text(c)).toBe("The download stopped. Check your connection and try again.");
    btn(c, "Try again").click();
    await flush();
    expect(fake.starts).toBe(2);
    expect(text(c)).toMatch(/^Downloading/);
  });

  it("shows an unsigned build's verify failure in plain words", async () => {
    fake.nextCheck = () => info();
    const c = mount();
    await flush();
    btn(c, "Download Kimbo Next").click();
    await flush();
    emit({ event: "verifying" });
    emit({ event: "failed", data: { kind: "verify", detail: "this Kimbo build is not signed" } });
    expect(text(c)).toBe(
      "The download didn't pass its safety check, so Kimbo deleted it. Try again later.");
  });

  it("shows a download command error instead of a blank row", async () => {
    fake.nextCheck = () => info();
    const c = mount();
    await flush();
    fake.downloadError = "error sending request";
    btn(c, "Download Kimbo Next").click();
    await flush();
    expect(text(c)).toBe("The download stopped. Check your connection and try again.");
    expect(btn(c, "Try again")).toBeTruthy();
  });

  it("shows a finished download from the snapshot when the view opens later", async () => {
    fake.nextCheck = () => info({ state: { kind: "failed", reason: "verify", detail: "bad" } });
    const c = mount();
    await flush();
    expect(text(c)).toBe(
      "The download didn't pass its safety check, so Kimbo deleted it. Try again later.");
    expect(fake.calls).not.toContain("next_preview_download");
  });

  it("a second view attached to the same download shows its progress and result", async () => {
    fake.nextCheck = () => info();
    const a = mount();
    await flush();
    btn(a, "Download Kimbo Next").click();
    await flush();
    fake.nextCheck = () => info({ state: { kind: "downloading", downloaded: 0, total: 42_991_616 } });
    const b = mount();
    await flush();
    emit({ event: "progress", data: { downloaded: 15_938_355, total: 42_991_616 } });
    expect(text(b)).toBe("Downloading 37%, 15.2 MB of 41.0 MB");
    emit({ event: "verifying" });
    emit({ event: "opened", data: { path: "/tmp/Kimbo-Next_0.1.4.dmg" } });
    expect(text(b)).toBe("The installer is open. Drag Kimbo Next to Applications.");
    expect(text(a)).toBe("The installer is open. Drag Kimbo Next to Applications.");
    expect(fake.starts).toBe(1);
  });

  it("re-checks on window focus and moves Opened to Installed", async () => {
    fake.nextCheck = () => info();
    const c = mount();
    await flush();
    btn(c, "Download Kimbo Next").click();
    await flush();
    emit({ event: "verifying" });
    emit({ event: "opened", data: { path: "/tmp/Kimbo-Next_0.1.4.dmg" } });
    fake.nextCheck = () =>
      info({ installed_version: "0.1.4", state: { kind: "opened", path: "/tmp/Kimbo-Next_0.1.4.dmg" } });
    window.dispatchEvent(new Event("focus"));
    await flush();
    expect(text(c)).toBe("Kimbo Next 0.1.4 is installed.");
  });

  it("stops listening for focus once the container is gone", async () => {
    fake.nextCheck = () => info();
    const c = mount();
    await flush();
    c.remove();
    window.dispatchEvent(new Event("focus"));
    await flush();
    window.dispatchEvent(new Event("focus"));
    await flush();
    expect(fake.calls.filter((x) => x === "next_preview_check")).toHaveLength(1);
  });

  it("the disposer removes the focus listener", async () => {
    fake.nextCheck = () => info();
    const c = document.createElement("div");
    document.body.appendChild(c);
    const dispose = mountNextPreview(c);
    await flush();
    dispose();
    window.dispatchEvent(new Event("focus"));
    await flush();
    expect(fake.calls.filter((x) => x === "next_preview_check")).toHaveLength(1);
  });
});
