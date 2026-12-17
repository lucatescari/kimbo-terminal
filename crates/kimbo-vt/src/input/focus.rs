// Ported from Ghostty (MIT), src/terminal/focus.zig at vt-1.0.2.

//! Focus reports (mode 1004).

use crate::terminal::{Mode, Modes};

/// Append the focus report (`CSI I` gained, `CSI O` lost) to `out` if the
/// program asked for focus reports (mode 1004); otherwise nothing.
pub fn encode_focus(focused: bool, modes: &Modes, out: &mut Vec<u8>) {
    if modes.get(Mode::FocusEvent) {
        out.extend_from_slice(if focused { b"\x1b[I" } else { b"\x1b[O" });
    }
}
