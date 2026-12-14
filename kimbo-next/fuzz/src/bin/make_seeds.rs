//! Writes the seed corpus in `fuzz/seeds/<target>/` from the repository's
//! test inputs: Task 9's Unicode corpus, the glitch text, Task 4's mixed
//! stream and the committed recording, plus one input per engine feature
//! the targets should reach. Run from `kimbo-next/fuzz`:
//! `cargo +nightly run --release --bin make-seeds`.

#[path = "../../../crates/kimbo-vt/tests/support/mixed_stream.rs"]
mod mixed_stream;

use kimbo_vt_fuzz::{feed_header, feed_op, op, scrub_input};
use std::path::Path;
use vt_record::format::Frame;

const UNICODE: &[u8] = include_bytes!("../../../crates/kimbo-vt/tests/data/unicode-corpus.txt");
const GLITCH: &[u8] = include_bytes!("../../../crates/kimbo-vt/tests/data/glitch.txt");

/// Terminal output for a text file: LF becomes CR LF.
fn lines(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in text {
        if b == b'\n' {
            out.push(b'\r');
        }
        out.push(b);
    }
    out
}

/// Alternate screen, scroll regions, links, prompts, kitty keyboard,
/// mouse and paste modes, DECCOLM, tabs and erase: one stream that turns
/// on what the plain inputs do not.
fn features() -> Vec<u8> {
    let mut s = Vec::new();
    s.extend_from_slice(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07");
    s.extend_from_slice(b"\x1b]8;id=a;https://example.test/a%20b\x1b\\link\x1b]8;;\x1b\\ \r\n");
    s.extend_from_slice(b"\x1b]7;file://host/tmp/x\x07\x1b]2;title\x07");
    s.extend_from_slice(b"\x1b[5;15r\x1b[10;1Hregion\x1b[S\x1b[2T\x1bM\x1b[r");
    s.extend_from_slice(b"\x1b[?1049h\x1b[2J\x1b[Halt \xe6\x97\xa5\xe6\x9c\xac\x1b[?1049l");
    s.extend_from_slice(b"\x1b[>1u\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?1h\x1b=");
    s.extend_from_slice(
        b"\x1b[?40h\x1b[?3h\x1b[?3l\tTab\x1b[3g\x1bH\x1b[1;31mred\x1b[0m\x1b[K\r\n",
    );
    s.extend_from_slice(b"\x1b[4h\x1b[2@ins\x1b[4l\x1b[2P\x1b[3X\x1b[L\x1b[M\x1b[?7l");
    s.extend_from_slice(&b"wrap off ".repeat(12));
    s.extend_from_slice(b"\x1b[?7h\x1b[6n\x1b[c\x1b]10;?\x07\x1b[?2026h\x1b[?2026l\r\n");
    s
}

fn write(dir: &Path, name: &str, bytes: &[u8]) {
    std::fs::create_dir_all(dir).expect("seed directory");
    std::fs::write(dir.join(name), bytes).expect("seed file");
}

fn main() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("seeds");
    let rec = vt_record::format::read(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../crates/kimbo-vt/tests/recordings/synthetic-shell.kvtrec"),
    )
    .expect("the committed recording");
    let rec_out: Vec<u8> = rec
        .frames
        .iter()
        .filter_map(|f| match f {
            Frame::Output(b) => Some(b.as_slice()),
            Frame::Resize(..) => None,
        })
        .flatten()
        .copied()
        .collect();
    let streams: [(&str, Vec<u8>); 5] = [
        ("unicode-corpus", lines(UNICODE)),
        ("glitch", lines(GLITCH)),
        ("mixed-stream", mixed_stream::mixed_stream()),
        ("synthetic-shell", rec_out.clone()),
        ("features", features()),
    ];

    // differential: the bytes as they are.
    for (name, s) in &streams {
        write(&root.join("differential"), name, s);
    }

    // feed: each stream at 80x24, then the recording with its resizes and
    // one input that resizes, repeats, compresses and probes everything.
    for (name, s) in &streams {
        let mut input = feed_header(80, 24, false, false);
        input.extend(feed_op(s));
        input.extend([op::PROBE, 0]);
        write(&root.join("feed"), name, &input);
    }
    let mut input = feed_header(rec.cols, rec.rows, false, false);
    for f in &rec.frames {
        match f {
            Frame::Output(b) => input.extend(feed_op(b)),
            Frame::Resize(c, r) => input.extend([op::RESIZE, (c - 1) as u8, (r - 1) as u8]),
        }
    }
    write(&root.join("feed"), "synthetic-shell-frames", &input);
    let mut input = feed_header(40, 10, true, false);
    let line = b"history line with \xe6\x97\xa5\xe6\x9c\xac and \x1b]8;;https://e.test\x07a link\x1b]8;;\x07\r\n";
    input.extend([op::REPEAT, 15, line.len() as u8]);
    input.extend_from_slice(line);
    input.extend([op::COMPRESS, op::PROBE, 0]);
    input.extend([op::RESIZE, 19, 7, op::PROBE, 0, op::RESIZE, 119, 29]);
    input.extend(feed_op(&features()));
    input.extend([op::COMPRESS, op::PROBE, 0]);
    // A key, a mouse event and a paste with the modes the stream set.
    input.extend([op::PROBE, 1, 30, 0, 2, 0, 0, 0, 0, 1, b'a', 0, 0]);
    input.extend([op::PROBE, 2, 0x21, 1, 0, 0, 40, 0, 40, 0, 8, 16, 2]);
    input.extend([op::PROBE, 3, 5, b'e', b'c', b'h', b'o', b'\n']);
    write(&root.join("feed"), "reflow-compress-probes", &input);
    let mut legacy = feed_header(20, 5, true, true);
    legacy.extend(feed_op(&lines(UNICODE)));
    legacy.extend([op::RESIZE, 7, 4, op::COMPRESS, op::PROBE, 0]);
    write(&root.join("feed"), "unicode-legacy-narrow", &legacy);

    // scrub: the streams with the identity spliced in, as a link target,
    // a title, text split by colour and plain.
    for (name, s) in &streams {
        let len = s.len() as u16;
        let splices = [(len / 3, 0), (len / 2, 2 << 2 | 3), (len, 4 << 2 | 2)];
        write(&root.join("scrub"), name, &scrub_input(&splices, 0xd0, s));
    }
    let link = b"see \x1b]8;;https://x.test/u/\x1b\\here\x1b]8;;\x1b\\ and \x1b]2;\x07\r\n";
    write(
        &root.join("scrub"),
        "link-and-title",
        &scrub_input(&[(25, 2), (51, 3 << 2 | 1)], 0x20, link),
    );
    println!("wrote seeds to {}", root.display());
}
