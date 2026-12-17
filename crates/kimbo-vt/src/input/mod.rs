// Ported from Ghostty (MIT), src/input/key_encode.zig, src/input/kitty.zig,
// src/input/mouse_encode.zig, src/input/paste.zig and
// src/terminal/focus.zig at vt-1.0.2.

//! Input encoding: what the app writes to the pty when the user types,
//! clicks, pastes or focuses the window.
//!
//! The encoders are pure functions of an input event, the terminal state
//! that changes the encoding and the app's options. They append to a
//! caller buffer and allocate nothing beyond its growth, so the app can
//! keep one `Vec` per pane and reuse it for every event. Translating a
//! native key or mouse event into the types here is the app's job.
//!
//! * Keys: [`encode_key`] with a [`KeyEvent`] and [`KeyOptions`]
//!   ([`crate::Terminal::key_options`] reads the terminal's part: cursor
//!   and keypad application modes, DECBKM, modes 1035 and 1036,
//!   modifyOtherKeys and the kitty keyboard flags). The legacy encoding is
//!   xterm's (PC-style function keys, `modifyOtherKeys`) plus fixterms
//!   (`CSI u` for ctrl combinations that have no C0 byte); the kitty
//!   keyboard protocol covers all five progressive enhancement flags.
//! * Mouse: [`encode_mouse`] for every tracking mode (9, 1000, 1002, 1003)
//!   and format (X10, 1005, 1006, 1015, 1016), with motion deduplication
//!   and the out-of-window rules.
//! * Paste: [`encode_paste`] (bracketed paste, mode 2004, and the bytes
//!   that are always replaced) and [`is_safe_paste_with`], Ghostty's
//!   check before a paste that could run commands.
//! * Focus: [`encode_focus`] (mode 1004).
//!
//! Ghostty builds its encoders per platform; Kimbo runs on macOS, so the
//! macOS behaviour is the only one here: Option is Alt only as
//! [`OptionAsAlt`] says, and Command never types text in the legacy
//! encoding.

mod focus;
mod key;
mod kitty;
mod mouse;
mod paste;

pub use focus::encode_focus;
pub use key::{encode_key, Key, KeyAction, KeyEvent, KeyOptions, Mods, OptionAsAlt};
pub use kitty::KittyFlags;
pub use mouse::{
    encode_mouse, CellPos, MouseAction, MouseButton, MouseEvent, MouseFormat, MouseOptions,
    MouseShiftCapture, MouseSize, MouseTracking,
};
pub use paste::{
    encode_paste, is_safe_paste, is_safe_paste_with, PasteOptions, BRACKETED_PASTE_END,
    BRACKETED_PASTE_START,
};

pub(crate) use kitty::{KittyFlagStack, KittySetMode};

/// Append the decimal digits of `n`.
pub(crate) fn push_decimal(out: &mut Vec<u8>, n: u32) {
    let mut digits = [0u8; 10];
    let mut i = digits.len();
    let mut n = n;
    loop {
        i -= 1;
        digits[i] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&digits[i..]);
}

/// Append the decimal digits of a signed `n`.
fn push_signed(out: &mut Vec<u8>, n: i32) {
    if n < 0 {
        out.push(b'-');
    }
    push_decimal(out, n.unsigned_abs());
}

/// ASCII control characters, as libc's `iscntrl`.
fn is_control(cp: u32) -> bool {
    cp < 0x20 || cp == 0x7F
}

/// A string of one control character (multi-byte strings never are).
fn is_control_text(text: &str) -> bool {
    text.len() == 1 && is_control(u32::from(text.as_bytes()[0]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_digits() {
        for (n, s) in [(0, "0"), (7, "7"), (10, "10"), (57441, "57441")] {
            let mut out = Vec::new();
            push_decimal(&mut out, n);
            assert_eq!(out, s.as_bytes());
        }
        let mut out = Vec::new();
        push_signed(&mut out, -12);
        assert_eq!(out, b"-12");
        let mut out = Vec::new();
        push_decimal(&mut out, u32::MAX);
        assert_eq!(out, b"4294967295");
    }
}
