// Ported from Ghostty (MIT), src/terminal/stream.zig at vt-1.0.2.

//! Stream dispatch: turns parser events into terminal operations.
//!
//! [`Core`] is the parser's [`Perform`] sink. The mapping follows Ghostty's
//! `stream.zig` and its terminal handler (`stream_terminal.zig`): which
//! controls do what, which parameter counts are valid, and what is ignored.
//! Sequences this engine does not implement yet are ignored, as Ghostty
//! ignores sequences it does not know.
//!
//! Parser contracts honoured here:
//!
//! * DEL (0x7F) arrives as `print('\u{7f}')`, outside the ASCII run. Ghostty
//!   prints it inside the run; both go through the same cell write, so the
//!   grid is the same.
//! * `execute` with a byte above 0x7F is an 8-bit C1 control, handled as
//!   ESC followed by `byte - 0x40`, as Ghostty's `execute` does.
//! * CAN and SUB reach `execute` when they abort a sequence; Ghostty's
//!   `execute` ignores them, and so does this one.
//! * DCS and APC payloads are not interpreted yet. OSC payloads are
//!   collected, and the colour OSCs (4, 5, 10 to 19, 104, 105, 110 to 119)
//!   are dispatched; the other OSCs wait for Task 11. A cancelled OSC
//!   (`osc_end` with 0x18 or 0x1A) is never dispatched.

use crate::parser::{Params, Perform};
use crate::terminal::{
    mode_from_int, sgr, ActiveSlot, Charset, Core, CursorStyle, Mode, ProtectedMode, Slot,
};

impl Perform for Core {
    #[inline]
    fn print(&mut self, c: char) {
        Core::print(self, c);
    }

    #[inline(always)]
    fn print_ascii_run(&mut self, run: &[u8]) {
        self.print_ascii(run);
    }

    #[inline(always)]
    fn print_chars(&mut self, chars: &[char]) {
        Core::print_chars(self, chars);
    }

    fn execute(&mut self, byte: u8) {
        if byte > 0x7F {
            self.esc_dispatch(&[], byte - 0x40);
            return;
        }
        match byte {
            0x07 => self.bell(),
            0x08 => self.backspace(),
            0x09 => self.horizontal_tab(),
            0x0A..=0x0C => self.linefeed(),
            0x0D => self.carriage_return(),
            // SO and SI: GL becomes G1 or G0.
            0x0E => self.invoke_charset(ActiveSlot::Gl, Slot::G1, false),
            0x0F => self.invoke_charset(ActiveSlot::Gl, Slot::G0, false),
            // NUL, SOH and STX are ignored on purpose; ENQ answers with
            // Ghostty's default answerback, which is empty; CAN, SUB and the
            // other C0 bytes do nothing.
            _ => {}
        }
    }

    // Not inlined into the parser's loop: the print path lives there and
    // a large dispatch beside it costs it speed.
    #[inline(never)]
    fn csi(&mut self, params: &Params, intermediates: &[u8], final_byte: u8) {
        let p = params.as_slice();
        // A single count parameter: absent means 1. More parameters make
        // the sequence invalid.
        let count = || match p {
            [] => Some(1),
            [n] => Some(*n),
            _ => None,
        };
        // Like `count`, but a zero is a one (ICH, DECIC, DECDC).
        let count1 = || count().map(|n| n.max(1));
        match (final_byte, intermediates) {
            // CUU (and its alias).
            (b'A' | b'k', []) => {
                if let Some(n) = count() {
                    self.cursor_up(n);
                }
            }
            (b'B', []) => {
                if let Some(n) = count() {
                    self.cursor_down(n);
                }
            }
            (b'C', []) => {
                if let Some(n) = count() {
                    self.cursor_right(n);
                }
            }
            (b'D' | b'j', []) => {
                if let Some(n) = count() {
                    self.cursor_left(n);
                }
            }
            // CNL and CPL: move, then to the left margin.
            (b'E', []) => {
                if let Some(n) = count() {
                    self.cursor_down(n);
                    self.carriage_return();
                }
            }
            (b'F', []) => {
                if let Some(n) = count() {
                    self.cursor_up(n);
                    self.carriage_return();
                }
            }
            // CHA and HPA.
            (b'G' | b'`', []) => {
                if let Some(n) = count() {
                    self.set_cursor_col(n);
                }
            }
            (b'H' | b'f', []) => match p {
                [] => self.set_cursor_pos(1, 1),
                [row] => self.set_cursor_pos(*row, 1),
                [row, col] => self.set_cursor_pos(*row, *col),
                _ => {}
            },
            // HPR and VPR, VPA.
            (b'a', []) => {
                if let Some(n) = count() {
                    self.cursor_col_relative(n);
                }
            }
            (b'e', []) => {
                if let Some(n) = count() {
                    self.cursor_row_relative(n);
                }
            }
            (b'd', []) => {
                if let Some(n) = count() {
                    self.set_cursor_row(n);
                }
            }
            // `CSI ? J` and `CSI ? K` are the selective forms (DECSED,
            // DECSEL): they spare protected cells.
            (b'J', [] | [b'?']) => {
                let selective = !intermediates.is_empty();
                match p {
                    [] => self.erase_display(0, selective),
                    [mode] => self.erase_display(*mode, selective),
                    _ => {}
                }
            }
            (b'K', [] | [b'?']) => {
                let selective = !intermediates.is_empty();
                match p {
                    [] => self.erase_line(0, selective),
                    [mode] => self.erase_line(*mode, selective),
                    _ => {}
                }
            }
            // ICH, IL, DL, DCH, ECH, SU, SD, REP.
            (b'@', []) => {
                if let Some(n) = count1() {
                    self.insert_blanks(n);
                }
            }
            (b'L', []) => {
                if let Some(n) = count() {
                    self.insert_lines(n);
                }
            }
            (b'M', []) => {
                if let Some(n) = count() {
                    self.delete_lines(n);
                }
            }
            (b'P', []) => {
                if let Some(n) = count() {
                    self.delete_chars(n);
                }
            }
            (b'X', []) => {
                if let Some(n) = count() {
                    self.erase_chars(n);
                }
            }
            (b'S', []) => {
                if let Some(n) = count() {
                    self.scroll_up(n);
                }
            }
            (b'T', []) => {
                if let Some(n) = count() {
                    self.scroll_down(n);
                }
            }
            (b'b', []) => {
                if let Some(n) = count() {
                    self.repeat_previous(n);
                }
            }
            // DECIC and DECDC.
            (b'}', [b'\'']) => {
                if let Some(n) = count1() {
                    self.insert_columns(n);
                }
            }
            (b'~', [b'\'']) => {
                if let Some(n) = count1() {
                    self.delete_columns(n);
                }
            }
            // DECSTBM.
            (b'r', []) => match p {
                [] => self.set_top_and_bottom_margin(0, 0),
                [top] => self.set_top_and_bottom_margin(*top, 0),
                [top, bottom] => self.set_top_and_bottom_margin(*top, *bottom),
                _ => {}
            },
            // DECSLRM, or save cursor (SCOSC) when it has no parameters and
            // left and right margin mode is off.
            (b's', []) => match p {
                [] if self.modes.get(Mode::EnableLeftAndRightMargin) => {
                    self.set_left_and_right_margin(0, 0)
                }
                [] => self.save_cursor(),
                [left] => self.set_left_and_right_margin(*left, 0),
                [left, right] => self.set_left_and_right_margin(*left, *right),
                _ => {}
            },
            (b'u', []) => self.restore_cursor(),
            // DECSCA: 0 and 2 clear protection, 1 sets it.
            (b'q', [b'"']) => match p {
                [] | [0 | 2] => self.set_protected_mode(ProtectedMode::Off),
                [1] => self.set_protected_mode(ProtectedMode::Dec),
                _ => {}
            },
            // SM, RM, DECSET and DECRST: every parameter is a mode.
            (b'h' | b'l', [] | [b'?']) => {
                let ansi = intermediates.is_empty();
                for &n in p {
                    if let Some(mode) = mode_from_int(n, ansi) {
                        self.set_mode(mode, final_byte == b'h');
                    }
                }
            }
            // XTSAVE and XTRESTORE.
            (b's', [b'?']) => {
                for &n in p {
                    if let Some(mode) = mode_from_int(n, false) {
                        self.save_mode(mode);
                    }
                }
            }
            (b'r', [b'?']) => {
                for &n in p {
                    if let Some(mode) = mode_from_int(n, false) {
                        self.restore_mode(mode);
                    }
                }
            }
            // CHT and CBT: a count of 0 moves nowhere.
            (b'I', []) => {
                if let Some(n) = count() {
                    self.tab_forward(n);
                }
            }
            (b'Z', []) => {
                if let Some(n) = count() {
                    self.tab_back(n);
                }
            }
            // TBC: only 0 (the stop under the cursor) and 3 (all) act.
            (b'g', []) => match p {
                [] | [0] => self.tab_clear_current(),
                [3] => self.tab_clear_all(),
                _ => {}
            },
            // Cursor tabulation control: 0 sets, 2 clears the current stop,
            // 5 clears all; `CSI ? 5 W` restores the default stops.
            (b'W', []) => match p {
                [] | [0] => self.tab_set(),
                [2] => self.tab_clear_current(),
                [5] => self.tab_clear_all(),
                _ => {}
            },
            (b'W', [b'?']) => {
                if p == [5] {
                    self.tab_reset();
                }
            }
            // DECSTR.
            (b'p', [b'!']) => {
                if p.is_empty() {
                    self.soft_reset();
                }
            }
            // DECSCUSR.
            (b'q', [b' ']) => {
                let (shape, blinking) = match p {
                    [] | [0] => (CursorStyle::Block, false),
                    [1] => (CursorStyle::Block, true),
                    [2] => (CursorStyle::Block, false),
                    [3] => (CursorStyle::Underline, true),
                    [4] => (CursorStyle::Underline, false),
                    [5] => (CursorStyle::Bar, true),
                    [6] => (CursorStyle::Bar, false),
                    _ => return,
                };
                self.set_cursor_style(shape, blinking);
            }
            (b'm', []) => {
                let mut style = self.screen.cursor.style;
                sgr::apply(&mut style, params);
                self.screen.cursor.style = style;
            }
            _ => {}
        }
    }

    #[inline(never)]
    fn esc(&mut self, intermediates: &[u8], final_byte: u8) {
        self.esc_dispatch(intermediates, final_byte);
    }

    fn osc_start(&mut self) {
        self.osc_buf.clear();
        self.osc_overflow = false;
    }

    fn osc_put(&mut self, byte: u8) {
        self.osc_put_slice(&[byte]);
    }

    fn osc_put_slice(&mut self, bytes: &[u8]) {
        if self.osc_overflow {
            return;
        }
        if self.osc_buf.len() + bytes.len() > OSC_BUFFER_LIMIT {
            // Too long for any OSC handled so far: drop it and stop
            // buffering, so a huge string costs no memory.
            self.osc_overflow = true;
            self.osc_buf.clear();
            return;
        }
        self.osc_buf.extend_from_slice(bytes);
    }

    #[inline(never)]
    fn osc_end(&mut self, terminator: u8) {
        // CAN and SUB cancel the string: it is never dispatched.
        let cancelled = terminator == 0x18 || terminator == 0x1A;
        if !cancelled && !self.osc_overflow {
            let payload = std::mem::take(&mut self.osc_buf);
            self.osc_dispatch(&payload, terminator);
            self.osc_buf = payload;
        }
        self.osc_buf.clear();
        self.osc_overflow = false;
    }
}

/// The most OSC payload bytes buffered: the longest colour OSC (a command
/// number of up to three digits, the `;`, and Ghostty's 2048 bytes of data).
/// Task 11 replaces this with a limit per command.
const OSC_BUFFER_LIMIT: usize = 4 + 2048;

impl Core {
    /// Run a complete OSC string: `payload` is the bytes between the
    /// introducer and the terminator, `terminator` the byte that ended it.
    fn osc_dispatch(&mut self, payload: &[u8], terminator: u8) {
        // The other OSCs (title, cwd, hyperlinks, clipboard, prompts) are
        // tried after this in Task 11.
        let _handled = self.color_osc(payload, terminator);
    }

    fn esc_dispatch(&mut self, intermediates: &[u8], final_byte: u8) {
        match (final_byte, intermediates) {
            // IND
            (b'D', []) => self.index(),
            // NEL
            (b'E', []) => {
                self.index();
                self.carriage_return();
            }
            // RI
            (b'M', []) => self.reverse_index(),
            // DECBI and DECFI
            (b'6', []) => self.back_index(),
            (b'9', []) => self.forward_index(),
            // DECSC and DECRC
            (b'7', []) => self.save_cursor(),
            (b'8', []) => self.restore_cursor(),
            // DECALN
            (b'8', [b'#']) => self.screen_alignment(),
            // SPA and EPA
            (b'V', []) => self.set_protected_mode(ProtectedMode::Iso),
            (b'W', []) => self.set_protected_mode(ProtectedMode::Off),
            // HTS
            (b'H', []) => self.tab_set(),
            // RIS
            (b'c', []) => self.full_reset(),
            // Designate G0 to G3: ASCII, British or DEC special graphics.
            (b'B' | b'A' | b'0', [slot @ (b'(' | b')' | b'*' | b'+')]) => {
                let slot = match slot {
                    b'(' => Slot::G0,
                    b')' => Slot::G1,
                    b'*' => Slot::G2,
                    _ => Slot::G3,
                };
                let set = match final_byte {
                    b'B' => Charset::Ascii,
                    b'A' => Charset::British,
                    _ => Charset::DecSpecial,
                };
                self.configure_charset(slot, set);
            }
            // SS2 and SS3 shift GL for one character; LS2 and LS3 lock it;
            // LS1R, LS2R and LS3R lock GR.
            (b'N', []) => self.invoke_charset(ActiveSlot::Gl, Slot::G2, true),
            (b'O', []) => self.invoke_charset(ActiveSlot::Gl, Slot::G3, true),
            (b'n', []) => self.invoke_charset(ActiveSlot::Gl, Slot::G2, false),
            (b'o', []) => self.invoke_charset(ActiveSlot::Gl, Slot::G3, false),
            (b'~', []) => self.invoke_charset(ActiveSlot::Gr, Slot::G1, false),
            (b'}', []) => self.invoke_charset(ActiveSlot::Gr, Slot::G2, false),
            (b'|', []) => self.invoke_charset(ActiveSlot::Gr, Slot::G3, false),
            // Application keypad mode on and off.
            (b'=', []) => self.set_mode(Mode::KeypadKeys, true),
            (b'>', []) => self.set_mode(Mode::KeypadKeys, false),
            _ => {}
        }
    }
}
