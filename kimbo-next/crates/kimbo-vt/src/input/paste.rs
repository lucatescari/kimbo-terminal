// Ported from Ghostty (MIT), src/input/paste.zig and src/terminal/paste.zig
// at vt-1.0.2.

//! Pasting: the bytes that are always replaced, the bracketed paste frame
//! (mode 2004) and the check for a paste that could run commands.
//!
//! Kitty clipboard paste events (mode 5522) are a later stage; until then a
//! paste is always text.

/// The start of a bracketed paste.
pub const BRACKETED_PASTE_START: &str = "\x1b[200~";
/// The end of a bracketed paste.
pub const BRACKETED_PASTE_END: &str = "\x1b[201~";

/// The state that decides how a paste is encoded
/// ([`crate::Terminal::paste_options`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PasteOptions {
    /// Mode 2004.
    pub bracketed: bool,
}

/// Append the paste of `data` to `out`: the bytes a paste may never send
/// replaced by spaces (xterm's list: NUL, BS, ENQ, EOT, ESC, DEL and the
/// tty's special characters such as ^C and ^Z), then framed with
/// [`BRACKETED_PASTE_START`] and [`BRACKETED_PASTE_END`] in bracketed mode,
/// or with each newline turned into a carriage return otherwise.
///
/// The data is not checked: call [`is_safe_paste_with`] first and ask the
/// user before a paste that fails it, as Ghostty does.
pub fn encode_paste(data: &[u8], opts: PasteOptions, out: &mut Vec<u8>) {
    if opts.bracketed {
        out.extend_from_slice(BRACKETED_PASTE_START.as_bytes());
    }
    out.reserve(data.len());
    for &b in data {
        out.push(if is_stripped(b) {
            b' '
        } else if b == b'\n' && !opts.bracketed {
            // Unbracketed, a newline is the Enter key.
            b'\r'
        } else {
            b
        });
    }
    if opts.bracketed {
        out.extend_from_slice(BRACKETED_PASTE_END.as_bytes());
    }
}

/// The control bytes a paste never sends, replaced by spaces whatever the
/// mode (xterm's `disallowedPasteControls`): ESC, so a paste cannot end
/// its own frame or send sequences, and the bytes that act on the tty
/// (^C, ^Z, ^\, ^U, ^W, ^Q, ^S and others) or erase what was typed.
fn is_stripped(b: u8) -> bool {
    matches!(
        b,
        0x00 | 0x03
            | 0x04
            | 0x05
            | 0x08
            | 0x0F
            | 0x11
            | 0x12
            | 0x13
            | 0x15
            | 0x16
            | 0x17
            | 0x1A
            | 0x1B
            | 0x1C
            | 0x7F
    )
}

/// Whether `data` is safe whatever the terminal's state: no newline, no
/// carriage return and no bracketed paste end.
pub fn is_safe_paste(data: &[u8]) -> bool {
    !data.iter().any(|&b| b == b'\r' || b == b'\n') && !contains_end_marker(data)
}

/// Whether `data` is safe to paste as it will be encoded: in bracketed
/// mode only the frame's end is unsafe (it would let the rest run as
/// typed); otherwise [`is_safe_paste`].
pub fn is_safe_paste_with(data: &[u8], opts: PasteOptions) -> bool {
    if opts.bracketed {
        !contains_end_marker(data)
    } else {
        is_safe_paste(data)
    }
}

fn contains_end_marker(data: &[u8]) -> bool {
    let end = BRACKETED_PASTE_END.as_bytes();
    data.windows(end.len()).any(|w| w == end)
}
