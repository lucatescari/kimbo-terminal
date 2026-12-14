import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";

// Real json-bridge and session-state: the point is that the session write
// started by saveSession is still in flight when quit is triggered.
const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("./pty", () => ({ ptyIsBusy: vi.fn().mockResolvedValue(false) }));
vi.mock("./quit-dialog", () => ({ showQuitDialog: vi.fn(), showCloseWindowDialog: vi.fn() }));
vi.mock("./ui-prefs", () => ({ getPrefs: () => ({ confirmQuit: false }), setPref: vi.fn() }));
vi.mock("./tabs", () => ({
  collectOpenPanes: () => [],
  snapshotOpenTabs: vi.fn().mockResolvedValue({ tabs: [{ cwd: "/proj", name: "proj" }], activeIndex: 0 }),
}));

import { confirmAndQuit, __resetQuittingForTests } from "./quit-confirm";
import { setWindowLabelForTest } from "./session-state";
import { resetBridgeWarningsForTest } from "./json-bridge";

let finishWrite: () => void;
let quitCalls: number;

beforeEach(() => {
  vi.useFakeTimers();
  localStorage.clear();
  quitCalls = 0;
  resetBridgeWarningsForTest();
  setWindowLabelForTest("main");
  __resetQuittingForTests();
  mocks.invoke.mockReset();
  mocks.invoke.mockImplementation((cmd: string) => {
    if (cmd === "bridge_write_session") {
      return new Promise<void>((resolve) => {
        finishWrite = resolve;
      });
    }
    if (cmd === "quit_app") quitCalls++;
    return Promise.resolve();
  });
});

afterEach(() => {
  vi.useRealTimers();
});

describe("quit waits for the pending session write", () => {
  it("does not invoke quit_app until the session write has resolved", async () => {
    const quit = confirmAndQuit();
    await vi.advanceTimersByTimeAsync(50);
    expect(mocks.invoke).toHaveBeenCalledWith("bridge_write_session", expect.anything());
    expect(quitCalls).toBe(0);
    finishWrite();
    await vi.advanceTimersByTimeAsync(0);
    await quit;
    expect(quitCalls).toBe(1);
  });

  it("quits after the 300 ms cap if the write never resolves", async () => {
    const quit = confirmAndQuit();
    await vi.advanceTimersByTimeAsync(250);
    expect(quitCalls).toBe(0);
    await vi.advanceTimersByTimeAsync(100);
    await quit;
    expect(quitCalls).toBe(1);
  });
});
