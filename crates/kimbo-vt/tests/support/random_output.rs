//! Random program output shared by the integration tests that feed
//! terminals realistic, deterministic streams (`compress.rs`, `render.rs`):
//! styled words, OSC 8 links with and without an `id=`, wide characters,
//! grapheme clusters, prompts, and the screen operations around them.
#![allow(
    dead_code,
    reason = "shared by many test binaries, each uses part of it"
)]

/// A small xorshift generator: the same output on every run.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

pub const WORDS: &[&str] = &[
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
pub fn line(rng: &mut Rng, i: usize) -> Vec<u8> {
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

pub fn lines(n: usize, seed: u64) -> Vec<u8> {
    let mut rng = Rng(seed);
    (0..n).flat_map(|i| line(&mut rng, i)).collect()
}

/// One random step of program output for the twin tests.
pub fn random_bytes(rng: &mut Rng, i: usize, rows: u16) -> Vec<u8> {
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
