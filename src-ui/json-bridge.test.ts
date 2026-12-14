import { describe, it, expect, beforeEach, vi } from "vitest";

const invokeMock = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...a: unknown[]) => invokeMock(...a),
}));

import { setPref, resetCache, syncPrefsToBridge } from "./ui-prefs";
import {
  saveSession,
  startSessionAutosave,
  syncSessionToBridge,
  setWindowLabelForTest,
} from "./session-state";
import { resetBridgeWarningsForTest } from "./json-bridge";

const PREFS_KEY = "kimbo-ui-prefs-v1";

beforeEach(() => {
  localStorage.clear();
  resetCache();
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(undefined);
  resetBridgeWarningsForTest();
  setWindowLabelForTest("main");
});

describe("json bridge from the frontend", () => {
  it("saving prefs sends exactly the stored JSON", () => {
    setPref("density", "compact");
    const stored = localStorage.getItem(PREFS_KEY)!;
    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("bridge_write_ui_prefs", { prefs: stored });
    expect(JSON.parse(stored).density).toBe("compact");
  });

  it("saving a session sends the label and exactly the stored snapshot", () => {
    setWindowLabelForTest("win-2");
    saveSession({ tabs: [{ cwd: "/tmp", name: "tmp" }], activeIndex: 0 });
    const stored = localStorage.getItem("kimbo-session-v1:win-2")!;
    expect(invokeMock).toHaveBeenCalledWith("bridge_write_session", {
      label: "win-2",
      snapshot: stored,
    });
  });

  it("autosave sends when changed and nothing when unchanged", async () => {
    vi.useFakeTimers();
    try {
      const snap = { tabs: [{ cwd: "/a", name: "a" }], activeIndex: 0 };
      const stop = startSessionAutosave(() => snap, 100);
      await vi.advanceTimersByTimeAsync(100);
      expect(invokeMock).toHaveBeenCalledTimes(1);
      const stored = localStorage.getItem("kimbo-session-v1:main")!;
      expect(invokeMock).toHaveBeenLastCalledWith("bridge_write_session", {
        label: "main",
        snapshot: stored,
      });
      await vi.advanceTimersByTimeAsync(300);
      expect(invokeMock).toHaveBeenCalledTimes(1);
      stop();
    } finally {
      vi.useRealTimers();
    }
  });

  it("a rejecting invoke logs once across 3 failures and localStorage keeps the value", async () => {
    invokeMock.mockRejectedValue(new Error("read-only dir"));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    setPref("density", "roomy");
    setPref("density", "compact");
    setPref("tabStyle", "pill");
    await Promise.resolve();
    await Promise.resolve();
    expect(invokeMock).toHaveBeenCalledTimes(3);
    expect(warn).toHaveBeenCalledTimes(1);
    const stored = JSON.parse(localStorage.getItem(PREFS_KEY)!);
    expect(stored.density).toBe("compact");
    expect(stored.tabStyle).toBe("pill");
    warn.mockRestore();
  });

  it("startup sends both once", () => {
    setPref("density", "roomy");
    saveSession({ tabs: [{ cwd: "/x", name: "x" }], activeIndex: 0 });
    invokeMock.mockClear();
    syncPrefsToBridge();
    syncSessionToBridge();
    expect(invokeMock).toHaveBeenCalledTimes(2);
    expect(invokeMock).toHaveBeenCalledWith("bridge_write_ui_prefs", {
      prefs: localStorage.getItem(PREFS_KEY),
    });
    expect(invokeMock).toHaveBeenCalledWith("bridge_write_session", {
      label: "main",
      snapshot: localStorage.getItem("kimbo-session-v1:main"),
    });
  });

  it("startup with nothing stored still sends the default prefs", () => {
    syncPrefsToBridge();
    expect(invokeMock).toHaveBeenCalledTimes(1);
    const [cmd, args] = invokeMock.mock.calls[0];
    expect(cmd).toBe("bridge_write_ui_prefs");
    expect(JSON.parse((args as { prefs: string }).prefs).density).toBe("comfortable");
  });
});
