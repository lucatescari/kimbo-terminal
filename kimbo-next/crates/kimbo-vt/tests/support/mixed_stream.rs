//! The mixed input stream of `basic.rs`, shared with the differential
//! tests in `tools/vt-reference` (ruling R11), which include this file by
//! path.

/// A fixed, deterministic stream of about 4 KB: text, SGR, CUP, UTF-8 of
/// every length, OSC strings with both terminators, controls and scrolling.
pub fn mixed_stream() -> Vec<u8> {
    let mut out = Vec::new();
    let mut seed: u32 = 0x1234_5678;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let pieces: &[&[u8]] = &[
        b"hello world ",
        b"\x1b[1;31m",
        b"\x1b[0m",
        b"\x1b[38;5;208m",
        b"\x1b[48;2;10;20;30m",
        b"\x1b[3;4;7m",
        b"\x1b[22;23;24;27;39;49m",
        b"\x1b[95;104m",
        b"\r\n",
        b"\n",
        b"\t",
        b"\x08",
        b"\x07",
        "caf\u{e9} \u{65e5}\u{672c} \u{1F600} \u{20AC}".as_bytes(),
        b"\x1b]0;a title\x07",
        b"\x1b]2;another\x1b\\",
        b"\x1b]8;;https://example.com\x07",
        b"\x1b[K",
        b"\x1b[1K",
        b"\x1b[J",
        b"\x1b[2A",
        b"\x1b[3C",
        b"\x1bD",
    ];
    while out.len() < 4096 {
        let r = next();
        match r % 5 {
            0 => {
                let row = next() % 30 + 1;
                let col = next() % 90 + 1;
                out.extend_from_slice(format!("\x1b[{row};{col}H").as_bytes());
            }
            _ => out.extend_from_slice(pieces[(next() as usize) % pieces.len()]),
        }
    }
    out
}
