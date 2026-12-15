import { describe, it, expect, afterEach } from "vitest";
import "./style.css";

// The Kimbo Next progress bar in real Chromium with the real stylesheet. No
// mocks: the renderer is pure DOM. jsdom cannot lay anything out, so this is
// the only place that proves the fill covers 37% of the track and that the
// Settings panel does not clip or cover it.

import { renderNextPreviewRow, type RowActions } from "./next-preview";

const noop: RowActions = {
  download() {},
  cancel() {},
  retry() {},
  openInstalled() {},
  reveal() {},
};

const q = <T extends HTMLElement = HTMLElement>(sel: string): T => {
  const el = document.querySelector<T>(sel);
  if (!el) throw new Error(`missing ${sel}`);
  return el;
};

const nextFrame = (): Promise<void> => new Promise((r) => requestAnimationFrame(() => r()));

/** The DOM settings.ts render() builds, on document.body like the real modal. */
function buildSettings(): HTMLElement {
  const overlay = document.createElement("div");
  overlay.className = "modal-overlay";
  const panel = document.createElement("div");
  panel.className = "settings";
  const side = document.createElement("div");
  side.className = "side";
  side.textContent = "Settings";
  const main = document.createElement("div");
  main.className = "main";
  const section = document.createElement("div");
  section.className = "section";
  const block = document.createElement("div");
  block.className = "next-preview";
  block.appendChild(
    renderNextPreviewRow({ kind: "downloading", downloaded: 15_938_355, total: 42_991_616 }, noop),
  );
  section.appendChild(block);
  main.appendChild(section);
  panel.appendChild(side);
  panel.appendChild(main);
  overlay.appendChild(panel);
  document.body.appendChild(overlay);
  return overlay;
}

afterEach(() => {
  document.body.innerHTML = "";
});

describe("Kimbo Next progress bar (real layout)", () => {
  it("fills 37% of the track and is not clipped by the settings panel", async () => {
    buildSettings();
    // Let the panel's rise-in animation and the fill transition settle.
    for (const a of document.getAnimations()) a.finish();
    await nextFrame();
    await nextFrame();

    const bar = q(".next-preview-bar").getBoundingClientRect();
    const fill = q(".next-preview-fill").getBoundingClientRect();
    expect(bar.width).toBeGreaterThan(100);
    expect(bar.height).toBeCloseTo(6, 0);
    expect(fill.width / bar.width).toBeCloseTo(0.37, 2);
    expect(fill.left).toBeCloseTo(bar.left, 0);

    const panel = q(".settings").getBoundingClientRect();
    expect(fill.left).toBeGreaterThanOrEqual(panel.left);
    expect(fill.right).toBeLessThanOrEqual(panel.right);
    expect(fill.top).toBeGreaterThanOrEqual(panel.top);
    expect(fill.bottom).toBeLessThanOrEqual(panel.bottom);

    const hit = document.elementFromPoint(fill.left + fill.width / 2, fill.top + fill.height / 2);
    expect(hit).toBe(q(".next-preview-fill"));

    expect(q(".next-preview-status").textContent).toBe("Downloading 37%, 15.2 MB of 41.0 MB");
  });
});
