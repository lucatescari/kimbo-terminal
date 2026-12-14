#!/usr/bin/env bash
# Side-by-side capture of the window chrome: live Kimbo (Tauri) next to kimbo-next.
#
# Output: kimbo-next/docs/chrome-compare.png, the top-left 120 x 60 pt region of
# each window drawn at 2x (240 x 120 px each; a 1x capture is enlarged without smoothing), Tauri on the left, kimbo-next on the right.
# It also prints the measured corner radius of every capture.
#
# Behaviour:
#   * kimbo-next: if a kimbo-next process is already running, its window is captured
#     and left running. Otherwise the script builds it (cargo build), starts
#     target/debug/kimbo-next in the background, captures, and kills that PID itself.
#   * live Kimbo (process name kimbo-app): only looked up if it is already running.
#     The script never starts, quits or sends keystrokes to it. If it is not
#     running, it says so and captures only kimbo-next.
#   * Window ids come from CGWindowListCopyWindowInfo (a Swift snippet). No System
#     Events, no AppleScript, no keystrokes.
#   * screencapture -l needs Screen Recording permission for the terminal. If the
#     capture fails, the script stops and prints the command to run by hand. It does
#     not retry.
#
# Set CHROME_COMPARE_KEEP=<dir> to also keep the full window captures (tauri.png,
# next.png) there, for inspecting the corners.
#
# Usage: kimbo-next/scripts/compare-chrome.sh   (from anywhere)
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
out_png="$here/docs/chrome-compare.png"
work="$(mktemp -d)"
next_pid=""
started_next=0

cleanup() {
  if [ "$started_next" = 1 ] && [ -n "$next_pid" ]; then
    kill "$next_pid" 2>/dev/null || true
  fi
  rm -rf "$work"
}
trap cleanup EXIT

# Helper: window lookup, crop + compose, corner radius. Compiled once per run.
cat >"$work/helper.swift" <<'SWIFT'
import AppKit
import CoreGraphics
import Foundation

func windowId(pid: Int32) -> (Int, Double)? {
    let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
    guard let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] else { return nil }
    var best: (Int, Double, Double)? = nil
    for w in list {
        guard (w[kCGWindowOwnerPID as String] as? Int32) == pid,
              (w[kCGWindowLayer as String] as? Int) == 0,
              let id = w[kCGWindowNumber as String] as? Int,
              let b = w[kCGWindowBounds as String] as? [String: Double],
              let width = b["Width"], let height = b["Height"] else { continue }
        let area = width * height
        if area > 10000, best == nil || area > best!.1 { best = (id, area, width) }
    }
    if let b = best { return (b.0, b.2) }
    return nil
}

func load(_ path: String) -> CGImage? {
    guard let src = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil) else { return nil }
    return CGImageSourceCreateImageAtIndex(src, 0, nil)
}

func rgba(_ img: CGImage) -> (UnsafeMutablePointer<UInt8>, Int, Int)? {
    let w = img.width, h = img.height
    let p = UnsafeMutablePointer<UInt8>.allocate(capacity: w * h * 4)
    p.initialize(repeating: 0, count: w * h * 4)
    guard let ctx = CGContext(data: p, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
                              space: CGColorSpaceCreateDeviceRGB(),
                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
    ctx.draw(img, in: CGRect(x: 0, y: 0, width: w, height: h))
    return (p, w, h)
}

let a = CommandLine.arguments
switch a.count > 1 ? a[1] : "" {
case "windowid":
    if let pid = Int32(a[2]), let (id, width) = windowId(pid: pid) { print(id, Int(width)) } else { exit(1) }
case "radius":
    // radius <png> <window width in pt>. The scale is the capture width over that.
    // diagonal: first fully opaque pixel along the diagonal from the top-left corner.
    // A circular arc of radius R crosses the diagonal at R * (1 - 1/sqrt 2) from each
    // edge, so R = d / (1 - 1/sqrt 2).
    // edge: first fully opaque pixel along the top row and the left column. For a
    // circular arc this equals R; the macOS continuous corner reaches it later.
    guard let img = load(a[2]), let (p, w, h) = rgba(img) else { exit(1) }
    let scale = Double(img.width) / (Double(a[3]) ?? Double(img.width))
    func opaque(_ x: Int, _ y: Int) -> Bool { p[(y * w + x) * 4 + 3] == 255 }
    guard let d = (0..<min(w, h)).first(where: { opaque($0, $0) }),
          let top = (0..<w).first(where: { opaque($0, 0) }),
          let left = (0..<h).first(where: { opaque(0, $0) }) else { print("none"); exit(2) }
    let k = 1 - 1 / 2.0.squareRoot()
    func pt(_ i: Int) -> Double { Double(i) / k / scale }
    print(String(format: "scale=%.0fx diagonal_px=%d circular_equivalent=%.1f pt (range %.1f to %.1f pt for diagonal %d to %d px) top_edge_px=%d left_edge_px=%d",
                 scale, d, pt(d), pt(max(d - 1, 0)), pt(d + 1), max(d - 1, 0), d + 1, top, left))
case "compose":
    // compose out.png scale in1.png [in2.png]: top-left 120 x 60 pt of each, drawn at 2x.
    let cw = 240, ch = 120, gap = 8
    let sc = Int(a[3]) ?? 1
    let paths = Array(a[4...])
    let outW = paths.count * cw + (paths.count - 1) * gap
    guard let ctx = CGContext(data: nil, width: outW, height: ch, bitsPerComponent: 8, bytesPerRow: 0,
                              space: CGColorSpaceCreateDeviceRGB(),
                              bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { exit(1) }
    ctx.setFillColor(CGColor(red: 0.5, green: 0.5, blue: 0.5, alpha: 1))
    ctx.fill(CGRect(x: 0, y: 0, width: outW, height: ch))
    for (i, path) in paths.enumerated() {
        guard let img = load(path) else { exit(1) }
        let crop = img.cropping(to: CGRect(x: 0, y: 0, width: min(120 * sc, img.width), height: min(60 * sc, img.height)))!
        ctx.interpolationQuality = .none
        ctx.draw(crop, in: CGRect(x: i * (cw + gap), y: ch - crop.height * 2 / sc, width: crop.width * 2 / sc, height: crop.height * 2 / sc))
    }
    let rep = NSBitmapImageRep(cgImage: ctx.makeImage()!)
    try rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: a[2]))
default:
    exit(64)
}
SWIFT
swiftc -O "$work/helper.swift" -o "$work/helper" 2>"$work/swiftc.log" || { cat "$work/swiftc.log"; exit 1; }

capture() { # name pid -> $work/name.png (full window, no shadow), or exit with a hint
  local name="$1" pid="$2" id="" info=""
  for _ in $(seq 1 50); do
    info="$("$work/helper" windowid "$pid" 2>/dev/null || true)"
    [ -n "$info" ] && break
    sleep 0.2
  done
  id="${info%% *}"
  echo "${info##* }" >"$work/$name.width"
  if [ -z "$info" ]; then
    echo "No on-screen window found for $name (pid $pid)." >&2
    exit 1
  fi
  if ! screencapture -o -x -l "$id" "$work/$name.png" 2>"$work/sc.log" || [ ! -s "$work/$name.png" ]; then
    echo "screencapture failed for $name. Screen Recording permission for your terminal is probably missing." >&2
    echo "Grant it in System Settings > Privacy & Security > Screen & System Audio Recording, then run:" >&2
    echo "  screencapture -o -x -l $id /tmp/$name.png" >&2
    exit 1
  fi
  echo "Captured $name (window id $id)."
}

inputs=()

# pgrep cannot see the installed Kimbo (a hardened, signed app bundle) on
# recent macOS, so look the process up by executable name through ps.
pid_of() {
  ps -axo pid=,comm= | awk -v n="$1" '{ c = $2; sub(/.*\//, "", c); if (c == n && !f) { print $1; f = 1 } }'
}

# Live Kimbo: only if it is already running. Never started or quit here.
tauri_pid="$(pid_of kimbo-app)"
if [ -n "$tauri_pid" ]; then
  capture tauri "$tauri_pid"
  inputs+=("$work/tauri.png")
else
  echo "Live Kimbo (kimbo-app) is not running. Not starting it. Capturing only kimbo-next."
  echo "To include it, start Kimbo yourself and run this script again."
fi

# kimbo-next: reuse a running one, else build and start our own.
next_existing="$(pid_of kimbo-next)"
if [ -n "$next_existing" ]; then
  next_pid="$next_existing"
else
  (cd "$here" && cargo build --quiet)
  "$here/target/debug/kimbo-next" >/dev/null 2>&1 &
  next_pid=$!
  started_next=1
  sleep 1
fi
capture next "$next_pid"
inputs+=("$work/next.png")

# Scale of the captures (1 on a non-Retina display, 2 on Retina), from the first one.
first="${inputs[0]}"
width_pt="$(cat "${first%.png}.width")"
px="$(sips -g pixelWidth "$first" | awk '/pixelWidth/ {print $2}')"
scale=$((px / width_pt))
echo "Capture scale: ${scale}x (display scale of the window)."
"$work/helper" compose "$out_png" "$scale" "${inputs[@]}"
echo "Wrote $out_png ($([ -n "$tauri_pid" ] && echo 'left: Tauri, right: kimbo-next' || echo 'kimbo-next only'), drawn at 2x, top-left 120 x 60 pt each)."

for n in tauri next; do
  [ -f "$work/$n.png" ] || continue
  printf 'Corner radius %s: ' "$n"
  "$work/helper" radius "$work/$n.png" "$(cat "$work/$n.width")" || echo "not measurable"
done
if [ -n "${CHROME_COMPARE_KEEP:-}" ]; then
  mkdir -p "$CHROME_COMPARE_KEEP"
  cp "$work"/*.png "$CHROME_COMPARE_KEEP"/
fi
echo "Tauri reference radius: 14 px. The range is one pixel either way on the diagonal; do not treat a 1x measurement as decisive."
