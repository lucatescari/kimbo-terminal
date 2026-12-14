// Ported from Ghostty (MIT), src/terminal/dcs.zig,
// src/terminal/stream_terminal.zig and src/terminal/Terminal.zig at
// vt-1.0.2.

//! DCS strings: XTGETTCAP (`DCS + q`) and DECRQSS (`DCS $ q`), answered as
//! Ghostty answers them. Every other DCS is dropped (Ghostty's tmux control
//! mode, `DCS 1000 p`, is a build option its library leaves off).
//!
//! * XTGETTCAP collects up to 1 MiB of hex-encoded, `;`-separated names
//!   (more drops the request) and answers each name it knows with
//!   `DCS 1 + r name[=value] ST`, the value hex-encoded too. Unknown names
//!   get no answer, and neither does `TN` (Ghostty answers it only when its
//!   embedder configures a terminfo name).
//! * DECRQSS takes at most two bytes and answers `DCS 1 $ r ... ST` for SGR
//!   (`m`), DECSCUSR (` q`), DECSTBM (`r`) and DECSLRM (`s`, only while
//!   mode 69 is on), else `DCS 0 $ r ST`.

use std::fmt::Write as _;

use crate::parser::Params;
use crate::storage::cell::{Color, StyleFlags, Underline};

use super::cursor::CursorStyle;
use super::modes::Mode;
use super::terminfo::CAPABILITIES;
use super::Core;

/// Ghostty's `dcs.Handler.max_bytes`.
const MAX_XTGETTCAP: usize = 1024 * 1024;

/// The DCS being received.
#[derive(Debug, Default)]
pub(crate) enum DcsState {
    /// No DCS, or one that is dropped.
    #[default]
    Ignore,
    Xtgettcap(Vec<u8>),
    Decrqss {
        data: [u8; 2],
        len: u8,
    },
}

impl Core {
    pub(crate) fn dcs_start(&mut self, _params: &Params, intermediates: &[u8], final_byte: u8) {
        self.dcs = match (intermediates, final_byte) {
            ([b'+'], b'q') => DcsState::Xtgettcap(Vec::with_capacity(128)),
            ([b'$'], b'q') => DcsState::Decrqss {
                data: [0; 2],
                len: 0,
            },
            _ => DcsState::Ignore,
        };
    }

    pub(crate) fn dcs_byte(&mut self, byte: u8) {
        match &mut self.dcs {
            DcsState::Ignore => {}
            DcsState::Xtgettcap(buf) => {
                if buf.len() >= MAX_XTGETTCAP {
                    self.dcs = DcsState::Ignore;
                } else {
                    buf.push(byte);
                }
            }
            DcsState::Decrqss { data, len } => {
                if usize::from(*len) >= data.len() {
                    self.dcs = DcsState::Ignore;
                } else {
                    data[usize::from(*len)] = byte;
                    *len += 1;
                }
            }
        }
    }

    pub(crate) fn dcs_end(&mut self) {
        match std::mem::take(&mut self.dcs) {
            DcsState::Ignore => {}
            DcsState::Xtgettcap(mut buf) => {
                buf.make_ascii_uppercase();
                for key in buf.split(|&b| b == b';') {
                    if let Some(reply) = xtgettcap_reply(key) {
                        self.pty_out.extend_from_slice(&reply);
                    }
                }
            }
            DcsState::Decrqss { data, len } => {
                let reply = self.decrqss_reply(&data[..usize::from(len)]);
                self.pty_out.extend_from_slice(reply.as_bytes());
            }
        }
    }

    /// Ghostty's `DECRQSS.encode`.
    fn decrqss_reply(&self, request: &[u8]) -> String {
        let body = match request {
            b"m" => format!("{}m", self.print_attributes()),
            b" q" => {
                let blink = self.modes.get(Mode::CursorBlinking);
                let n = match self.screen.cursor.shape {
                    CursorStyle::Block => 2 - u8::from(blink),
                    CursorStyle::Underline => 4 - u8::from(blink),
                    CursorStyle::Bar => 6 - u8::from(blink),
                };
                format!("{n} q")
            }
            b"r" => format!("{};{}r", self.region.top + 1, self.region.bottom + 1),
            b"s" if self.modes.get(Mode::EnableLeftAndRightMargin) => {
                format!("{};{}s", self.region.left + 1, self.region.right + 1)
            }
            _ => String::new(),
        };
        let valid = u8::from(!body.is_empty());
        format!("\x1bP{valid}$r{body}\x1b\\")
    }

    /// Ghostty's `printAttributes`: the pen as SGR parameters, for a
    /// DECRQSS reply. Always starts with `0`; the underline colour is not
    /// reported.
    pub(crate) fn print_attributes(&self) -> String {
        let pen = &self.screen.cursor.style;
        let mut out = String::from("0");
        let flags = [
            (pen.flags.contains(StyleFlags::BOLD), 1),
            (pen.flags.contains(StyleFlags::FAINT), 2),
            (pen.flags.contains(StyleFlags::ITALIC), 3),
            (pen.underline != Underline::None, 4),
            (pen.flags.contains(StyleFlags::OVERLINE), 53),
            (pen.flags.contains(StyleFlags::BLINK), 5),
            (pen.flags.contains(StyleFlags::INVERSE), 7),
            (pen.flags.contains(StyleFlags::INVISIBLE), 8),
            (pen.flags.contains(StyleFlags::STRIKETHROUGH), 9),
        ];
        for (on, attr) in flags {
            if !on {
                continue;
            }
            if attr == 4 && pen.underline != Underline::Single {
                let _ = write!(out, ";4:{}", underline_number(pen.underline));
            } else {
                let _ = write!(out, ";{attr}");
            }
        }
        write_color(&mut out, pen.fg, 3, 9, 38);
        write_color(&mut out, pen.bg, 4, 10, 48);
        out
    }
}

fn underline_number(u: Underline) -> u8 {
    match u {
        Underline::None => 0,
        Underline::Single => 1,
        Underline::Double => 2,
        Underline::Curly => 3,
        Underline::Dotted => 4,
        Underline::Dashed => 5,
    }
}

/// One colour of `printAttributes`: `;3N`/`;9N` (`;4N`/`;10N`) for the 16
/// base colours, `;38:5:N` for the rest of the palette, `;38:2::R:G:B` for
/// a direct colour.
fn write_color(out: &mut String, color: Color, base: u8, bright: u8, ext: u8) {
    let _ = match color {
        Color::Default => Ok(()),
        Color::Palette(i) if i < 8 => write!(out, ";{base}{i}"),
        Color::Palette(i) if i < 16 => write!(out, ";{bright}{}", i - 8),
        Color::Palette(i) => write!(out, ";{ext}:5:{i}"),
        Color::Rgb(r, g, b) => write!(out, ";{ext}:2::{r}:{g}:{b}"),
    };
}

/// The XTGETTCAP answer for one hex-encoded (uppercase) capability name,
/// or `None` if it is not one Ghostty answers.
fn xtgettcap_reply(key: &[u8]) -> Option<Vec<u8>> {
    let (name, value) = CAPABILITIES
        .iter()
        .find(|(name, _)| hex_upper(name.as_bytes()).as_bytes() == key)?;
    let mut out = format!("\x1bP1+r{}", hex_upper(name.as_bytes())).into_bytes();
    if !value.is_empty() {
        out.push(b'=');
        out.extend_from_slice(hex_upper(value).as_bytes());
    }
    out.extend_from_slice(b"\x1b\\");
    Some(out)
}

fn hex_upper(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(s, "{b:02X}");
    }
    s
}
