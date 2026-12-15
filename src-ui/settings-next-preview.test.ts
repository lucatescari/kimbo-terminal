// @vitest-environment jsdom
//
// The Kimbo Next preview row inside Settings > About. It exists only on the
// unstable channel and appears or disappears the moment the channel buttons
// are clicked. Mock setup follows settings-modal.test.ts, plus a fake
// next_preview backend that keeps one shared download.

import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";

const fake = vi.hoisted(() => ({
  channel: "stable" as "stable" | "unstable",
  subscribers: [] as Array<{ onmessage: ((e: unknown) => void) | null }>,
  starts: 0,
  running: false,
  last: null as null | { downloaded: number; total: number | null },
}));

const invokeMock = vi.hoisted(() =>
  vi.fn(async (cmd: string, args?: Record<string, unknown>): Promise<unknown> => {
    if (cmd === "get_config") {
      const c = JSON.parse(JSON.stringify(DEFAULT_CONFIG_REF.value));
      c.updates.channel = fake.channel;
      return c;
    }
    if (cmd === "list_unified_themes") return [];
    if (cmd === "next_preview_check") {
      return {
        available: true,
        version: "0.1.4",
        size: 43125760,
        installed_version: null,
        update_available: false,
        state: fake.running
          ? { kind: "downloading", downloaded: fake.last?.downloaded ?? 0, total: fake.last?.total ?? null }
          : { kind: "idle" },
      };
    }
    if (cmd === "next_preview_download") {
      const ch = args!.onEvent as { onmessage: ((e: unknown) => void) | null };
      fake.subscribers.push(ch);
      if (!fake.running) {
        fake.running = true;
        fake.starts += 1;
      } else if (fake.last) {
        // Like NextPreviewState::subscribe: replay the latest event while running.
        ch.onmessage?.({ event: "progress", data: fake.last });
      }
      return undefined;
    }
    if (cmd === "next_preview_attach") {
      // Like NextPreviewState::attach_if_running: follow, never start.
      const ch = args!.onEvent as { onmessage: ((e: unknown) => void) | null };
      if (!fake.running) return { attached: false, state: { kind: "idle" } };
      fake.subscribers.push(ch);
      if (fake.last) ch.onmessage?.({ event: "progress", data: fake.last });
      return {
        attached: true,
        state: { kind: "downloading", downloaded: fake.last?.downloaded ?? 0, total: fake.last?.total ?? null },
      };
    }
    return undefined;
  }),
);
const DEFAULT_CONFIG_REF = vi.hoisted(() => ({ value: null as unknown }));

vi.mock("@tauri-apps/api/core", () => {
  class Channel<T> {
    onmessage: ((e: T) => void) | null = null;
  }
  return {
    Channel,
    invoke: (...args: unknown[]) => invokeMock(...(args as [string, Record<string, unknown>])),
  };
});
vi.mock("@tauri-apps/api/event", () => ({
  listen: () => Promise.resolve(() => {}),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("./theme", () => ({
  applyTerminalOptions: vi.fn(),
  loadTheme: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("./tabs", () => ({ fitAllPanes: vi.fn() }));
vi.mock("./kimbo-bus", () => ({ kimboBus: { emit: vi.fn() } }));
vi.mock("./kimbo", () => ({
  setKimboInConsoleView: vi.fn(),
  setKimboEnabled: vi.fn(),
  setKimboCorner: vi.fn(),
  setKimboShellIntegration: vi.fn(),
}));
vi.mock("./welcome-popup", () => ({ showWelcome: vi.fn() }));
vi.mock("./updates", () => ({
  getCachedUpdate: () => null,
  formatBuildLabel: () => "1.2.8",
  forceCheckUpdate: vi.fn().mockResolvedValue(null),
  hasPendingUpdate: () => false,
  installUpdate: vi.fn(),
  reinstallStable: vi.fn(),
}));
vi.mock("./platform", () => ({ isMacOS: () => true }));
vi.mock("./ui-prefs", () => ({
  getPrefs: () => ({
    density: "comfortable",
    tabStyle: "underline",
    confirmQuit: true,
    startup: "last",
    backgroundOpacity: 100,
    themePickerMode: "all",
  }),
  setPref: vi.fn(),
  applyRoot: vi.fn(),
  clearPrefs: vi.fn(),
}));

import { openSettingsToCategory, hideSettings } from "./settings";

// Window "focus" listeners that are still registered. The row's controller
// adds one; a view Settings no longer shows must have removed it.
const focusListeners = new Set<unknown>();
const realAdd = window.addEventListener.bind(window);
const realRemove = window.removeEventListener.bind(window);
window.addEventListener = ((type: string, fn: EventListenerOrEventListenerObject, opts?: unknown) => {
  if (type === "focus") focusListeners.add(fn);
  realAdd(type, fn, opts as AddEventListenerOptions);
}) as typeof window.addEventListener;
window.removeEventListener = ((type: string, fn: EventListenerOrEventListenerObject, opts?: unknown) => {
  if (type === "focus") focusListeners.delete(fn);
  realRemove(type, fn, opts as EventListenerOptions);
}) as typeof window.removeEventListener;

DEFAULT_CONFIG_REF.value = {
  general: { default_shell: "/bin/zsh", default_layout: "single" },
  font: { family: "JetBrains Mono", size: 14, line_height: 1.2, ligatures: true },
  theme: { name: "kimbo-dark" },
  scrollback: { lines: 10000 },
  cursor: { style: "block", blink: true },
  keybindings: { bindings: {} },
  telemetry: { enabled: false },
  workspace: { auto_detect: true, scan_dirs: [] },
  kimbo: { enabled: true, corner: "bottom_right", shell_integration: false },
  updates: { auto_check: true, channel: "stable" },
  welcome: { show_on_startup: false },
  toast: { position: "bottom" },
};

const flush = async (): Promise<void> => {
  for (let i = 0; i < 20; i++) await Promise.resolve();
};

function emit(ev: { event: string; data?: unknown }): void {
  if (ev.event === "progress") fake.last = ev.data as typeof fake.last;
  for (const s of fake.subscribers) s.onmessage?.(ev);
}

const hasRow = (): boolean => (document.body.textContent ?? "").includes("Kimbo Next preview");
const status = (): string | null =>
  document.querySelector(".next-preview-status")?.textContent ?? null;
function clickButton(label: string): void {
  const b = Array.from(document.querySelectorAll<HTMLButtonElement>("button")).find(
    (x) => x.textContent === label,
  );
  if (!b) throw new Error(`no button "${label}"`);
  b.click();
}

async function openAbout(): Promise<void> {
  await openSettingsToCategory("about");
  await flush();
}

beforeEach(() => {
  document.body.innerHTML = "";
  const host = document.createElement("div");
  host.id = "modal-root";
  document.body.appendChild(host);
  fake.channel = "stable";
  fake.subscribers.length = 0;
  fake.starts = 0;
  fake.running = false;
  fake.last = null;
});

afterEach(() => {
  hideSettings();
});

describe("Settings > About: Kimbo Next preview row", () => {
  it("has no Kimbo Next row on the stable channel", async () => {
    await openAbout();
    expect(document.body.textContent).toContain("Update channel");
    expect(hasRow()).toBe(false);
    expect(invokeMock.mock.calls.some(([c]) => c === "next_preview_check")).toBe(false);
  });

  it("shows the row when Unstable is clicked and hides it on Stable", async () => {
    await openAbout();
    clickButton("Unstable");
    await flush();
    expect(hasRow()).toBe(true);
    expect(document.body.textContent).toContain(
      "Try the new Kimbo, rebuilt in Rust. It installs as a separate app and leaves this one as it is.",
    );
    expect(status()).toBe("Version 0.1.4, 41 MB.");
    clickButton("Stable");
    await flush();
    expect(hasRow()).toBe(false);
    expect(status()).toBeNull();
  });

  it("shows the row on open when the channel is unstable", async () => {
    fake.channel = "unstable";
    await openAbout();
    expect(hasRow()).toBe(true);
    expect(status()).toBe("Version 0.1.4, 41 MB.");
  });

  it("channel_toggle_mid_download_reattaches", async () => {
    fake.channel = "unstable";
    await openAbout();
    clickButton("Download Kimbo Next");
    await flush();
    emit({ event: "progress", data: { downloaded: 15_938_355, total: 42_991_616 } });
    expect(status()).toBe("Downloading 37%, 15.2 MB of 41.0 MB");
    clickButton("Stable");
    await flush();
    expect(hasRow()).toBe(false);
    clickButton("Unstable");
    await flush();
    expect(status()).toBe("Downloading 37%, 15.2 MB of 41.0 MB");
    expect(fake.starts).toBe(1);
    // The new view follows the same download.
    emit({ event: "progress", data: { downloaded: 21_495_808, total: 42_991_616 } });
    expect(status()).toBe("Downloading 50%, 20.5 MB of 41.0 MB");
  });

  it("stops the row's focus listener when Settings closes", async () => {
    fake.channel = "unstable";
    const before = focusListeners.size;
    await openAbout();
    expect(focusListeners.size).toBe(before + 1);
    hideSettings();
    expect(focusListeners.size).toBe(before);
  });

  it("keeps one live row when About re-renders, and none on another page", async () => {
    fake.channel = "unstable";
    const before = focusListeners.size;
    await openAbout();
    expect(focusListeners.size).toBe(before + 1);
    // "Check for updates" rebuilds the whole panel through render().
    clickButton("Check for updates");
    await flush();
    expect(status()).toBe("Version 0.1.4, 41 MB.");
    expect(focusListeners.size).toBe(before + 1);
    // Re-opening on About also re-renders it.
    await openSettingsToCategory("about");
    await flush();
    expect(focusListeners.size).toBe(before + 1);
    const nav = document.querySelector<HTMLButtonElement>('.nav[data-nav-id="appearance"]')!;
    nav.click();
    await flush();
    expect(focusListeners.size).toBe(before);
  });
});
