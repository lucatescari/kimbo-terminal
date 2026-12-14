//! Memory per engine for the perf checkpoint (docs/kimbo-vt-perf.md):
//!
//!     cargo run --manifest-path tools/vt-reference/Cargo.toml --release --example memory
//!
//! Three workloads at 80x24 and 200x50, each with 10_000 lines of
//! scrollback: an idle shell (a prompt, no history), full scrollback (8 MiB
//! of the `cat` mix, far more than 10_000 lines) and full scrollback under
//! a pinned status line (8 MiB of `inputs::status_line`: a DECSTBM region
//! over all rows but the last, which is redrawn every eighth line).
//!
//! How each engine is measured:
//! - kimbo-vt: `Terminal::memory_bytes()`, cross-checked against the live
//!   heap bytes the terminal added (a counting global allocator). Also
//!   after `compress_cold`, and the peak heap while a compressed full
//!   scrollback is reflowed to one column less (it should stay near the
//!   compressed size, not the uncompressed one).
//! - Ghostty: its own `MEMORY_USAGE` query (`resident_bytes`: physical
//!   memory of its pages, both screens). Its pages do not come from Rust's
//!   allocator. Also after a full compression pass.
//! - alacritty_terminal: live heap bytes the terminal added (counting
//!   global allocator); it has no memory query.
//!
//! Bytes per cell divides by the rows the engine kept (scrollback plus
//! screen) times the columns.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering};

use kimbo_vt::{Config, Terminal};
use vt_reference::{AlacrittyTerminal, GhosttyTerminal};

#[path = "../../../crates/kimbo-vt/benches/inputs.rs"]
mod inputs;

struct Counting;

static LIVE: AtomicIsize = AtomicIsize::new(0);
static PEAK: AtomicIsize = AtomicIsize::new(0);

fn grow(bytes: isize) {
    let now = LIVE.fetch_add(bytes, Ordering::Relaxed) + bytes;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        grow(layout.size() as isize);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Ordering::Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        grow(layout.size() as isize);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        grow(new_size as isize - layout.size() as isize);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

fn live() -> isize {
    LIVE.load(Ordering::Relaxed)
}

const SCROLLBACK: usize = 10_000;
const PROMPT: &[u8] = b"\x1b[1;32muser@host\x1b[0m \x1b[34m~/code\x1b[0m % ";

fn mib(b: f64) -> String {
    format!("{:.2} MiB", b / (1024.0 * 1024.0))
}

fn row(engine: &str, cols: u16, rows: u16, load: &str, bytes: f64, kept: usize, note: &str) {
    let per_cell = bytes / (kept as f64 * f64::from(cols));
    println!(
        "| {engine} | {cols}x{rows} | {load} | {} | {kept} | {per_cell:.1} | {note} |",
        mib(bytes)
    );
}

fn main() {
    let mut full_input = Vec::new();
    let block = inputs::cat_block();
    while full_input.len() < 8 << 20 {
        full_input.extend_from_slice(&block);
    }

    println!("| engine | size | load | memory | rows kept | bytes/cell | measured by |");
    println!("|---|---|---|---|---|---|---|");
    for (cols, rows) in [(80u16, 24u16), (200, 50)] {
        let status_input = inputs::status_line(8 << 20, rows);
        for (load, input) in [
            ("idle", PROMPT),
            ("full", full_input.as_slice()),
            ("status line", status_input.as_slice()),
        ] {
            // kimbo-vt
            let before = live();
            let mut k = Terminal::new(
                cols,
                rows,
                Config {
                    scrollback_lines: SCROLLBACK,
                    ..Config::default()
                },
            );
            for c in input.chunks(inputs::CHUNK) {
                k.feed(c);
            }
            let heap = live() - before;
            let kept = k.dump().scrollback.len() + usize::from(rows);
            row(
                "kimbo-vt",
                cols,
                rows,
                load,
                k.memory_bytes() as f64,
                kept,
                &format!("memory_bytes (heap delta {})", mib(heap as f64)),
            );
            k.compress_cold();
            let heap = live() - before;
            row(
                "kimbo-vt",
                cols,
                rows,
                &format!("{load}, compressed"),
                k.memory_bytes() as f64,
                kept,
                &format!(
                    "memory_bytes after compress_cold (heap delta {})",
                    mib(heap as f64)
                ),
            );
            if load == "full" {
                let start = live();
                PEAK.store(start, Ordering::Relaxed);
                k.resize(cols - 1, rows);
                let peak = PEAK.load(Ordering::Relaxed) - before;
                println!(
                    "|  | reflow to {}x{rows} of the compressed tab | peak heap {} | | | after {} |",
                    cols - 1,
                    mib(peak as f64),
                    mib(k.memory_bytes() as f64),
                );
            }
            drop(k);

            // Ghostty
            let mut g = GhosttyTerminal::new(cols, rows, SCROLLBACK);
            for c in input.chunks(inputs::CHUNK) {
                g.feed(c);
            }
            let kept = g.scrollback_rows() + usize::from(rows);
            row(
                "ghostty",
                cols,
                rows,
                load,
                g.resident_bytes() as f64,
                kept,
                "resident_bytes",
            );
            if load != "idle" && g.compress_all() {
                row(
                    "ghostty",
                    cols,
                    rows,
                    &format!("{load}, compressed"),
                    g.resident_bytes() as f64,
                    kept,
                    "resident_bytes after compress(Full)",
                );
            }
            drop(g);

            // alacritty_terminal
            let before = live();
            let mut a = AlacrittyTerminal::new(cols, rows, SCROLLBACK);
            for c in input.chunks(inputs::CHUNK) {
                a.feed(c);
            }
            let heap = live() - before;
            let kept = a.scrollback_rows() + usize::from(rows);
            row(
                "alacritty",
                cols,
                rows,
                load,
                heap as f64,
                kept,
                "heap delta",
            );
            drop(a);
        }
    }
}
