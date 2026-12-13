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
//! * OSC, DCS and APC payloads are not interpreted yet, so nothing is
//!   dispatched from them. A cancelled OSC (`osc_end` with 0x18 or 0x1A) must
//!   never be dispatched once OSC handling arrives.

use crate::parser::{Params, Perform};
use crate::storage::cell::{Color, Style, StyleFlags, Underline};
use crate::terminal::{
    mode_from_int, ActiveSlot, Charset, Core, CursorStyle, Mode, ProtectedMode, Slot,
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
                apply_sgr(&mut style, params);
                self.screen.cursor.style = style;
            }
            _ => {}
        }
    }

    #[inline(never)]
    fn esc(&mut self, intermediates: &[u8], final_byte: u8) {
        self.esc_dispatch(intermediates, final_byte);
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

/// Applies one SGR sequence to `style`, walking the parameters exactly as
/// Ghostty's `sgr.Parser` does: how many parameters each attribute consumes,
/// colon subparameters, and unknown attributes (skipped one parameter or one
/// colon group at a time).
fn apply_sgr(style: &mut Style, params: &Params) {
    let p = params.as_slice();
    if p.is_empty() {
        *style = Style::default();
        return;
    }
    let colon_after = |i: usize| params.is_colon_after(i);
    // Colons following parameter `i`, as Ghostty's `countColon`.
    let count_colons = |i: usize| {
        let mut n = 0;
        let mut j = i;
        while j + 1 < p.len() && colon_after(j) {
            n += 1;
            j += 1;
        }
        n
    };

    let mut i = 0;
    while i < p.len() {
        let slice = &p[i..];
        let colon = colon_after(i);
        i += 1;

        if colon && !matches!(slice[0], 4 | 38 | 48 | 58) {
            // Unknown colon group: skip its subparameters.
            while colon_after(i) {
                i += 1;
            }
            i += 1;
            continue;
        }

        let f = &mut style.flags;
        match slice[0] {
            0 => *style = Style::default(),
            1 => f.insert(StyleFlags::BOLD),
            2 => f.insert(StyleFlags::FAINT),
            3 => f.insert(StyleFlags::ITALIC),
            4 => {
                if !colon {
                    style.underline = Underline::Single;
                } else if slice.len() >= 2 {
                    if colon_after(i) {
                        // 4:x:y is not an underline style.
                        i += count_colons(i) + 1;
                    } else {
                        i += 1;
                        style.underline = match slice[1] {
                            0 => Underline::None,
                            2 => Underline::Double,
                            3 => Underline::Curly,
                            4 => Underline::Dotted,
                            5 => Underline::Dashed,
                            _ => Underline::Single,
                        };
                    }
                }
            }
            5 | 6 => f.insert(StyleFlags::BLINK),
            7 => f.insert(StyleFlags::INVERSE),
            8 => f.insert(StyleFlags::INVISIBLE),
            9 => f.insert(StyleFlags::STRIKETHROUGH),
            21 => style.underline = Underline::Double,
            22 => f.remove(StyleFlags::BOLD | StyleFlags::FAINT),
            23 => f.remove(StyleFlags::ITALIC),
            24 => style.underline = Underline::None,
            25 => f.remove(StyleFlags::BLINK),
            27 => f.remove(StyleFlags::INVERSE),
            28 => f.remove(StyleFlags::INVISIBLE),
            29 => f.remove(StyleFlags::STRIKETHROUGH),
            n @ 30..=37 => style.fg = Color::Palette((n - 30) as u8),
            39 => style.fg = Color::Default,
            n @ 40..=47 => style.bg = Color::Palette((n - 40) as u8),
            49 => style.bg = Color::Default,
            53 => f.insert(StyleFlags::OVERLINE),
            55 => f.remove(StyleFlags::OVERLINE),
            59 => style.underline_color = Color::Default,
            n @ 90..=97 => style.fg = Color::Palette((n - 82) as u8),
            n @ 100..=107 => style.bg = Color::Palette((n - 92) as u8),
            n @ (38 | 48 | 58) => {
                if let Some(color) = extended_color(slice, colon, &mut i, count_colons) {
                    match n {
                        38 => style.fg = color,
                        48 => style.bg = color,
                        _ => style.underline_color = color,
                    }
                }
            }
            _ => {}
        }
    }
}

/// The colour of a 38, 48 or 58 attribute starting at `slice[0]`, advancing
/// `i` past the parameters it uses. `None` leaves `i` past the attribute
/// alone (or past a malformed colon group), which makes it an unknown
/// attribute, as in Ghostty.
fn extended_color(
    slice: &[u16],
    colon: bool,
    i: &mut usize,
    count_colons: impl Fn(usize) -> usize,
) -> Option<Color> {
    match slice.get(1)? {
        5 if slice.len() >= 3 => {
            *i += 2;
            Some(Color::Palette(slice[2] as u8))
        }
        2 if slice.len() >= 5 => {
            let rgb = |k: usize| Color::Rgb(slice[k] as u8, slice[k + 1] as u8, slice[k + 2] as u8);
            if !colon {
                *i += 4;
                return Some(rgb(2));
            }
            match count_colons(*i) {
                3 => {
                    *i += 4;
                    Some(rgb(2))
                }
                // With a colour space id: 38:2:<id>:r:g:b.
                4 => {
                    *i += 5;
                    Some(rgb(3))
                }
                n => {
                    *i += n + 1;
                    None
                }
            }
        }
        _ => None,
    }
}
