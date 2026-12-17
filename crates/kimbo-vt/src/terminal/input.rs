// Ported from Ghostty (MIT), src/terminal/Terminal.zig (flags),
// src/terminal/stream_terminal.zig, src/terminal/stream.zig and
// src/terminal/Screen.zig (promptClickMove) at vt-1.0.2.

//! The terminal state the input encoders read: the kitty keyboard flag
//! stack of each screen, modifyOtherKeys, the mouse tracking mode and
//! format, and XTSHIFTESCAPE; the sequences that set them; and the cursor
//! moves a click at the prompt turns into.

use crate::input::{
    KeyOptions, KittyFlags, KittySetMode, MouseFormat, MouseTracking, OptionAsAlt, PasteOptions,
};
use crate::storage::cell::SemanticContent;
use crate::storage::row::PromptKind;

use super::{Core, Mode, PromptClick, Terminal};

/// Input state that belongs to the terminal, not to a screen (Ghostty's
/// `Terminal.flags` fields of the same names).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct InputFlags {
    /// `CSI > 4 ; 2 m`; any other modify keys format clears it.
    pub(crate) modify_other_keys_2: bool,
    /// The last mouse tracking mode set (see [`MouseTracking`]).
    pub(crate) mouse_tracking: MouseTracking,
    /// The last mouse format set.
    pub(crate) mouse_format: MouseFormat,
    /// XTSHIFTESCAPE, `None` until a program sends it.
    pub(crate) mouse_shift_capture: Option<bool>,
}

/// How many cursor key presses move the cursor to a clicked cell of the
/// shell's input line (Ghostty's `PromptClickMove`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PromptClickMove {
    pub left: usize,
    pub right: usize,
}

impl PromptClickMove {
    /// No movement.
    pub const ZERO: PromptClickMove = PromptClickMove { left: 0, right: 0 };

    /// Append the cursor keys for the move: left arrows then right arrows,
    /// in the application form when DECCKM is set (as Ghostty's surface
    /// sends them).
    pub fn encode(&self, cursor_key_application: bool, out: &mut Vec<u8>) {
        let (left, right): (&[u8], &[u8]) = if cursor_key_application {
            (b"\x1bOD", b"\x1bOC")
        } else {
            (b"\x1b[D", b"\x1b[C")
        };
        for _ in 0..self.left {
            out.extend_from_slice(left);
        }
        for _ in 0..self.right {
            out.extend_from_slice(right);
        }
    }
}

impl Terminal {
    /// The kitty keyboard flags of the active screen (`CSI ? u` reports
    /// them).
    pub fn kitty_flags(&self) -> KittyFlags {
        self.core.screen.kitty_keyboard.current()
    }

    /// The terminal's part of the key encoding options (Ghostty's
    /// `Options.fromTerminal`). The app sets `macos_option_as_alt` from its
    /// settings.
    pub fn key_options(&self) -> KeyOptions {
        let modes = &self.core.modes;
        KeyOptions {
            cursor_key_application: modes.get(Mode::CursorKeys),
            keypad_key_application: modes.get(Mode::KeypadKeys),
            backarrow_key_mode: modes.get(Mode::BackarrowKeyMode),
            ignore_keypad_with_numlock: modes.get(Mode::IgnoreKeypadWithNumlock),
            alt_esc_prefix: modes.get(Mode::AltEscPrefix),
            modify_other_keys_state_2: self.core.input.modify_other_keys_2,
            kitty_flags: self.kitty_flags(),
            macos_option_as_alt: OptionAsAlt::False,
        }
    }

    /// The mouse tracking mode in effect.
    pub fn mouse_tracking(&self) -> MouseTracking {
        self.core.input.mouse_tracking
    }

    /// The mouse report format in effect.
    pub fn mouse_format(&self) -> MouseFormat {
        self.core.input.mouse_format
    }

    /// What the program asked for with XTSHIFTESCAPE: `Some(true)` for
    /// `CSI > 1 s` (Shift-clicks are the program's), `Some(false)` for
    /// `CSI > 0 s`, `None` if it never asked. See
    /// [`crate::input::MouseShiftCapture`].
    pub fn mouse_shift_capture(&self) -> Option<bool> {
        self.core.input.mouse_shift_capture
    }

    /// The paste encoding options (bracketed paste, mode 2004).
    pub fn paste_options(&self) -> PasteOptions {
        PasteOptions {
            bracketed: self.core.modes.get(Mode::BracketedPaste),
        }
    }

    /// The cursor key presses that move the cursor to active cell `(x, y)`
    /// when the user clicks there at the shell prompt (Ghostty's
    /// `promptClickMove`). Zero unless the cursor is on the shell's input
    /// and the prompt allows cursor-key moves (OSC 133 `cl=`); the move
    /// stays on one logical line (soft-wrapped rows count as one) and
    /// counts only input cells, since the shell moves only over those.
    /// Every `cl=` value uses this line move, as in Ghostty. A cell
    /// outside the active area gives zero.
    pub fn prompt_click_move(&self, x: u16, y: u16) -> PromptClickMove {
        let core = &self.core;
        if x >= core.cols() || y >= core.rows() {
            return PromptClickMove::ZERO;
        }
        let cursor = &core.screen.cursor;
        let (cx, cy) = (cursor.x, cursor.y);
        let cursor_cell_input =
            core.active_row(cy).cell(cx).semantic_content() == SemanticContent::Input;
        if cursor.semantic_content != SemanticContent::Input && !cursor_cell_input {
            return PromptClickMove::ZERO;
        }
        if !matches!(core.screen.prompt_click, PromptClick::Cl(_)) {
            return PromptClickMove::ZERO;
        }
        if (cx, cy) == (x, y) {
            return PromptClickMove::ZERO;
        }

        let is_input =
            |c: &crate::storage::cell::Cell| c.semantic_content() == SemanticContent::Input;

        // Rightwards: from after the cursor to the click, over the rows the
        // line wraps onto.
        if (cy, cx) < (y, x) {
            let mut count = 0;
            'rows: for row_y in cy..=y {
                let row = core.active_row(row_y);
                let cells = row.cells();
                let cursor_row = row_y == cy;
                if !cursor_row && row.meta().prompt != PromptKind::PromptContinuation {
                    break;
                }
                // Later rows start at their first input cell: some shells
                // indent continuation lines.
                let start = if cursor_row {
                    usize::from(cx) + 1
                } else {
                    cells.iter().position(is_input).unwrap_or(cells.len())
                };
                for (i, cell) in cells.iter().enumerate().skip(start) {
                    if !is_input(cell) {
                        continue;
                    }
                    count += 1;
                    if row_y == y && i == usize::from(x) {
                        break 'rows;
                    }
                }
                if !row.soft_wrapped() {
                    // A click past the input moves to the empty cell after
                    // it, as editors do.
                    if cursor_cell_input {
                        count += 1;
                    }
                    break;
                }
            }
            return PromptClickMove {
                left: 0,
                right: count,
            };
        }

        // Leftwards: from before the cursor back to the click, up the rows
        // the line wrapped from.
        let mut count = 0;
        'rows: for row_y in (y..=cy).rev() {
            let row = core.active_row(row_y);
            let cells = row.cells();
            let end = if row_y == cy {
                usize::from(cx)
            } else {
                cells.len()
            };
            for i in (0..end).rev() {
                if !is_input(&cells[i]) {
                    continue;
                }
                count += 1;
                if row_y == y && i == usize::from(x) {
                    break 'rows;
                }
            }
            if !row.wrap_continuation() {
                break;
            }
        }
        PromptClickMove {
            left: count,
            right: 0,
        }
    }
}

impl Core {
    /// Mouse tracking and format follow the last mode set (Ghostty's
    /// `setMode`): setting one of the tracking modes selects it, resetting
    /// any of them turns tracking off; resetting any format returns to X10.
    pub(crate) fn set_mouse_mode(&mut self, mode: Mode, enabled: bool) {
        let input = &mut self.input;
        let tracking = match mode {
            Mode::MouseEventX10 => Some(MouseTracking::X10),
            Mode::MouseEventNormal => Some(MouseTracking::Normal),
            Mode::MouseEventButton => Some(MouseTracking::Button),
            Mode::MouseEventAny => Some(MouseTracking::Any),
            _ => None,
        };
        if let Some(t) = tracking {
            input.mouse_tracking = if enabled { t } else { MouseTracking::None };
            return;
        }
        let format = match mode {
            Mode::MouseFormatUtf8 => Some(MouseFormat::Utf8),
            Mode::MouseFormatSgr => Some(MouseFormat::Sgr),
            Mode::MouseFormatUrxvt => Some(MouseFormat::Urxvt),
            Mode::MouseFormatSgrPixels => Some(MouseFormat::SgrPixels),
            _ => None,
        };
        if let Some(f) = format {
            input.mouse_format = if enabled { f } else { MouseFormat::X10 };
        }
    }

    /// `CSI ? u`: report the active screen's kitty keyboard flags.
    pub(crate) fn kitty_keyboard_query(&mut self) {
        let flags = self.screen.kitty_keyboard.current().bits();
        self.pty_out.extend_from_slice(b"\x1b[?");
        crate::input::push_decimal(&mut self.pty_out, u32::from(flags));
        self.pty_out.push(b'u');
    }

    /// `CSI > flags u`, `CSI < n u` and `CSI = flags ; mode u`, on the
    /// active screen's stack.
    pub(crate) fn kitty_keyboard_push(&mut self, flags: KittyFlags) {
        self.screen.kitty_keyboard.push(flags);
    }
    pub(crate) fn kitty_keyboard_pop(&mut self, n: u16) {
        self.screen.kitty_keyboard.pop(usize::from(n));
    }
    pub(crate) fn kitty_keyboard_set(&mut self, mode: KittySetMode, flags: KittyFlags) {
        self.screen.kitty_keyboard.set(mode, flags);
    }

    /// `CSI > Ps ; Pv m` and `CSI > Ps n`: modifyOtherKeys.
    pub(crate) fn set_modify_other_keys_2(&mut self, on: bool) {
        self.input.modify_other_keys_2 = on;
    }

    /// XTSHIFTESCAPE.
    pub(crate) fn set_mouse_shift_capture(&mut self, capture: bool) {
        self.input.mouse_shift_capture = Some(capture);
    }
}
