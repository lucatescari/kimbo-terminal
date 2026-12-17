// Ported from Ghostty (MIT), src/terminal/Parser.zig at vt-1.0.2.

//! The VT parser: a table-driven DEC ANSI state machine with an ASCII fast
//! path.
//!
//! [`Parser::advance`] takes raw bytes and calls a [`Perform`] sink. It does
//! what Ghostty's parser and its stream layer do together:
//!
//! * In the ground state, printable ASCII goes out as one
//!   [`Perform::print_ascii_run`] per run, C0 controls go to
//!   [`Perform::execute`], and everything else is decoded as UTF-8 with
//!   Ghostty's replacement rules: well-formed text in batches through
//!   [`Perform::print_chars`] (with any short stretch of printable ASCII
//!   between two non-ASCII characters), the rest one `char` at a time. 8-bit C1
//!   controls are not honored in ground: decoded C1 code points are dropped.
//! * Outside ground, the compile-time transition table in [`table`] drives the
//!   vt100.net state machine. Here C1 bytes do act as controls.
//! * OSC, DCS and APC payloads are streamed through callbacks and never
//!   buffered, so the parser holds no growable memory. Length caps belong to
//!   the layer above.
//!
//! The parser keeps no allocation and no global state; feeding input in any
//! chunking gives the same sequence of events (print runs may split).

pub mod table;
mod utf8;

#[cfg(test)]
mod tests;

pub use table::State;

use table::{Action, TABLE};
use utf8::Utf8Decoder;

/// Maximum number of CSI or DCS parameters. A sequence with more is dropped
/// whole. Ghostty's limit, chosen from real SGR sequences (Kakoune sends 17).
pub const MAX_PARAMS: usize = 24;

/// Maximum number of intermediate bytes kept. Further ones are discarded.
pub const MAX_INTERMEDIATES: usize = 4;

/// Parameters of a CSI or DCS sequence.
///
/// Values are `u16`, saturating at 65535. An empty parameter reads as 0 when
/// it is followed by a separator (`ESC [ ; 5 H` has params `[0, 5]`), but a
/// trailing empty parameter is not recorded (`ESC [ 5 ; H` has params `[5]`).
///
/// Each parameter is followed by a separator that is either `;` or `:`.
/// Colons make subparameter groups (`4:3`, `38:2::255:0:0`) and are only
/// delivered for CSI `m`; any other final byte with a colon is dropped by the
/// parser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Params {
    values: [u16; MAX_PARAMS],
    /// Bit `i` is set when the separator after parameter `i` is `:`.
    colon_after: u32,
    len: u8,
}

impl Default for Params {
    fn default() -> Self {
        Self::new()
    }
}

impl Params {
    pub const fn new() -> Self {
        Params {
            values: [0; MAX_PARAMS],
            colon_after: 0,
            len: 0,
        }
    }

    /// Number of parameters.
    pub fn len(&self) -> usize {
        usize::from(self.len)
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// All parameters as a flat slice, subparameters included.
    pub fn as_slice(&self) -> &[u16] {
        &self.values[..self.len()]
    }

    pub fn get(&self, index: usize) -> Option<u16> {
        self.as_slice().get(index).copied()
    }

    /// True when the separator after parameter `index` is a colon.
    pub fn is_colon_after(&self, index: usize) -> bool {
        index < MAX_PARAMS && self.colon_after >> index & 1 == 1
    }

    /// Iterate over parameter groups. A group is a parameter plus the
    /// subparameters joined to it by colons, so `38:2::1:2:3;4` yields
    /// `[38, 2, 0, 1, 2, 3]` then `[4]`. Semicolon-only input yields
    /// one-element groups.
    pub fn iter(&self) -> ParamGroups<'_> {
        ParamGroups {
            params: self,
            next: 0,
        }
    }

    fn push(&mut self, value: u16, colon: bool) {
        let i = self.len();
        self.values[i] = value;
        if colon {
            self.colon_after |= 1 << i;
        }
        self.len += 1;
    }

    fn clear(&mut self) {
        self.colon_after = 0;
        self.len = 0;
    }
}

impl<'a> IntoIterator for &'a Params {
    type Item = &'a [u16];
    type IntoIter = ParamGroups<'a>;

    fn into_iter(self) -> ParamGroups<'a> {
        self.iter()
    }
}

/// Iterator over the colon-joined groups of a [`Params`].
#[derive(Clone, Debug)]
pub struct ParamGroups<'a> {
    params: &'a Params,
    next: usize,
}

impl<'a> Iterator for ParamGroups<'a> {
    type Item = &'a [u16];

    fn next(&mut self) -> Option<&'a [u16]> {
        let len = self.params.len();
        if self.next >= len {
            return None;
        }
        let start = self.next;
        let mut end = start;
        while end + 1 < len && self.params.is_colon_after(end) {
            end += 1;
        }
        self.next = end + 1;
        Some(&self.params.values[start..=end])
    }
}

/// Receiver of parsed events. Implement the methods you care about; only
/// `print`, `execute`, `csi` and `esc` are required.
///
/// The parser is generic over the sink, so every call is statically
/// dispatched and can inline.
pub trait Perform {
    /// Print one code point decoded from UTF-8. Never a C0 or C1 control.
    /// ASCII text arrives through [`Perform::print_ascii_run`] instead, with
    /// one exception: DEL (0x7F) arrives here as `'\u{7f}'`. Well-formed
    /// text may arrive in batches through [`Perform::print_chars`].
    fn print(&mut self, c: char);

    /// Print a run of bytes that are all printable ASCII (0x20..=0x7E).
    /// Runs are as long as the input chunk allows, so a run may be split where
    /// the caller's chunks split. The default prints each byte.
    fn print_ascii_run(&mut self, run: &[u8]) {
        for &b in run {
            self.print(char::from(b));
        }
    }

    /// Print code points decoded from UTF-8, in order: the same as calling
    /// [`Perform::print`] for each. The parser hands over well-formed
    /// non-ASCII text in batches this way, with any short stretch of
    /// printable ASCII between two non-ASCII characters (such as a space
    /// between words); never controls. The default prints each one.
    fn print_chars(&mut self, chars: &[char]) {
        for &c in chars {
            self.print(c);
        }
    }

    /// Execute a control. Normally a C0 byte (0x00..=0x1F, never ESC).
    /// Outside the ground state an 8-bit C1 byte (0x80..=0x9F that is not a
    /// sequence introducer) arrives here too; it is equivalent to ESC followed
    /// by `byte - 0x40`. CAN (0x18) and SUB (0x1A) arrive here when they abort
    /// a sequence.
    fn execute(&mut self, byte: u8);

    /// A complete CSI sequence. Sequences with more than [`MAX_PARAMS`]
    /// parameters, or colons before a final byte other than `m`, are dropped
    /// and never reach here.
    fn csi(&mut self, params: &Params, intermediates: &[u8], final_byte: u8);

    /// A complete ESC sequence (not CSI, OSC, DCS or APC introducers).
    fn esc(&mut self, intermediates: &[u8], final_byte: u8);

    /// An OSC string begins. Payload bytes follow through
    /// [`Perform::osc_put`] or [`Perform::osc_put_slice`].
    fn osc_start(&mut self) {}

    /// One OSC payload byte. Bytes >= 0x20 only, including UTF-8 bytes.
    fn osc_put(&mut self, _byte: u8) {}

    /// A run of OSC payload bytes, equivalent to calling [`Perform::osc_put`]
    /// for each. Override for bulk copies; the default loops.
    fn osc_put_slice(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.osc_put(b);
        }
    }

    /// The OSC string ends. `terminator` is 0x07 (BEL) or 0x1B (the ESC of
    /// ST, `ESC \`) for a normal end, and 0x18 or 0x1A (CAN, SUB) when the
    /// string was cancelled; a cancelled string must not be dispatched.
    fn osc_end(&mut self, _terminator: u8) {}

    /// A DCS string begins. Not called when the sequence had too many
    /// parameters, in which case the whole DCS is dropped, including its
    /// `dcs_put` and `dcs_unhook` calls.
    fn dcs_hook(&mut self, _params: &Params, _intermediates: &[u8], _final_byte: u8) {}

    /// One DCS payload byte.
    fn dcs_put(&mut self, _byte: u8) {}

    /// The DCS string ends (ST, CAN, SUB, or another introducer).
    fn dcs_unhook(&mut self) {}

    /// An APC, PM or SOS string begins.
    fn apc_start(&mut self) {}

    /// One payload byte of an APC, PM or SOS string.
    fn apc_put(&mut self, _byte: u8) {}

    /// A run of APC payload bytes, equivalent to calling
    /// [`Perform::apc_put`] for each.
    fn apc_put_slice(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.apc_put(b);
        }
    }

    /// The APC string ended with ST (`ESC \` or 0x9C).
    fn apc_end(&mut self) {}

    /// The APC string was aborted (CAN, SUB or another sequence started).
    /// The payload must be discarded.
    fn apc_abort(&mut self) {}

    /// Whether [`Parser::advance_until_paused`] should stop before the next
    /// byte. Never consulted by [`Parser::advance`].
    fn paused(&self) -> bool {
        false
    }
}

/// The parser. Cheap to create, `Clone`, and holds no heap memory.
#[derive(Clone, Debug)]
pub struct Parser {
    state: State,
    intermediates: [u8; MAX_INTERMEDIATES],
    intermediates_len: u8,
    params: Params,
    /// Digits of the parameter being read.
    acc: u16,
    /// Whether any digit of the current parameter was seen.
    acc_digits: bool,
    /// A `dcs_hook` was delivered, so puts and the unhook are too.
    dcs_hooked: bool,
    utf8: Utf8Decoder,
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether `b` ends a run of printable ASCII.
#[inline(always)]
fn ends_ascii_run(b: u8) -> bool {
    b.wrapping_sub(0x20) >= 0x5F
}

/// Index of the first byte for which `stop` holds, or `bytes.len()`.
///
/// Scans 32 bytes at a time with a branch-free test the compiler turns into
/// vector instructions, then locates the byte inside the chunk.
#[inline(always)]
fn scan(bytes: &[u8], stop: impl Fn(u8) -> bool) -> usize {
    const CHUNK: usize = 32;
    let mut i = 0;
    for chunk in bytes.as_chunks::<CHUNK>().0 {
        let mut hit = false;
        for &b in chunk {
            hit |= stop(b);
        }
        if hit {
            break;
        }
        i += CHUNK;
    }
    match bytes[i..].iter().position(|&b| stop(b)) {
        Some(p) => i + p,
        None => bytes.len(),
    }
}

/// Printable ASCII bytes between two non-ASCII characters that
/// [`print_utf8`] keeps in its batch: enough for the spaces and punctuation
/// inside CJK or emoji text, short enough that ASCII text keeps its own
/// faster path.
const ASCII_IN_UTF8_RUN: usize = 4;

/// Prints the well-formed UTF-8 at the start of `bytes`, up to the next
/// ASCII byte that is not part of a short stretch of printable ASCII
/// followed by more non-ASCII text, in batches of code points, and returns
/// the bytes consumed. Stops before the first ill-formed or incomplete
/// sequence, which the incremental decoder then handles; for well-formed
/// text the two decode alike. Decoded C1 controls are dropped, as in
/// [`Parser::decode_utf8`].
// Kept out of `advance`: inlined, it costs the ASCII path about 5 %.
#[inline(never)]
fn print_utf8<P: Perform>(bytes: &[u8], sink: &mut P) -> usize {
    let mut buf = ['\0'; 64];
    let mut n = 0;
    let mut i = 0;
    loop {
        let Some((c, len)) = decode_utf8_char(&bytes[i..]) else {
            // Printable ASCII followed by another non-ASCII byte joins the
            // batch; anything else ends it.
            let rest = &bytes[i..];
            let k = rest
                .iter()
                .take(ASCII_IN_UTF8_RUN + 1)
                .position(|&b| !(0x20..=0x7E).contains(&b));
            match k {
                Some(k) if k > 0 && rest[k] >= 0x80 => {
                    for &b in &rest[..k] {
                        buf[n] = char::from(b);
                        n += 1;
                        if n == buf.len() {
                            sink.print_chars(&buf);
                            n = 0;
                        }
                    }
                    i += k;
                    continue;
                }
                _ => break,
            }
        };
        i += len;
        if !('\u{80}'..='\u{9f}').contains(&c) {
            buf[n] = c;
            n += 1;
            if n == buf.len() {
                sink.print_chars(&buf);
                n = 0;
            }
        }
    }
    if n > 0 {
        sink.print_chars(&buf[..n]);
    }
    i
}

/// The well-formed multi-byte UTF-8 character at the start of `bytes` and
/// its length, or `None` if `bytes` starts with ASCII, an ill-formed
/// sequence (overlong, surrogate, above U+10FFFF, stray continuation) or a
/// sequence cut off by the end of `bytes`. The byte ranges are those of
/// Unicode's table of well-formed UTF-8 byte sequences.
#[inline(always)]
fn decode_utf8_char(bytes: &[u8]) -> Option<(char, usize)> {
    match bytes.first_chunk::<4>() {
        Some(&w) => decode_utf8_char4(w),
        None => decode_utf8_char_short(bytes),
    }
}

/// [`decode_utf8_char`] when at least four bytes are available, without
/// a branch on the sequence length: mixed 2-, 3- and 4-byte text would
/// mispredict one on nearly every character.
#[inline(always)]
fn decode_utf8_char4(w: [u8; 4]) -> Option<(char, usize)> {
    // The continuation bytes a sequence of each length needs (10xxxxxx),
    // and the smallest code point it may encode (no overlong forms).
    const CONT_MASK: [u32; 5] = [0, 0, 0x00C0_0000, 0x00C0_C000, 0x00C0_C0C0];
    const CONT_WANT: [u32; 5] = [0, 0, 0x0080_0000, 0x0080_8000, 0x0080_8080];
    const MIN: [u32; 5] = [0, 0, 0x80, 0x800, 0x1_0000];
    let len = w[0].leading_ones() as usize;
    if !(2..=4).contains(&len) {
        return None;
    }
    if u32::from_be_bytes(w) & CONT_MASK[len] != CONT_WANT[len] {
        return None;
    }
    let cp = (((u32::from(w[0]) & (0x7F >> len)) << 18)
        | ((u32::from(w[1]) & 0x3F) << 12)
        | ((u32::from(w[2]) & 0x3F) << 6)
        | (u32::from(w[3]) & 0x3F))
        >> (6 * (4 - len));
    if cp < MIN[len] {
        return None;
    }
    // Rejects surrogates and anything above U+10FFFF.
    Some((char::from_u32(cp)?, len))
}

/// [`decode_utf8_char`] for any length of input, one byte at a time.
#[inline(always)]
fn decode_utf8_char_short(bytes: &[u8]) -> Option<(char, usize)> {
    let cont = |i: usize| match bytes.get(i) {
        Some(&b) if b & 0xC0 == 0x80 => Some(u32::from(b & 0x3F)),
        _ => None,
    };
    let in_range = |i: usize, lo: u8, hi: u8| bytes.get(i).is_some_and(|b| (lo..=hi).contains(b));
    let b0 = *bytes.first()?;
    let (cp, len) = match b0 {
        0xC2..=0xDF => ((u32::from(b0 & 0x1F) << 6) | cont(1)?, 2),
        0xE0..=0xEF => {
            let ok = match b0 {
                0xE0 => in_range(1, 0xA0, 0xBF),
                0xED => in_range(1, 0x80, 0x9F),
                _ => true,
            };
            if !ok {
                return None;
            }
            let cp = (u32::from(b0 & 0x0F) << 12) | (cont(1)? << 6) | cont(2)?;
            (cp, 3)
        }
        0xF0..=0xF4 => {
            let ok = match b0 {
                0xF0 => in_range(1, 0x90, 0xBF),
                0xF4 => in_range(1, 0x80, 0x8F),
                _ => true,
            };
            if !ok {
                return None;
            }
            let cp = (u32::from(b0 & 0x07) << 18) | (cont(1)? << 12) | (cont(2)? << 6) | cont(3)?;
            (cp, 4)
        }
        _ => return None,
    };
    Some((char::from_u32(cp)?, len))
}

impl Parser {
    pub const fn new() -> Self {
        Parser {
            state: State::Ground,
            intermediates: [0; MAX_INTERMEDIATES],
            intermediates_len: 0,
            params: Params::new(),
            acc: 0,
            acc_digits: false,
            dcs_hooked: false,
            utf8: Utf8Decoder::new(),
        }
    }

    /// The current state machine state.
    pub fn state(&self) -> State {
        self.state
    }

    /// True when the parser is between sequences and between UTF-8 code
    /// points, so a caller may safely pause or switch to other handling.
    pub fn is_ground(&self) -> bool {
        self.state == State::Ground && self.utf8.is_idle()
    }

    /// Feed bytes. The parser keeps its state between calls, so input may be
    /// split anywhere, even inside an escape sequence or a UTF-8 character.
    pub fn advance<P: Perform>(&mut self, bytes: &[u8], sink: &mut P) {
        self.advance_inner::<P, false>(bytes, sink);
    }

    /// Like [`Parser::advance`], but stops as soon as the sink reports
    /// [`Perform::paused`] after a step, and returns the bytes consumed. The
    /// parser keeps its state, so the caller feeds the rest later.
    pub fn advance_until_paused<P: Perform>(&mut self, bytes: &[u8], sink: &mut P) -> usize {
        self.advance_inner::<P, true>(bytes, sink)
    }

    // `PAUSE` is a constant so `advance` compiles without the check.
    #[inline(always)]
    fn advance_inner<P: Perform, const PAUSE: bool>(
        &mut self,
        bytes: &[u8],
        sink: &mut P,
    ) -> usize {
        let mut i = 0;
        while i < bytes.len() {
            if PAUSE && sink.paused() {
                return i;
            }
            let rest = &bytes[i..];
            i += match self.state {
                State::Ground => self.advance_ground(rest, sink),
                State::CsiParam => self.advance_csi_param(rest, sink),
                // The table sends these from csi_entry exactly as from
                // csi_param: digits and `;` to csi_param as parameters, a
                // final byte to ground with a dispatch.
                State::CsiEntry if matches!(rest[0], b'0'..=b'9' | b';' | 0x40..=0x7E) => {
                    self.state = State::CsiParam;
                    self.advance_csi_param(rest, sink)
                }
                State::OscString => self.advance_osc(rest, sink),
                State::SosPmApcString => self.advance_apc(rest, sink),
                _ => {
                    self.step(rest[0], sink);
                    1
                }
            };
        }
        i
    }

    /// Ground state: print runs, controls and UTF-8. Returns the bytes
    /// consumed, stopping early when the state changes.
    fn advance_ground<P: Perform>(&mut self, bytes: &[u8], sink: &mut P) -> usize {
        let mut i = 0;
        while i < bytes.len() {
            let b = bytes[i];

            // Mid-way through a multi-byte character.
            if !self.utf8.is_idle() {
                if self.decode_utf8(b, sink) {
                    i += 1;
                }
                continue;
            }

            match b {
                0x20..=0x7E => {
                    let n = scan(&bytes[i..], ends_ascii_run);
                    sink.print_ascii_run(&bytes[i..i + n]);
                    i += n;
                }
                0x1B => {
                    self.clear();
                    // `ESC [` goes straight to csi_entry, as the table
                    // would take it through escape.
                    if bytes.get(i + 1) == Some(&b'[') {
                        self.state = State::CsiEntry;
                        return i + 2;
                    }
                    self.state = State::Escape;
                    return i + 1;
                }
                0x7F => {
                    sink.print('\u{7f}');
                    i += 1;
                }
                0x00..=0x1F => {
                    sink.execute(b);
                    i += 1;
                }
                _ => match print_utf8(&bytes[i..], sink) {
                    0 => {
                        // Ill-formed or cut off by the chunk: the decoder
                        // consumes any byte it is idle on.
                        self.decode_utf8(b, sink);
                        i += 1;
                    }
                    n => i += n,
                },
            }
        }
        i
    }

    /// Feed one byte to the UTF-8 decoder and print what it completes.
    /// Returns whether the byte was consumed; when it was not (it broke a
    /// sequence), the caller handles it again from a clean decoder.
    #[inline]
    fn decode_utf8<P: Perform>(&mut self, b: u8, sink: &mut P) -> bool {
        let (cp, consumed) = self.utf8.next(b);
        if let Some(cp) = cp {
            // C1 controls that arrive as UTF-8 are ignored, as in xterm.
            if !(0x80..=0x9F).contains(&cp) {
                sink.print(char::from_u32(cp).unwrap_or('\u{FFFD}'));
            }
        }
        consumed
    }

    /// CSI parameter bytes. Digits, separators and the final byte are handled
    /// here without a table lookup; the rest goes through [`Parser::step`].
    fn advance_csi_param<P: Perform>(&mut self, bytes: &[u8], sink: &mut P) -> usize {
        for (i, &b) in bytes.iter().enumerate() {
            match b {
                b'0'..=b'9' => self.push_digit(b),
                b';' | b':' => self.end_param(b),
                0x40..=0x7E => {
                    self.state = State::Ground;
                    self.csi_dispatch(b, sink);
                    return i + 1;
                }
                // Everything else goes through the table. That includes CAN
                // (0x18) and SUB (0x1A), which abort the CSI and return to
                // ground. Ghostty's csi_param fast path drops to ground
                // without calling execute for them; kimbo-vt does call
                // `execute`. Ghostty's execute treats both bytes as no-ops,
                // so the grid is the same.
                _ => {
                    self.step(b, sink);
                    return i + 1;
                }
            }
        }
        bytes.len()
    }

    /// OSC payload: everything from 0x20 up is payload, handed over in one
    /// slice. The byte that stops the slice goes through the state machine.
    fn advance_osc<P: Perform>(&mut self, bytes: &[u8], sink: &mut P) -> usize {
        let n = scan(bytes, |b| b < 0x20);
        if n > 0 {
            sink.osc_put_slice(&bytes[..n]);
            return n;
        }
        self.step(bytes[0], sink);
        1
    }

    /// APC payload: everything except CAN, SUB, ESC and the high bytes (which
    /// the table treats as controls or ignores) is payload.
    fn advance_apc<P: Perform>(&mut self, bytes: &[u8], sink: &mut P) -> usize {
        let n = scan(bytes, |b| b == 0x18 || b == 0x1A || b == 0x1B || b >= 0x80);
        if n > 0 {
            sink.apc_put_slice(&bytes[..n]);
            return n;
        }
        self.step(bytes[0], sink);
        1
    }

    /// One byte through the table, outside ground. Order follows the vt100.net
    /// diagram: exit action of the old state, transition action, entry action
    /// of the new state.
    fn step<P: Perform>(&mut self, b: u8, sink: &mut P) {
        let t = TABLE[self.state as usize][b as usize];
        let next = t.state();
        let changed = next != self.state;

        if changed {
            match self.state {
                State::OscString => sink.osc_end(b),
                State::DcsPassthrough => {
                    if self.dcs_hooked {
                        self.dcs_hooked = false;
                        sink.dcs_unhook();
                    }
                }
                State::SosPmApcString => {
                    // ST is ESC \ or the 8-bit 0x9C; anything else aborts.
                    if b == 0x1B || b == 0x9C {
                        sink.apc_end();
                    } else {
                        sink.apc_abort();
                    }
                }
                _ => {}
            }
        }

        match t.action() {
            Action::None | Action::Ignore => {}
            Action::Execute => sink.execute(b),
            Action::Collect => self.collect(b),
            Action::Param => match b {
                b';' | b':' => self.end_param(b),
                _ => self.push_digit(b),
            },
            Action::EscDispatch => sink.esc(
                &self.intermediates[..usize::from(self.intermediates_len)],
                b,
            ),
            Action::CsiDispatch => self.csi_dispatch(b, sink),
            Action::Put => {
                if self.dcs_hooked {
                    sink.dcs_put(b);
                }
            }
            Action::OscPut => sink.osc_put(b),
            Action::ApcPut => sink.apc_put(b),
        }

        if changed {
            match next {
                State::Escape | State::DcsEntry | State::CsiEntry => self.clear(),
                State::OscString => sink.osc_start(),
                State::DcsPassthrough => self.dcs_hook(b, sink),
                State::SosPmApcString => sink.apc_start(),
                _ => {}
            }
        }
        self.state = next;
    }

    fn clear(&mut self) {
        self.intermediates_len = 0;
        self.params.clear();
        self.acc = 0;
        self.acc_digits = false;
    }

    #[inline]
    fn collect(&mut self, b: u8) {
        // Intermediates past the limit are dropped.
        if usize::from(self.intermediates_len) < MAX_INTERMEDIATES {
            self.intermediates[usize::from(self.intermediates_len)] = b;
            self.intermediates_len += 1;
        }
    }

    #[inline]
    fn push_digit(&mut self, b: u8) {
        self.acc = self
            .acc
            .saturating_mul(10)
            .saturating_add(u16::from(b - b'0'));
        self.acc_digits = true;
    }

    /// A `;` or `:` ends the current parameter. Past [`MAX_PARAMS`] the
    /// separator is ignored and the sequence will be dropped at dispatch.
    #[inline]
    fn end_param(&mut self, sep: u8) {
        if self.params.len() < MAX_PARAMS {
            self.params.push(self.acc, sep == b':');
            self.acc = 0;
            self.acc_digits = false;
        }
    }

    /// Finish the last parameter. False when there are too many parameters.
    fn finish_params(&mut self) -> bool {
        if self.params.len() >= MAX_PARAMS {
            return false;
        }
        if self.acc_digits {
            self.params.push(self.acc, false);
        }
        true
    }

    fn csi_dispatch<P: Perform>(&mut self, final_byte: u8, sink: &mut P) {
        if !self.finish_params() {
            return;
        }
        // Only SGR takes colon separators.
        if final_byte != b'm' && self.params.colon_after != 0 {
            return;
        }
        sink.csi(
            &self.params,
            &self.intermediates[..usize::from(self.intermediates_len)],
            final_byte,
        );
    }

    fn dcs_hook<P: Perform>(&mut self, final_byte: u8, sink: &mut P) {
        self.dcs_hooked = false;
        if !self.finish_params() {
            return;
        }
        self.dcs_hooked = true;
        sink.dcs_hook(
            &self.params,
            &self.intermediates[..usize::from(self.intermediates_len)],
            final_byte,
        );
    }
}
