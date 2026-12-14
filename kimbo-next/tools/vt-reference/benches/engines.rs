//! kimbo-vt, Ghostty (libghostty-vt vt-1.0.2) and alacritty_terminal on the
//! same inputs (`crates/kimbo-vt/benches/inputs.rs`):
//!
//!     cargo bench --manifest-path tools/vt-reference/Cargo.toml
//!
//! Every engine gets a fresh 80x24 terminal with 10_000 lines of scrollback
//! per iteration (created outside the timed part) and the input in 64 KiB
//! chunks. Ghostty's library is built `ReleaseFast` in the bench profile.

use criterion::{criterion_group, criterion_main, BatchSize, Criterion, Throughput};
use kimbo_vt::{Config, Terminal};
use vt_reference::{AlacrittyTerminal, GhosttyTerminal};

#[path = "../../../crates/kimbo-vt/benches/inputs.rs"]
mod inputs;
use inputs::{CHUNK, COLS, ROWS};

const SCROLLBACK: usize = 10_000;

fn kimbo() -> Terminal {
    Terminal::new(
        COLS,
        ROWS,
        Config {
            scrollback_lines: SCROLLBACK,
            ..Config::default()
        },
    )
}

fn ghostty() -> GhosttyTerminal {
    GhosttyTerminal::new(COLS, ROWS, SCROLLBACK)
}

fn alacritty() -> AlacrittyTerminal {
    AlacrittyTerminal::new(COLS, ROWS, SCROLLBACK)
}

/// Feed `bytes` in chunks with `feed`.
fn chunked(bytes: &[u8], mut feed: impl FnMut(&[u8])) {
    for chunk in bytes.chunks(CHUNK) {
        feed(chunk);
    }
}

fn parse(c: &mut Criterion, name: &str, bytes: &[u8]) {
    let mut group = c.benchmark_group(name);
    group.throughput(Throughput::Bytes(bytes.len() as u64));
    group.sample_size(20);
    group.bench_function("kimbo-vt", |b| {
        b.iter_batched_ref(
            kimbo,
            |t| chunked(bytes, |c| t.feed(c)),
            BatchSize::LargeInput,
        )
    });
    group.bench_function("ghostty", |b| {
        b.iter_batched_ref(
            ghostty,
            |t| chunked(bytes, |c| t.feed(c)),
            BatchSize::LargeInput,
        )
    });
    group.bench_function("alacritty", |b| {
        b.iter_batched_ref(
            alacritty,
            |t| chunked(bytes, |c| t.feed(c)),
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

fn parse_benches(c: &mut Criterion) {
    parse(c, "parse_ascii", &inputs::ascii(inputs::PARSE_BYTES));
    parse(
        c,
        "parse_sgr_heavy",
        &inputs::sgr_heavy(inputs::PARSE_BYTES),
    );
    parse(c, "parse_unicode", &inputs::unicode(inputs::PARSE_BYTES));
    parse(
        c,
        "parse_status_line",
        &inputs::status_line(inputs::PARSE_BYTES, ROWS),
    );
}

fn cat_bench(c: &mut Criterion) {
    let block = inputs::cat_block();

    // Peak memory once per engine, outside the timed loop. alacritty has no
    // memory query; see the `memory` example for its heap use.
    let mut k = kimbo();
    let mut peak = 0;
    inputs::feed_cat(&block, |b| {
        k.feed(b);
        peak = peak.max(k.memory_bytes());
    });
    eprintln!("feed_cat_238mb_equivalent/kimbo-vt: peak memory_bytes {peak}");
    let mut g = ghostty();
    let mut peak = 0;
    inputs::feed_cat(&block, |b| {
        g.feed(b);
        peak = peak.max(g.resident_bytes());
    });
    eprintln!("feed_cat_238mb_equivalent/ghostty: peak resident_bytes {peak}");

    let mut group = c.benchmark_group("feed_cat_238mb_equivalent");
    group.throughput(Throughput::Bytes(inputs::CAT_BYTES as u64));
    group.sample_size(10);
    group.bench_function("kimbo-vt", |b| {
        b.iter_batched_ref(
            kimbo,
            |t| inputs::feed_cat(&block, |c| t.feed(c)),
            BatchSize::LargeInput,
        )
    });
    group.bench_function("ghostty", |b| {
        b.iter_batched_ref(
            ghostty,
            |t| inputs::feed_cat(&block, |c| t.feed(c)),
            BatchSize::LargeInput,
        )
    });
    group.bench_function("alacritty", |b| {
        b.iter_batched_ref(
            alacritty,
            |t| inputs::feed_cat(&block, |c| t.feed(c)),
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

criterion_group!(benches, parse_benches, cat_bench);
criterion_main!(benches);
