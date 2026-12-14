//! Compressed cold scrollback (`Terminal::compress_cold`): pages that are
//! entirely history are compressed, and every read gives what it gave
//! before. Everything is checked on what a reader sees (dumps, row text,
//! links, ids, prompt rows), mostly against an uncompressed twin fed the
//! same bytes.

use kimbo_vt::osc::Redraw;
use kimbo_vt::storage::row::RowId;
use kimbo_vt::{Config, Terminal};

fn term(cols: u16, rows: u16, scrollback_lines: usize) -> Terminal {
    Terminal::new(
        cols,
        rows,
        Config {
            scrollback_lines,
            ..Config::default()
        },
    )
}

/// A small xorshift generator: the same output on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

const WORDS: &[&str] = &[
    "the",
    "quick",
    "brown",
    "fox",
    "jumps",
    "over",
    "lazy",
    "dog",
    "src/main.rs",
    "cargo",
    "build",
    "warning:",
    "error[E0308]",
    "-rw-r--r--",
    "1024",
    "Dec",
    "14",
    "08:38",
    "日本語",
    "😀",
    "e\u{301}",
    "🇨🇭",
    "a\u{200d}b",
    "€uro",
    "naïve",
    "Ωmega",
];

/// One line of program output: words in assorted SGR styles, some OSC 8
/// links (with and without an `id=`), wide characters, grapheme clusters,
/// sometimes long enough to wrap, sometimes an OSC 133 prompt.
fn line(rng: &mut Rng, i: usize) -> Vec<u8> {
    let mut out = Vec::new();
    if rng.below(12) == 0 {
        out.extend_from_slice(b"\x1b]133;A\x07\x1b[1;32muser@host\x1b[0m % \x1b]133;B\x07");
    }
    let max = if rng.below(5) == 0 { 40 } else { 12 };
    let words = 1 + rng.below(max);
    for w in 0..words {
        match rng.below(9) {
            0 => out.extend_from_slice(format!("\x1b[38;5;{}m", rng.below(256)).as_bytes()),
            1 => out.extend_from_slice(
                format!(
                    "\x1b[38;2;{};{};{}m",
                    rng.below(256),
                    rng.below(256),
                    rng.below(256)
                )
                .as_bytes(),
            ),
            2 => out.extend_from_slice(b"\x1b[1;4;48;5;17m"),
            3 => out.extend_from_slice(b"\x1b[0m"),
            _ => {}
        }
        let link = rng.below(10);
        if link == 0 {
            out.extend_from_slice(format!("\x1b]8;id=l{i}-{w};https://e.com/{i}\x07").as_bytes());
        } else if link == 1 {
            out.extend_from_slice(format!("\x1b]8;;file:///tmp/{}\x07", rng.below(50)).as_bytes());
        }
        out.extend_from_slice(WORDS[rng.below(WORDS.len() as u64) as usize].as_bytes());
        if link <= 1 {
            out.extend_from_slice(b"\x1b]8;;\x07");
        }
        out.push(b' ');
    }
    out.extend_from_slice(b"\x1b[0m\r\n");
    out
}

fn lines(n: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    (0..n).flat_map(|i| line(&mut rng, i)).collect()
}

/// An 80x24 terminal with its 10_000 lines of scrollback full.
fn full_terminal(cols: u16) -> Terminal {
    let mut t = term(cols, 24, 10_000);
    t.feed(&lines(10_500, 0x9e37_79b9_7f4a_7c15));
    assert_eq!(t.dump().scrollback.len(), 10_000);
    t
}

/// Every row id of the active screen, oldest first.
fn row_ids(t: &Terminal) -> Vec<RowId> {
    (0..).map_while(|y| t.row_id_at(y)).collect()
}

/// Everything the link API says about the rows `ids` (row text, the joined
/// line, links on every column, position) and about the screen's prompts.
fn link_view(t: &Terminal, ids: &[RowId]) -> String {
    let cols = t.dump().cols;
    let mut out = String::new();
    for &id in ids {
        out += &format!(
            "{id:?} y {:?} text {:?} line {:?}\n",
            t.row_y(id),
            t.row_text(id),
            t.line_text(id, 3)
        );
        for col in 0..cols {
            if let Some(link) = t.hyperlink_at(id, col) {
                out += &format!("  {col}: {link:?}\n");
            }
        }
    }
    out += &format!(
        "prompt starts {:?}\n",
        t.prompt_starts().collect::<Vec<_>>()
    );
    out += &format!("prompt rows {:?}\n", t.prompt_rows().collect::<Vec<_>>());
    out += &format!("hyperlinks {}\n", t.hyperlink_count());
    out
}

#[test]
fn compressed_rows_read_back_identically() {
    let mut t = full_terminal(80);
    let before = t.dump();
    let saved = t.compress_cold();
    assert!(saved > 0, "nothing was compressed");
    t.assert_consistent();
    assert!(t.dump() == before, "the dump changed");
    // A second read (now from the decoded pages) is the same too.
    assert!(t.dump() == before, "the dump changed on a second read");
    t.assert_consistent();
}

#[test]
fn compress_cold_shrinks_memory() {
    for cols in [80, 200] {
        let mut t = full_terminal(cols);
        let before = t.memory_bytes();
        let saved = t.compress_cold();
        let after = t.memory_bytes();
        println!(
            "{cols} columns: {before} bytes before, {after} after ({:.1} %)",
            after as f64 * 100.0 / before as f64
        );
        assert_eq!(before - after, saved, "{cols} columns: bytes saved");
        assert!(
            after * 100 <= before * 35,
            "{cols} columns: {after} bytes after is over 35 % of {before}"
        );
        // Nothing more to compress.
        assert_eq!(t.compress_cold(), 0, "{cols} columns: second call");
        assert_eq!(t.memory_bytes(), after);
    }
}

#[test]
fn row_ids_and_links_survive_compression() {
    let mut t = full_terminal(80);
    let ids = row_ids(&t);
    // Oldest rows, the middle of history, the rows around the edge of the
    // active area, and every row with a link.
    let mut sample: Vec<RowId> = ids.iter().take(70).copied().collect();
    sample.extend(&ids[5_000..5_130]);
    sample.extend(&ids[ids.len() - 90..]);
    let linked: Vec<RowId> = ids
        .iter()
        .copied()
        .filter(|&id| (0..80).any(|col| t.hyperlink_at(id, col).is_some()))
        .collect();
    assert!(linked.len() > 500, "the input has links in history");
    sample.extend(&linked);
    let before = link_view(&t, &sample);

    t.compress_cold();
    assert_eq!(row_ids(&t), ids, "row ids");
    assert_eq!(link_view(&t, &sample), before);
    assert_eq!(t.row_y(RowId(u64::MAX)), None);
}

#[test]
fn writing_after_compression_works() {
    let mut a = full_terminal(80);
    let mut b = full_terminal(80);
    a.compress_cold();
    // Half of the history is evicted: the compressed pages that held it
    // are freed, and the rest are still compressed.
    let more = lines(5_000, 7);
    a.feed(&more);
    b.feed(&more);
    // Memory first: a dump reads every row, which decodes every page.
    assert!(
        a.memory_bytes() * 10 < b.memory_bytes() * 7,
        "half the history still compressed: {} vs {}",
        a.memory_bytes(),
        b.memory_bytes()
    );
    assert!(a.dump() == b.dump(), "dump after 5_000 more lines");
    a.assert_consistent();
    // Every compressed page is evicted: no memory is left behind.
    let more = lines(6_000, 8);
    a.feed(&more);
    b.feed(&more);
    assert_eq!(a.memory_bytes(), b.memory_bytes());
    assert!(
        a.dump() == b.dump(),
        "dump after all of history scrolled out"
    );
    assert_eq!(row_ids(&a), row_ids(&b));
    a.assert_consistent();
}

#[test]
fn two_terminals_compress_independently() {
    let mut a = full_terminal(80);
    let mut b = full_terminal(80);
    let b_dump = b.dump();
    let b_memory = b.memory_bytes();
    a.compress_cold();
    assert!(b.dump() == b_dump, "b's grid");
    assert_eq!(b.memory_bytes(), b_memory, "b's memory");
    assert!(a.dump() == b_dump, "a reads what b does");

    // Each keeps working on its own: b compresses after more output, a is
    // read and written in between.
    let more = lines(300, 3);
    a.feed(&more);
    let a_memory = a.memory_bytes();
    b.feed(&more);
    assert!(b.compress_cold() > 0);
    assert_eq!(a.memory_bytes(), a_memory, "a's memory after b compressed");
    assert!(a.dump() == b.dump());
    a.assert_consistent();
    b.assert_consistent();
}

#[test]
fn compress_cold_reads_decode_only_what_they_touch() {
    let mut t = full_terminal(80);
    t.compress_cold();
    let compressed = t.memory_bytes();
    let ids = row_ids(&t);

    // Ids, positions and prompt marks need no cell, so no page is decoded.
    for &id in &ids {
        assert!(t.row_y(id).is_some());
    }
    assert!(t.prompt_starts().count() > 0);
    assert!(t.prompt_rows().count() > 0);
    assert_eq!(
        t.memory_bytes(),
        compressed,
        "metadata reads decoded a page"
    );

    // Hovering a row of old history decodes that row's page only: its
    // 64 rows of cells (40 KiB) and its tables (this input has a link
    // or two on most rows), not the 10_000 rows of history.
    assert!(t.row_text(ids[4_000]).is_some());
    let one = t.memory_bytes() - compressed;
    assert!(one > 0, "the page was decoded");
    assert!(
        one <= 2 * 64 * 80 * 8,
        "one hover decoded {one} bytes, more than a page"
    );
    // The decoded copy is kept: reading the row again costs nothing more.
    t.row_text(ids[4_000]);
    t.hyperlink_at(ids[4_000], 3);
    assert_eq!(t.memory_bytes() - compressed, one);

    // `compress_cold` drops the decoded copies again.
    assert_eq!(t.compress_cold(), one);
    assert_eq!(t.memory_bytes(), compressed);
}

#[test]
fn resizes_keep_compressed_history_compressed() {
    // Narrowing and widening reflow, then a width change without reflow
    // (wraparound off): history stays compressed and reads back as on an
    // uncompressed twin.
    let mut a = full_terminal(80);
    let mut b = full_terminal(80);
    a.compress_cold();
    for (cols, rows, bytes) in [
        (50u16, 30u16, &b""[..]),
        (120, 20, b""),
        (100, 24, b"\x1b[?7l"),
        (90, 24, b""),
        (90, 40, b"\x1b[?7h"),
    ] {
        a.feed(bytes);
        b.feed(bytes);
        a.resize(cols, rows);
        b.resize(cols, rows);
        // Memory first: a dump reads every row, which decodes every page.
        assert!(
            a.memory_bytes() * 100 <= b.memory_bytes() * 40,
            "{cols}x{rows}: {} bytes compressed vs {}",
            a.memory_bytes(),
            b.memory_bytes()
        );
        assert!(a.dump() == b.dump(), "dump at {cols}x{rows}");
        assert_eq!(row_ids(&a), row_ids(&b), "ids at {cols}x{rows}");
        a.assert_consistent();
        // Drop the copies the dump decoded, so the next step measures its
        // resize alone.
        a.compress_cold();
    }
}

#[test]
fn compress_keeps_terminal_send_and_sync() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Terminal>();
}

/// One random step of program output for the twin test.
fn random_bytes(rng: &mut Rng, i: usize, rows: u16) -> Vec<u8> {
    match rng.below(40) {
        0 => b"\x1b[3J".to_vec(),
        1 if rng.below(4) == 0 => b"\x1bc".to_vec(),
        2 => b"\x1b[?1049h".to_vec(),
        3 => b"\x1b[?1049l".to_vec(),
        4 => format!("\x1b[1;{}r", rows.saturating_sub(1).max(1)).into_bytes(),
        5 => b"\x1b[r".to_vec(),
        6 => b"\x1b[2L\x1b[M\x1b[3;1H\x1b[1P".to_vec(),
        7 => b"\x1b[22J".to_vec(),
        8 => b"\x1b[?7l".to_vec(),
        9 => b"\x1b[?7h".to_vec(),
        10 => format!("\x1b[{};1H\x1b[K\x1b[2J", 1 + rng.below(u64::from(rows))).into_bytes(),
        11 => b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07".to_vec(),
        12 => b"\x1bM\x1bM\x1b[S\x1b[T".to_vec(),
        // A prompt over two rows, the cursor left at its input: a resize
        // then clears it for the shell to redraw, history rows included.
        13 => b"\x1b]133;A\x07top line\r\n\x1b]133;A;k=s\x07> \x1b]133;B\x07typed".to_vec(),
        _ => {
            let n = 1 + rng.below(30) as usize;
            let mut out = Vec::new();
            for k in 0..n {
                out.extend(line(rng, i * 100 + k));
            }
            // Sometimes end without a newline, so the cursor is mid-line.
            if rng.below(3) == 0 {
                out.truncate(out.len() - 2);
            }
            out
        }
    }
}

// Interleaves `compress_cold` with every kind of operation (output with
// styles, links and wide text, scrolling regions, line edits, erase of
// history, alternate screen, reset, resizes with and without reflow) and
// compares everything a reader sees with an uncompressed twin fed the
// same bytes. Reading decodes pages, so the comparison runs after only
// some steps: operations meet compressed pages both with and without a
// decoded copy. Returns how many `compress_cold` calls compressed
// something and the longest history the twin kept.
fn compress_cold_twin(seed: u64, long: bool) -> (usize, usize) {
    let mut compressions = 0;
    let mut long_history = 0;
    let mut rng = Rng(0x2545_f491_4f6c_dd1d ^ seed.wrapping_mul(0x9e37_79b9));
    let (cols, rows) = (8 + rng.below(40) as u16, 3 + rng.below(10) as u16);
    let scrollback_lines = [0, 70, 200, 300][rng.below(4) as usize];
    let config = Config {
        scrollback_lines: if long { 2_000 } else { scrollback_lines },
        shell_redraws_prompt: [Redraw::False, Redraw::True, Redraw::Last][seed as usize % 3],
        ..Config::default()
    };
    let mut a = Terminal::new(cols, rows, config.clone());
    let mut b = Terminal::new(cols, rows, config);
    // Ids seen earlier, to check they resolve (or not) the same way.
    let mut seen: Vec<RowId> = Vec::new();
    let steps = if long { 600 } else { 250 };
    for step in 0..steps {
        let name = format!("seed {seed} step {step}");
        match rng.below(10) {
            0 | 1 => {
                if a.compress_cold() > 0 {
                    compressions += 1;
                }
            }
            2 => {
                let (c, r) = (1 + rng.below(50) as u16, 1 + rng.below(14) as u16);
                a.resize(c, r);
                b.resize(c, r);
            }
            _ => {
                let bytes = random_bytes(&mut rng, step, b.size().1);
                a.feed(&bytes);
                b.feed(&bytes);
            }
        }
        if rng.below(3) == 0 && step != steps - 1 {
            continue;
        }
        let (da, db) = (a.dump(), b.dump());
        long_history = long_history.max(db.scrollback.len());
        if da != db {
            let diff = da.diff(&db);
            panic!("{name}: dumps differ:\n{}", diff.join("\n"));
        }
        let ids = row_ids(&b);
        assert_eq!(row_ids(&a), ids, "{name}: row ids");
        seen.extend(ids.iter().step_by(7));
        if seen.len() > 400 {
            seen.drain(..200);
        }
        let mut sample: Vec<RowId> = ids.iter().step_by(3).copied().collect();
        sample.extend(&seen);
        assert_eq!(link_view(&a, &sample), link_view(&b, &sample), "{name}");
        assert_eq!(a.cursor(), b.cursor(), "{name}: cursor");
        a.assert_consistent();
    }
    (compressions, long_history)
}

#[test]
fn compress_cold_twin_matches_uncompressed() {
    let compressions: usize = (1..=6u64)
        .map(|seed| compress_cold_twin(seed, false).0)
        .sum();
    println!("{compressions} calls compressed something");
    assert!(
        compressions >= 50,
        "only {compressions} calls compressed anything"
    );
}

// Seed 7 keeps 2_000 lines of scrollback and runs longer, so compressed
// history spans dozens of pages (it must reach at least 1_000 rows). Its
// own test, so it runs beside the other seeds instead of after them.
#[test]
fn compress_cold_twin_matches_uncompressed_with_long_history() {
    let (compressions, long_history) = compress_cold_twin(7, true);
    println!("{compressions} calls compressed something; {long_history} rows of history at most");
    assert!(
        compressions >= 50,
        "only {compressions} calls compressed anything"
    );
    assert!(
        long_history >= 1_000,
        "seed 7 kept only {long_history} rows of history"
    );
}
