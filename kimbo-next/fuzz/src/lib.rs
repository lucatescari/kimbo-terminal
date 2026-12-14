//! What the fuzz targets run, shared with `make-seeds`, which writes inputs
//! in the same formats. See docs/fuzzing.md.

use kimbo_vt::input::{
    encode_focus, encode_key, encode_mouse, encode_paste, is_safe_paste_with, Key, KeyAction,
    KeyEvent, Mods, MouseAction, MouseButton, MouseEvent, MouseOptions, MouseSize, OptionAsAlt,
};
use kimbo_vt::{Config, GraphemeWidthMethod, Terminal};

/// Reads a fuzz input front to back; past the end every read is 0.
pub struct Input<'a> {
    data: &'a [u8],
}

impl<'a> Input<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Input { data }
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    pub fn byte(&mut self) -> u8 {
        match self.data.split_first() {
            Some((&b, rest)) => {
                self.data = rest;
                b
            }
            None => 0,
        }
    }

    pub fn u16(&mut self) -> u16 {
        u16::from(self.byte()) | u16::from(self.byte()) << 8
    }

    /// Up to `n` bytes.
    pub fn take(&mut self, n: usize) -> &'a [u8] {
        let n = n.min(self.data.len());
        let (head, rest) = self.data.split_at(n);
        self.data = rest;
        head
    }
}

/// The operations of a `feed` input, each one opcode byte (`op % 8`) and
/// its arguments.
pub mod op {
    /// `len`, then `len` bytes fed (0..=3 all feed, so most of a random
    /// input is output).
    pub const FEED: u8 = 0;
    /// `cols`, `rows`: resize to `1 + cols % 160` x `1 + rows % 60`.
    pub const RESIZE: u8 = 4;
    /// Compress cold scrollback; the dump must not change.
    pub const COMPRESS: u8 = 5;
    /// `count`, `len`, then `len` bytes fed `(1 + count % 16) * 16` times
    /// (enough output to fill scrollback pages).
    pub const REPEAT: u8 = 6;
    /// `which`, then that probe: 0 the link API over every row, 1 a key,
    /// 2 a mouse event, 3 a paste and focus.
    pub const PROBE: u8 = 7;
}

/// A `feed` input header: grid size, scrollback and grapheme width method.
pub fn feed_header(cols: u16, rows: u16, small_scrollback: bool, legacy: bool) -> Vec<u8> {
    let flags = u8::from(small_scrollback) | u8::from(legacy) << 1;
    vec![(cols - 1) as u8, (rows - 1) as u8, flags]
}

/// A `feed` input op that feeds `bytes` (split into chunks of 255).
pub fn feed_op(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in bytes.chunks(255) {
        out.push(op::FEED);
        out.push(chunk.len() as u8);
        out.extend_from_slice(chunk);
    }
    out
}

fn size(cols: u8, rows: u8) -> (u16, u16) {
    (1 + u16::from(cols) % 160, 1 + u16::from(rows) % 60)
}

/// The invariants checked after every op.
fn check(term: &Terminal, what: &str) {
    let (cols, rows) = term.size();
    let dump = term.dump();
    assert_eq!((dump.cols, dump.rows), (cols, rows), "after {what}");
    assert_eq!(
        dump.active.len(),
        usize::from(rows),
        "active rows after {what}"
    );
    for (i, row) in dump.scrollback.iter().chain(&dump.active).enumerate() {
        assert_eq!(row.cells.len(), usize::from(cols), "row {i} after {what}");
    }
    let c = term.cursor();
    assert!(
        c.x < cols && c.y < rows,
        "cursor {c:?} outside {cols}x{rows} after {what}"
    );
    term.assert_consistent();
}

/// Run one `feed` input: a 3-byte header (see [`feed_header`]), then ops
/// (see [`op`]). Panics when an invariant breaks.
pub fn run_feed(data: &[u8]) {
    let mut input = Input::new(data);
    let (cols, rows) = size(input.byte(), input.byte());
    let flags = input.byte();
    let config = Config {
        scrollback_lines: if flags & 1 != 0 { 64 } else { 10_000 },
        grapheme_width_method: if flags & 2 != 0 {
            GraphemeWidthMethod::Legacy
        } else {
            GraphemeWidthMethod::Unicode
        },
        ..Config::default()
    };
    let mut term = Terminal::new(cols, rows, config);
    let mut out = Vec::new();
    let mut last_cell = None;
    while !input.is_empty() {
        let code = input.byte() % 8;
        match code {
            0..=3 => {
                let n = usize::from(input.byte());
                term.feed(input.take(n));
            }
            op::RESIZE => {
                let (c, r) = size(input.byte(), input.byte());
                term.resize(c, r);
            }
            op::COMPRESS => {
                let before = term.dump();
                term.compress_cold();
                assert!(term.dump() == before, "compress_cold changed the dump");
                // Writing after compression must still work.
                term.feed(b"x\r\n");
            }
            op::REPEAT => {
                let times = (1 + usize::from(input.byte() % 16)) * 16;
                let n = usize::from(input.byte());
                let chunk = input.take(n);
                for _ in 0..times {
                    term.feed(chunk);
                }
            }
            _ => match input.byte() % 4 {
                0 => probe_links(&term),
                1 => probe_key(&term, &mut input, &mut out),
                2 => probe_mouse(&term, &mut input, &mut out, &mut last_cell),
                _ => {
                    let n = usize::from(input.byte());
                    let data = input.take(n);
                    let opts = term.paste_options();
                    let _ = is_safe_paste_with(data, opts);
                    encode_paste(data, opts, &mut out);
                    encode_focus(n % 2 == 0, term.modes(), &mut out);
                }
            },
        }
        // A dump walks the whole history: after output only the cursor
        // is checked, the rest after the ops that move history around and
        // at the end.
        if code <= 3 {
            check_cursor(&term, code);
        } else {
            check(&term, &format!("op {code}"));
        }
        // Replies and events would otherwise pile up.
        term.take_pty_output();
        term.drain_events();
        out.clear();
    }
    check(&term, "the last op");
}

fn check_cursor(term: &Terminal, code: u8) {
    let (cols, rows) = term.size();
    let c = term.cursor();
    assert!(
        c.x < cols && c.y < rows,
        "cursor {c:?} outside {cols}x{rows} after op {code}"
    );
}

/// Every row through the link API: ids and positions agree, text and
/// links read without panicking.
fn probe_links(term: &Terminal) {
    let cols = term.size().0;
    let mut y = 0;
    while let Some(id) = term.row_id_at(y) {
        assert_eq!(term.row_y(id), Some(y), "row_y of the row at {y}");
        // The byte lookups scan the text, so a few offsets per row: the
        // ends, the middle (any byte, not only a character start) and past
        // the end.
        let row = term.row_text(id).expect("text of a live row");
        let n = row.text.len();
        for b in [0, n / 2, n.saturating_sub(1), n, n + 1] {
            let _ = row.column_at_byte(b);
        }
        let line = term.line_text(id, 3).expect("line of a live row");
        let n = line.text.len();
        for b in [0, n / 2, n.saturating_sub(1), n, n + 1] {
            let _ = line.cell_at_byte(b);
        }
        for col in 0..cols + 2 {
            let _ = term.hyperlink_at(id, col);
        }
        y += 1;
    }
}

fn probe_key(term: &Terminal, input: &mut Input<'_>, out: &mut Vec<u8>) {
    let key = Key::ALL[usize::from(input.byte()) % Key::ALL.len()];
    let action =
        [KeyAction::Press, KeyAction::Repeat, KeyAction::Release][usize::from(input.byte() % 3)];
    let mods = Mods::from_bits_truncate(input.u16());
    let consumed_mods = Mods::from_bits_truncate(input.u16());
    let flags = input.byte();
    let n = usize::from(input.byte() % 8);
    let text = String::from_utf8_lossy(input.take(n)).into_owned();
    let unshifted = char::from_u32(u32::from(input.u16())).filter(|_| flags & 2 != 0);
    let mut opts = term.key_options();
    opts.macos_option_as_alt = [
        OptionAsAlt::False,
        OptionAsAlt::True,
        OptionAsAlt::Left,
        OptionAsAlt::Right,
    ][usize::from(flags >> 2) % 4];
    let event = KeyEvent {
        action,
        key,
        mods,
        consumed_mods,
        composing: flags & 1 != 0,
        text: &text,
        unshifted,
    };
    encode_key(&event, &opts, out);
}

fn probe_mouse(
    term: &Terminal,
    input: &mut Input<'_>,
    out: &mut Vec<u8>,
    last_cell: &mut Option<kimbo_vt::input::CellPos>,
) {
    let buttons = [
        MouseButton::Unknown,
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::Middle,
        MouseButton::Four,
        MouseButton::Five,
        MouseButton::Six,
        MouseButton::Seven,
        MouseButton::Eight,
        MouseButton::Nine,
        MouseButton::Ten,
        MouseButton::Eleven,
    ];
    let b = input.byte();
    let event = MouseEvent {
        action: [
            MouseAction::Press,
            MouseAction::Release,
            MouseAction::Motion,
        ][usize::from(b % 3)],
        button: (b & 0x80 == 0).then(|| buttons[usize::from(input.byte()) % buttons.len()]),
        mods: Mods::from_bits_truncate(input.u16()),
        x: f32::from(input.u16() as i16) / 4.0,
        y: f32::from(input.u16() as i16) / 4.0,
    };
    let (cols, rows) = term.size();
    let (cw, ch) = (
        1 + u32::from(input.byte() % 32),
        1 + u32::from(input.byte() % 64),
    );
    let pad = u32::from(input.byte() % 16);
    let opts = MouseOptions {
        tracking: term.mouse_tracking(),
        format: term.mouse_format(),
        size: MouseSize {
            screen_width: u32::from(cols) * cw + 2 * pad,
            screen_height: u32::from(rows) * ch + 2 * pad,
            cell_width: cw,
            cell_height: ch,
            padding_top: pad,
            padding_bottom: pad,
            padding_left: pad,
            padding_right: pad,
        },
        any_button_pressed: b & 0x40 != 0,
    };
    let last = (b & 0x20 != 0).then_some(last_cell);
    encode_mouse(&event, &opts, last, out);
}

/// The made-up identity the `scrub` target splices into its input.
pub const IDENTITY: [(vt_record::scrub::Category, &str); 5] = [
    (vt_record::scrub::Category::User, "jdoe"),
    (vt_record::scrub::Category::Home, "/Users/jdoe"),
    (vt_record::scrub::Category::Host, "jdoe-mbp"),
    (vt_record::scrub::Category::Name, "Jana Roe"),
    (vt_record::scrub::Category::Email, "jana.roe@mail.test"),
];

/// Literals of [`IDENTITY`], or parts of them, whose four-character
/// windows count as pieces, taken across punctuation, each with the number
/// of leading characters that are a public word and its punctuation: a
/// window lying entirely within those is left out (`/use` of
/// `/users/jdoe`), one that reaches past them counts (`rs/j`). The email's
/// local part counts whole; its domain (`mail` is a public word) does not.
const WINDOWED: [(&str, usize); 5] = [
    ("jdoe", 0),
    ("jdoe-mbp", 0),
    ("jana roe", 0),
    ("jana.roe", 0),
    ("/users/jdoe", 7),
];

/// How a splice writes a literal.
fn spelling(lit: &str, how: u8) -> Vec<u8> {
    match how % 4 {
        0 => lit.as_bytes().to_vec(),
        1 => lit.to_ascii_uppercase().into_bytes(),
        // Percent-encoded, as in a link target or OSC 7 path.
        2 => lit
            .bytes()
            .flat_map(|b| format!("%{b:02X}").into_bytes())
            .collect(),
        // Split by an SGR, as syntax highlighting does.
        _ => {
            let mid = lit.len() / 2;
            let b = lit.as_bytes();
            [&b[..mid], b"\x1b[1m", &b[mid..]].concat()
        }
    }
}

/// A `scrub` input: a header and a body. The header is `n` splices of
/// three bytes each (offset as u16, then the literal and spelling), and a
/// frame split byte.
pub fn scrub_input(splices: &[(u16, u8)], split: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![splices.len() as u8];
    for &(at, what) in splices {
        out.extend_from_slice(&at.to_le_bytes());
        out.push(what);
    }
    out.push(split);
    out.extend_from_slice(body);
    out
}

/// What a scrub run found.
#[derive(Debug, PartialEq, Eq)]
pub enum ScrubOutcome {
    /// The self-check passed and an independent replay saw nothing.
    Clean,
    /// The self-check failed: the CLI writes nothing.
    Refused,
}

/// Run one `scrub` input. Panics when the scrub changes the byte length, or
/// when its self-check passes (nothing left in the bytes, nothing on screen)
/// while an independent replay of the output still shows a literal or a
/// four-character piece of one at the end of a frame.
pub fn run_scrub(data: &[u8]) -> ScrubOutcome {
    use vt_record::format::{Frame, Recording};
    use vt_record::scrub::{self, Secrets};
    let mut input = Input::new(data);
    let n = usize::from(input.byte() % 5);
    let splices: Vec<(u16, u8)> = (0..n).map(|_| (input.u16(), input.byte())).collect();
    let split = input.byte();
    let mut body = input.take(usize::MAX).to_vec();
    for (at, what) in splices {
        let (_, lit) = IDENTITY[usize::from(what >> 2) % IDENTITY.len()];
        let at = usize::from(at) % (body.len() + 1);
        body.splice(at..at, spelling(lit, what));
    }
    // Up to three output frames, and a resize after the first when asked.
    let mut frames = Vec::new();
    let cut1 = usize::from(split & 0x3f) * body.len() / 64;
    let cut2 = cut1 + (body.len() - cut1) / 2;
    frames.push(Frame::Output(body[..cut1].to_vec()));
    if split & 0x40 != 0 {
        frames.push(Frame::Resize(40, 12));
    }
    frames.push(Frame::Output(body[cut1..cut2].to_vec()));
    if split & 0x80 != 0 {
        frames.push(Frame::Resize(80, 24));
    }
    frames.push(Frame::Output(body[cut2..].to_vec()));
    let rec = Recording {
        cols: 80,
        rows: 24,
        frames,
    };

    let mut secrets = Secrets::new();
    for (c, l) in IDENTITY {
        secrets.add(c, l);
    }
    let (scrubbed, report) = scrub::scrub_recording(&rec, &secrets);
    let all: Vec<u8> = scrubbed
        .frames
        .iter()
        .filter_map(|f| match f {
            Frame::Output(b) => Some(b.as_slice()),
            Frame::Resize(..) => None,
        })
        .flatten()
        .copied()
        .collect();
    assert_eq!(all.len(), body.len(), "the scrub changed the byte length");
    for (a, b) in rec.frames.iter().zip(&scrubbed.frames) {
        match (a, b) {
            (Frame::Output(x), Frame::Output(y)) => assert_eq!(x.len(), y.len()),
            (Frame::Resize(..), Frame::Resize(..)) => {}
            _ => panic!("the scrub changed the frames"),
        }
    }
    let mut checked = secrets.clone();
    for (c, l) in report.found_literals() {
        checked.add(*c, l);
    }
    if !scrub::remaining(&all, &checked).is_empty()
        || !scrub::screen_check(&scrubbed, &checked).is_empty()
    {
        return ScrubOutcome::Refused;
    }
    if let Some((frame, what)) = replay_hit(&scrubbed) {
        panic!(
            "the self-check passed, but frame {frame} shows {what:?}:\n{}",
            all.escape_ascii()
        );
    }
    ScrubOutcome::Clean
}

/// Replays `rec` and looks, at the end of every frame, at every row (soft
/// wraps joined), every link target (percent-decoded), the title and the
/// working directory for a whole literal of [`IDENTITY`] or a window of
/// one of [`WINDOWED`]. While the alternate screen is active the primary
/// screen, hidden but still there, is read too. Written apart from
/// vt-record's screen check, with no shortcut: everything is read every
/// time.
pub fn replay_hit(rec: &vt_record::format::Recording) -> Option<(usize, String)> {
    use vt_record::format::Frame;
    let mut needles: Vec<String> = IDENTITY
        .iter()
        .map(|(_, l)| l.to_ascii_lowercase())
        .collect();
    for (w, public) in WINDOWED {
        let c: Vec<char> = w.chars().collect();
        needles.extend(
            c.windows(4)
                .enumerate()
                .filter(|&(i, _)| i + 4 > public)
                .map(|(_, w)| w.iter().collect::<String>()),
        );
    }
    let mut term = Terminal::new(rec.cols, rec.rows, Config::default());
    let play = |term: &mut Terminal, f: &Frame| match f {
        Frame::Output(b) => term.feed(b),
        Frame::Resize(c, r) => term.resize(*c, *r),
    };
    for (frame, f) in rec.frames.iter().enumerate() {
        play(&mut term, f);
        let mut texts = vec![
            term.title().to_string(),
            term.cwd().map(decode).unwrap_or_default(),
        ];
        screen_texts(&term, &mut texts);
        if term.dump().alt_screen {
            // The rows only a position lookup reaches are on the active
            // screen, so replay up to here on a second terminal and
            // switch it back (CAN first ends any sequence left open;
            // mode 47 switches screens and changes neither).
            let mut primary = Terminal::new(rec.cols, rec.rows, Config::default());
            for f in &rec.frames[..=frame] {
                play(&mut primary, f);
            }
            primary.feed(b"\x18\x1b[?47l");
            assert!(!primary.dump().alt_screen, "mode 47 left the alt screen");
            screen_texts(&primary, &mut texts);
        }
        for t in texts {
            let t = strip_marks(&t.to_ascii_lowercase());
            if let Some(n) = needles.iter().find(|n| t.contains(n.as_str())) {
                return Some((frame, n.clone()));
            }
        }
    }
    None
}

/// Every line of the active screen (soft wraps joined) and every link
/// target on it, pushed onto `texts`.
fn screen_texts(term: &Terminal, texts: &mut Vec<String>) {
    let mut line = String::new();
    let mut y = 0;
    while let Some(id) = term.row_id_at(y) {
        let row = term.row_text(id).expect("text of a live row");
        line.push_str(&row.text);
        if !row.soft_wrapped {
            texts.push(std::mem::take(&mut line));
        }
        for col in 0..term.size().0 {
            if let Some(link) = term.hyperlink_at(id, col) {
                texts.push(decode(&link.uri));
            }
        }
        y += 1;
    }
    texts.push(line);
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let hex = |k: usize| (b[k] as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(i + 1), hex(i + 2)) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `s` without combining marks, zero-width joiners and variation
/// selectors (what the scrubber also ignores between characters).
fn strip_marks(s: &str) -> String {
    s.chars()
        .filter(|&c| kimbo_vt::unicode::width(c) != 0 || c.is_ascii())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::replay_hit;
    use vt_record::format::{Frame, Recording};

    fn rec(bytes: &[u8]) -> Recording {
        Recording {
            cols: 80,
            rows: 24,
            frames: vec![Frame::Output(bytes.to_vec())],
        }
    }

    #[test]
    fn replay_sees_cross_punctuation_windows() {
        assert_eq!(
            replay_hit(&rec(b"/home/xrs/jzz")).map(|h| h.1),
            Some("rs/j".into())
        );
        assert_eq!(
            replay_hit(&rec(b"mail na.rz")).map(|h| h.1),
            Some("na.r".into())
        );
        // A window made only of the public `/users/` is not a hit.
        assert_eq!(replay_hit(&rec(b"/Users/someone")), None);
    }

    #[test]
    fn replay_reads_the_hidden_primary_screen() {
        let bytes = b"build by jdoe-mbp\r\n\x1b[?1049h\x1b[2Jfull screen app";
        // `jdoe` is looked for first, and is part of the host name.
        assert_eq!(replay_hit(&rec(bytes)).map(|h| h.1), Some("jdoe".into()));
        // Left open: an unterminated OSC on the alternate screen.
        let bytes = b"jdoe\r\n\x1b[?1049h\x1b]2;unterminated";
        assert_eq!(replay_hit(&rec(bytes)).map(|h| h.1), Some("jdoe".into()));
    }
}
