//! kimbo-vt throughput. The same benchmarks for Ghostty and
//! alacritty_terminal live in `tools/vt-reference/benches/engines.rs`
//! (Ghostty needs Zig); this one runs anywhere:
//!
//!     cargo bench -p kimbo-vt
//!
//! Every input is fed in 64 KiB chunks to a fresh 80x24 terminal with the
//! default 10_000 lines of scrollback. Criterion reports MB/s.

use criterion::{criterion_group, criterion_main, BatchSize, Criterion, Throughput};
use kimbo_vt::{Config, Terminal};

mod inputs;
use inputs::{CHUNK, COLS, ROWS};

fn term() -> Terminal {
    Terminal::new(COLS, ROWS, Config::default())
}

fn feed(t: &mut Terminal, bytes: &[u8]) {
    for chunk in bytes.chunks(CHUNK) {
        t.feed(chunk);
    }
}

fn parse(c: &mut Criterion, name: &str, bytes: &[u8]) {
    let mut group = c.benchmark_group(name);
    group.throughput(Throughput::Bytes(bytes.len() as u64));
    group.sample_size(20);
    group.bench_function("kimbo-vt", |b| {
        b.iter_batched_ref(term, |t| feed(t, bytes), BatchSize::LargeInput)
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

    // Peak memory once, outside the timed loop.
    let mut t = term();
    let mut peak = 0;
    inputs::feed_cat(&block, |b| {
        t.feed(b);
        peak = peak.max(t.memory_bytes());
    });
    eprintln!("feed_cat_238mb_equivalent/kimbo-vt: peak memory_bytes {peak}");

    let mut group = c.benchmark_group("feed_cat_238mb_equivalent");
    group.throughput(Throughput::Bytes(inputs::CAT_BYTES as u64));
    group.sample_size(10);
    group.bench_function("kimbo-vt", |b| {
        b.iter_batched_ref(
            term,
            |t| inputs::feed_cat(&block, |b| t.feed(b)),
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

/// A terminal whose 10_000 lines of scrollback are full: lines of 20 to 159
/// characters (so about half wrap at 80 columns), every fourth one
/// coloured, a wide character in every seventh.
fn full_scrollback() -> Terminal {
    let mut t = term();
    let mut bytes = Vec::new();
    for i in 0..12_000usize {
        if i % 4 == 0 {
            bytes.extend_from_slice(b"\x1b[32m");
        }
        let len = 20 + (i * 37) % 140;
        for j in 0..len {
            bytes.push(b'a' + ((i + j) % 26) as u8);
        }
        if i % 7 == 0 {
            bytes.extend_from_slice("\u{4e00}".as_bytes());
        }
        bytes.extend_from_slice(b"\x1b[0m\r\n");
    }
    feed(&mut t, &bytes);
    t
}

fn resize_bench(c: &mut Criterion) {
    let t = full_scrollback();
    eprintln!(
        "resize_10k_scrollback_80_200_80/kimbo-vt: {} scrollback rows",
        t.dump().scrollback.len()
    );
    let mut group = c.benchmark_group("resize_10k_scrollback_80_200_80");
    group.sample_size(20);
    group.bench_function("kimbo-vt", |b| {
        b.iter_batched_ref(
            full_scrollback,
            |t| {
                t.resize(200, ROWS);
                t.resize(COLS, ROWS);
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

criterion_group!(benches, parse_benches, cat_bench, resize_bench);
criterion_main!(benches);
