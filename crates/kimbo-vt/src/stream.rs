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
//! * OSC strings go through [`crate::osc::Parser`], with Ghostty's limits
//!   per command, and are run by `terminal::osc` (the colour ones by
//!   `terminal::osc_color`). A cancelled OSC (`osc_end` with 0x18 or 0x1A)
//!   is never dispatched.
//! * DCS: XTGETTCAP and DECRQSS are answered (`terminal::dcs`); other DCS
//!   strings are dropped. APC strings are dropped, except kitty graphics
//!   (`G`).

use crate::input::{KittyFlags, KittySetMode};
use crate::parser::{Params, Perform};
use crate::terminal::reports::{
    device_status_from_int, parse_xtwinops, AttributesRequest, StatusDisplay, Xtwinops,
};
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
            // ENQ answers with the answerback, empty unless the embedder
            // set one.
            0x05 => self.enquiry(),
            // NUL, SOH and STX are ignored on purpose; CAN, SUB and the
            // other C0 bytes do nothing.
            _ => {}
        }
    }

    // Not inlined into the parser's loop: the print path lives there and
    // a large dispatch beside it costs it speed.
    #[inline(never)]
    fn csi(&mut self, params: &Params, intermediates: &[u8], final_byte: u8) {
        let p = params.as_slice();
        match intermediates {
            [] => match final_byte {
                b'm' => {
                    let mut style = self.screen.cursor.style;
                    sgr::apply(&mut style, params);
                    self.screen.cursor.style = style;
                }
                _ => self.csi_plain(p, final_byte),
            },
            [b'?'] => self.csi_private(p, final_byte),
            _ => self.csi_marked(p, intermediates, final_byte),
        }
    }

    #[inline(never)]
    fn esc(&mut self, intermediates: &[u8], final_byte: u8) {
        self.esc_dispatch(intermediates, final_byte);
    }

    fn osc_start(&mut self) {
        self.osc.reset();
    }

    fn osc_put(&mut self, byte: u8) {
        self.osc.next(byte);
    }

    fn osc_put_slice(&mut self, bytes: &[u8]) {
        self.osc.next_slice(bytes);
    }

    /// An inline image waits for the app to measure it (see
    /// `Terminal::feed_pausing`).
    #[inline(always)]
    fn paused(&self) -> bool {
        self.image_hold.is_some()
    }

    /// CAN and SUB cancel the string; the OSC parser never dispatches it.
    #[inline(never)]
    fn osc_end(&mut self, terminator: u8) {
        self.osc_finish(terminator);
    }

    fn dcs_hook(&mut self, params: &Params, intermediates: &[u8], final_byte: u8) {
        self.dcs_start(params, intermediates, final_byte);
    }

    fn dcs_put(&mut self, byte: u8) {
        self.dcs_byte(byte);
    }

    fn dcs_unhook(&mut self) {
        self.dcs_end();
    }

    // APC: kitty graphics (`G`) is kept (see `terminal::kitty`); every
    // other APC (Ghostty's glyph protocol among them) is dropped, its bytes
    // never stored.
    fn apc_start(&mut self) {
        self.apc_begin();
    }

    fn apc_put(&mut self, byte: u8) {
        self.apc_bytes(&[byte]);
    }

    fn apc_put_slice(&mut self, bytes: &[u8]) {
        self.apc_bytes(bytes);
    }

    fn apc_end(&mut self) {
        self.apc_finish();
    }

    fn apc_abort(&mut self) {
        self.apc_cancel();
    }
}

impl Core {
    /// CSI sequences without a marker or intermediate byte.
    fn csi_plain(&mut self, p: &[u16], final_byte: u8) {
        match final_byte {
            b'H' | b'f' => match p {
                [] => self.set_cursor_pos(1, 1),
                [row] => self.set_cursor_pos(*row, 1),
                [row, col] => self.set_cursor_pos(*row, *col),
                _ => {}
            },
            b'J' => self.csi_erase_display(p, false),
            b'K' => self.csi_erase_line(p, false),
            // DECSTBM.
            b'r' => match p {
                [] => self.set_top_and_bottom_margin(0, 0),
                [top] => self.set_top_and_bottom_margin(*top, 0),
                [top, bottom] => self.set_top_and_bottom_margin(*top, *bottom),
                _ => {}
            },
            // DECSLRM, or save cursor (SCOSC) when it has no parameters and
            // left and right margin mode is off.
            b's' => match p {
                [] if self.modes.get(Mode::EnableLeftAndRightMargin) => {
                    self.set_left_and_right_margin(0, 0)
                }
                [] => self.save_cursor(),
                [left] => self.set_left_and_right_margin(*left, 0),
                [left, right] => self.set_left_and_right_margin(*left, *right),
                _ => {}
            },
            b'u' => self.restore_cursor(),
            b'h' | b'l' => self.csi_set_modes(p, true, final_byte == b'h'),
            // TBC: only 0 (the stop under the cursor) and 3 (all) act.
            b'g' => match p {
                [] | [0] => self.tab_clear_current(),
                [3] => self.tab_clear_all(),
                _ => {}
            },
            // Cursor tabulation control: 0 sets, 2 clears the current stop,
            // 5 clears all; `CSI ? 5 W` restores the default stops.
            b'W' => match p {
                [] | [0] => self.tab_set(),
                [2] => self.tab_clear_current(),
                [5] => self.tab_clear_all(),
                _ => {}
            },
            // DA1; the parameters are ignored.
            b'c' => self.report_device_attributes(AttributesRequest::Primary),
            b'n' => self.csi_device_status(p, false),
            // XTWINOPS: size and title reports; the rest is the
            // embedder's.
            b't' => {
                if let Some(Xtwinops::Report(style)) = parse_xtwinops(p) {
                    self.report_size(style);
                }
            }
            // One count: absent means 1, more parameters make the sequence
            // invalid.
            _ => match p {
                [] => self.csi_counted(1, final_byte),
                [n] => self.csi_counted(*n, final_byte),
                _ => {}
            },
        }
    }

    /// The plain CSI sequences that take one count.
    fn csi_counted(&mut self, n: u16, final_byte: u8) {
        match final_byte {
            // CUU, CUD, CUF and CUB (and their aliases).
            b'A' | b'k' => self.cursor_up(n),
            b'B' => self.cursor_down(n),
            b'C' => self.cursor_right(n),
            b'D' | b'j' => self.cursor_left(n),
            // CNL and CPL: move, then to the left margin.
            b'E' => {
                self.cursor_down(n);
                self.carriage_return();
            }
            b'F' => {
                self.cursor_up(n);
                self.carriage_return();
            }
            // CHA and HPA.
            b'G' | b'`' => self.set_cursor_col(n),
            // HPR, VPR and VPA.
            b'a' => self.cursor_col_relative(n),
            b'e' => self.cursor_row_relative(n),
            b'd' => self.set_cursor_row(n),
            // ICH: a zero is a one.
            b'@' => self.insert_blanks(n.max(1)),
            // IL, DL, DCH, ECH, SU, SD and REP.
            b'L' => self.insert_lines(n),
            b'M' => self.delete_lines(n),
            b'P' => self.delete_chars(n),
            b'X' => self.erase_chars(n),
            b'S' => self.scroll_up(n),
            b'T' => self.scroll_down(n),
            b'b' => self.repeat_previous(n),
            // CHT and CBT: a count of 0 moves nowhere.
            b'I' => self.tab_forward(n),
            b'Z' => self.tab_back(n),
            _ => {}
        }
    }

    /// `CSI ?` sequences.
    fn csi_private(&mut self, p: &[u16], final_byte: u8) {
        match final_byte {
            // DECSED and DECSEL, the selective forms: they spare protected
            // cells.
            b'J' => self.csi_erase_display(p, true),
            b'K' => self.csi_erase_line(p, true),
            b'u' => self.kitty_keyboard_query(),
            b'h' | b'l' => self.csi_set_modes(p, false, final_byte == b'h'),
            // XTSAVE and XTRESTORE.
            b's' => {
                for &n in p {
                    if let Some(mode) = mode_from_int(n, false) {
                        self.save_mode(mode);
                    }
                }
            }
            b'r' => {
                for &n in p {
                    if let Some(mode) = mode_from_int(n, false) {
                        self.restore_mode(mode);
                    }
                }
            }
            // Restores the default tab stops.
            b'W' => {
                if p == [5] {
                    self.tab_reset();
                }
            }
            b'n' => self.csi_device_status(p, true),
            _ => {}
        }
    }

    /// CSI sequences with any other marker or intermediate bytes.
    fn csi_marked(&mut self, p: &[u16], intermediates: &[u8], final_byte: u8) {
        match (final_byte, intermediates) {
            // DECIC and DECDC.
            (b'}', [b'\'']) => {
                if let Some(n) = count_from_one(p) {
                    self.insert_columns(n);
                }
            }
            (b'~', [b'\'']) => {
                if let Some(n) = count_from_one(p) {
                    self.delete_columns(n);
                }
            }
            // The kitty keyboard protocol: push, pop and set the
            // active screen's flags. Flags past the five defined bits drop
            // the sequence.
            (b'u', [b'>']) => {
                let flags = if let [f] = p {
                    kitty_flags(*f)
                } else {
                    Some(KittyFlags::empty())
                };
                if let Some(flags) = flags {
                    self.kitty_keyboard_push(flags);
                }
            }
            (b'u', [b'<']) => self.kitty_keyboard_pop(if let [n] = p { *n } else { 1 }),
            (b'u', [b'=']) => {
                let flags = match p.first() {
                    Some(f) => kitty_flags(*f),
                    None => Some(KittyFlags::empty()),
                };
                let mode = match p.get(1).copied().unwrap_or(1) {
                    1 => Some(KittySetMode::Set),
                    2 => Some(KittySetMode::Or),
                    3 => Some(KittySetMode::Not),
                    _ => None,
                };
                if let (Some(flags), Some(mode)) = (flags, mode) {
                    self.kitty_keyboard_set(mode, flags);
                }
            }
            // XTSHIFTESCAPE: whether Shift-clicks go to the program.
            (b's', [b'>']) => match p {
                [] | [0] => self.set_mouse_shift_capture(false),
                [1] => self.set_mouse_shift_capture(true),
                _ => {}
            },
            // DECSCA: 0 and 2 clear protection, 1 sets it.
            (b'q', [b'"']) => match p {
                [] | [0 | 2] => self.set_protected_mode(ProtectedMode::Off),
                [1] => self.set_protected_mode(ProtectedMode::Dec),
                _ => {}
            },
            // DECSTR.
            (b'p', [b'!']) => {
                if p.is_empty() {
                    self.soft_reset();
                }
            }
            // DECSCUSR.
            (b'q', [b' ']) => {
                let (shape, blinking) = match p {
                    [] | [0] => {
                        self.reset_cursor_style();
                        return;
                    }
                    [1] => (CursorStyle::Block, true),
                    [2] => (CursorStyle::Block, false),
                    [3] => (CursorStyle::Underline, true),
                    [4] => (CursorStyle::Underline, false),
                    [5] => (CursorStyle::Bar, true),
                    [6] => (CursorStyle::Bar, false),
                    _ => return,
                };
                self.cursor_by_program = true;
                self.set_cursor_style(shape, blinking);
            }
            // DA2 and DA3; the parameters are ignored.
            (b'c', [b'>']) => self.report_device_attributes(AttributesRequest::Secondary),
            (b'c', [b'=']) => self.report_device_attributes(AttributesRequest::Tertiary),
            // DECRQM: `CSI Ps $ p` and `CSI ? Ps $ p`, one parameter.
            (b'p', [b'$'] | [b'?', b'$']) => {
                if let [n] = p {
                    self.request_mode(*n, intermediates.len() == 1);
                }
            }
            // XTVERSION.
            (b'q', [b'>']) => self.report_xtversion(),
            // DECSASD: 0 is the main display, 1 the status line.
            (b'}', [b'$']) => match p {
                [0] => self.set_status_display(StatusDisplay::Main),
                [1] => self.set_status_display(StatusDisplay::StatusLine),
                _ => {}
            },
            // XTMODKEYS: only modifyOtherKeys state 2 (`4 ; 2`) changes
            // the encoding; every other valid form clears it.
            (b'm', [b'>']) => match p {
                [] => self.set_modify_other_keys_2(false),
                [0 | 1 | 2 | 4] | [0 | 1 | 2 | 4, _] => {
                    self.set_modify_other_keys_2(matches!(p, [4, 2]))
                }
                _ => {}
            },
            // Disabling a modify keys resource reverts modifyOtherKeys to
            // its default, whatever the parameters.
            (b'n', [b'>']) => self.set_modify_other_keys_2(false),
            _ => {}
        }
    }

    /// ED, or DECSED when `selective`.
    fn csi_erase_display(&mut self, p: &[u16], selective: bool) {
        match p {
            [] => self.erase_display(0, selective),
            [mode] => self.erase_display(*mode, selective),
            _ => {}
        }
    }

    /// EL, or DECSEL when `selective`.
    fn csi_erase_line(&mut self, p: &[u16], selective: bool) {
        match p {
            [] => self.erase_line(0, selective),
            [mode] => self.erase_line(*mode, selective),
            _ => {}
        }
    }

    /// SM and RM, or DECSET and DECRST unless `ansi`: every parameter is a
    /// mode.
    fn csi_set_modes(&mut self, p: &[u16], ansi: bool, on: bool) {
        for &n in p {
            if let Some(mode) = mode_from_int(n, ansi) {
                self.set_mode(mode, on);
            }
        }
    }

    /// DSR: exactly one parameter, with or without `?`.
    fn csi_device_status(&mut self, p: &[u16], private: bool) {
        if let [n] = p {
            if let Some(request) = device_status_from_int(*n, private) {
                self.device_status(request);
            }
        }
    }
}

/// The count of DECIC and DECDC: absent and zero mean 1, more parameters
/// make the sequence invalid.
fn count_from_one(p: &[u16]) -> Option<u16> {
    match p {
        [] => Some(1),
        [n] => Some((*n).max(1)),
        _ => None,
    }
}

impl Core {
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
            // DECID is DA1.
            (b'Z', []) => self.report_device_attributes(AttributesRequest::Primary),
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

/// A kitty keyboard flags parameter, `None` past the five defined bits.
fn kitty_flags(value: u16) -> Option<KittyFlags> {
    u8::try_from(value)
        .ok()
        .filter(|v| *v <= 31)
        .map(KittyFlags::from_bits_truncate)
}
