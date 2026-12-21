//! Benchmark inputs, generated deterministically in code (no large committed
//! files). Shared by `kimbo-vt/benches/throughput.rs` and
//! `tools/vt-reference/benches/engines.rs` (through `#[path]`) and the
//! memory example in `tools/vt-reference`, so every engine sees the same
//! bytes.
#![allow(
    dead_code,
    reason = "shared by the benches and the app's bench, each uses part of it"
)]

/// 16 MiB, the size of the parse benchmarks.
pub(super) const PARSE_BYTES: usize = 16 << 20;
/// The `cat` workload of the app-level pass bar: 238 MB.
pub(super) const CAT_BYTES: usize = 238_000_000;
/// PTY read size the app uses.
pub(super) const CHUNK: usize = 64 * 1024;
pub(super) const COLS: u16 = 80;
pub(super) const ROWS: u16 = 24;

/// A small xorshift generator: deterministic across platforms and runs.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Lines of printable ASCII, 0 to 120 columns long, ending in CRLF: plain
/// program output, some lines wrapping.
pub(super) fn ascii(len: usize) -> Vec<u8> {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let mut out = Vec::with_capacity(len + 128);
    while out.len() < len {
        let n = rng.below(121);
        for _ in 0..n {
            out.push(b' ' + rng.below(95) as u8);
        }
        out.extend_from_slice(b"\r\n");
    }
    out.truncate(len);
    out
}

/// `ls --color -l` style output: every name and field wrapped in SGR, with
/// 256-colour and truecolour runs mixed in.
pub(super) fn sgr_heavy(len: usize) -> Vec<u8> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let colors: [&[u8]; 8] = [
        b"\x1b[01;34m",
        b"\x1b[01;32m",
        b"\x1b[01;36m",
        b"\x1b[00;31m",
        b"\x1b[38;5;208m",
        b"\x1b[38;2;120;200;80m",
        b"\x1b[1;4;35m",
        b"\x1b[48;5;236;97m",
    ];
    let mut out = Vec::with_capacity(len + 256);
    while out.len() < len {
        out.extend_from_slice(b"\x1b[0m\x1b[2m-rw-r--r--\x1b[0m  1 ");
        out.extend_from_slice(b"\x1b[33muser\x1b[0m \x1b[33mstaff\x1b[0m ");
        out.extend_from_slice(format!("{:>8} ", rng.below(1 << 20)).as_bytes());
        for _ in 0..1 + rng.below(4) {
            out.extend_from_slice(colors[rng.below(colors.len())]);
            for _ in 0..3 + rng.below(14) {
                out.push(b'a' + rng.below(26) as u8);
            }
            out.extend_from_slice(b"\x1b[0m  ");
        }
        out.extend_from_slice(b"\r\n");
    }
    out.truncate(len);
    out
}

/// CJK, emoji and accented Latin text with ASCII spaces: no byte takes the
/// parser's ASCII fast path except spaces and line ends. Cut on a character
/// boundary.
pub(super) fn unicode(len: usize) -> Vec<u8> {
    let mut rng = Rng(0xD1B5_4A32_D192_ED03);
    let pools: [&[char]; 4] = [
        &['日', '本', '語', '中', '文', '字', '한', '국', '어', '漢'],
        &['😀', '🚀', '🎉', '👍', '🔥', '✨', '🦀', '📦'],
        &['é', 'ü', 'ñ', 'ç', 'ø', 'å', 'ß', 'ł'],
        &['α', 'β', 'γ', 'д', 'ж', 'я', '→', '€'],
    ];
    let mut out = Vec::with_capacity(len + 64);
    let mut buf = [0u8; 4];
    while out.len() < len {
        for _ in 0..rng.below(60) {
            let pool = pools[rng.below(pools.len())];
            let c = pool[rng.below(pool.len())];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            if rng.below(5) == 0 {
                out.push(b' ');
            }
        }
        out.extend_from_slice(b"\r\n");
    }
    while out.len() > len {
        out.pop();
    }
    while std::str::from_utf8(&out).is_err() {
        out.pop();
    }
    out
}

/// Output under a pinned status line, as tmux, a pager or a progress bar
/// draw it: the scroll region is rows 1 to `rows - 1` (DECSTBM), lines as
/// in [`ascii`] scroll that region (into scrollback, since it starts at
/// the top), and every eighth line the last row is redrawn: save the
/// cursor, go to the last row, a reverse-video status with a counter,
/// erase the rest of the row, restore the cursor.
pub(super) fn status_line(len: usize, rows: u16) -> Vec<u8> {
    let mut rng = Rng(0x6A09_E667_F3BC_C908);
    let mut out = Vec::with_capacity(len + 128);
    let last = rows.max(2);
    out.extend_from_slice(format!("\x1b[1;{}r\x1b[{};1H", last - 1, last - 1).as_bytes());
    let mut n = 0u32;
    while out.len() < len {
        let w = rng.below(121);
        for _ in 0..w {
            out.push(b' ' + rng.below(95) as u8);
        }
        out.extend_from_slice(b"\r\n");
        n += 1;
        if n.is_multiple_of(8) {
            out.extend_from_slice(
                format!("\x1b7\x1b[{last};1H\x1b[7m [0] build: {n} lines \x1b[0m\x1b[K\x1b8")
                    .as_bytes(),
            );
        }
    }
    out.truncate(len);
    out
}

/// One MiB of `cat`-like output: mostly plain lines, some coloured, a few
/// non-ASCII. Fed repeatedly to make up [`CAT_BYTES`].
pub(super) fn cat_block() -> Vec<u8> {
    let block = 1 << 20;
    let mut out = ascii(block * 7 / 10);
    out.extend_from_slice(&sgr_heavy(block * 2 / 10));
    out.extend_from_slice(&unicode(block - out.len()));
    out
}

/// Feed `CAT_BYTES` of [`cat_block`] in [`CHUNK`]-sized pieces.
pub(super) fn feed_cat(block: &[u8], mut feed: impl FnMut(&[u8])) {
    let mut left = CAT_BYTES;
    while left > 0 {
        for chunk in block.chunks(CHUNK) {
            let n = chunk.len().min(left);
            feed(&chunk[..n]);
            left -= n;
            if left == 0 {
                break;
            }
        }
    }
}
