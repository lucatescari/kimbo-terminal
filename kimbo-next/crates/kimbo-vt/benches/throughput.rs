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

criterion_group!(benches, parse_benches, cat_bench);
criterion_main!(benches);
