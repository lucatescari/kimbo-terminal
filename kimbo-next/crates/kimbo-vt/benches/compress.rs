//! Cold scrollback compression (`Terminal::compress_cold`):
//!
//!     cargo bench -p kimbo-vt --bench compress
//!
//! - `compress_10k_lines`: one `compress_cold` of a tab with its 10_000
//!   lines of scrollback full (8 MiB of the `cat` mix), at 80x24 and
//!   200x50.
//! - `decompress_on_scroll`: reading every history row's text, newest to
//!   oldest (scrolling back through the whole history), right after
//!   `compress_cold`, so every page is decoded once; `hot` is the same
//!   walk on an uncompressed twin. The difference is the decode cost.
//! - `hover_one_row`: the text of one row in the middle of the history,
//!   right after `compress_cold` (one page decoded), against the same
//!   read on the twin.

use std::time::{Duration, Instant};

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use kimbo_vt::storage::row::RowId;
use kimbo_vt::{Config, Terminal};

mod inputs;

fn full(cols: u16, rows: u16) -> Terminal {
    let mut input = Vec::new();
    let block = inputs::cat_block();
    while input.len() < 8 << 20 {
        input.extend_from_slice(&block);
    }
    let mut t = Terminal::new(cols, rows, Config::default());
    for chunk in input.chunks(inputs::CHUNK) {
        t.feed(chunk);
    }
    t
}

fn history(t: &Terminal, rows: u16) -> Vec<RowId> {
    let ids: Vec<RowId> = (0..).map_while(|y| t.row_id_at(y)).collect();
    ids[..ids.len() - usize::from(rows)].to_vec()
}

fn benches(c: &mut Criterion) {
    for (cols, rows) in [(80u16, 24u16), (200, 50)] {
        let size = format!("{cols}x{rows}");

        let mut group = c.benchmark_group("compress_10k_lines");
        group.sample_size(10);
        group.bench_function(&size, |b| {
            b.iter_batched_ref(
                || full(cols, rows),
                |t| t.compress_cold(),
                BatchSize::PerIteration,
            )
        });
        group.finish();

        let mut cold = full(cols, rows);
        let hot = full(cols, rows);
        let ids = history(&hot, rows);
        let walk = |t: &Terminal| {
            let mut chars = 0;
            for &id in ids.iter().rev() {
                chars += t.row_text(id).map_or(0, |r| r.text.len());
            }
            chars
        };

        let mut group = c.benchmark_group("decompress_on_scroll");
        group.sample_size(20);
        group.bench_function(format!("{size}/cold"), |b| {
            b.iter_custom(|iters| {
                let mut total = Duration::ZERO;
                for _ in 0..iters {
                    cold.compress_cold();
                    let start = Instant::now();
                    std::hint::black_box(walk(&cold));
                    total += start.elapsed();
                }
                total
            })
        });
        group.bench_function(format!("{size}/hot"), |b| b.iter(|| walk(&hot)));
        group.finish();

        let id = ids[ids.len() / 2];
        let mut group = c.benchmark_group("hover_one_row");
        group.bench_function(format!("{size}/cold"), |b| {
            b.iter_custom(|iters| {
                let mut total = Duration::ZERO;
                for _ in 0..iters {
                    cold.compress_cold();
                    let start = Instant::now();
                    std::hint::black_box(cold.row_text(id));
                    total += start.elapsed();
                }
                total
            })
        });
        group.bench_function(format!("{size}/hot"), |b| b.iter(|| hot.row_text(id)));
        group.finish();
    }
}

criterion_group!(compress, benches);
criterion_main!(compress);
