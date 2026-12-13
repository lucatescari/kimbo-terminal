// Ported from Ghostty (MIT), src/terminal/Screen.zig and
// src/terminal/ScreenSet.zig at vt-1.0.2.

//! A screen: the grid with its scrollback, the cursor and the state that
//! belongs to the screen rather than to the terminal. The terminal has two,
//! primary and alternate, and one is active at a time.

use crate::event::Event;
use crate::storage::cell::Style;
use crate::storage::page_list::PageList;
use crate::storage::reflow::Pin;

use super::charsets::{ActiveSlot, Charset, CharsetState, Slot};
use super::cursor::{Cursor, CursorStyle, ProtectedMode, SavedCursor, TABSTOP_INTERVAL};
use super::modes::Mode;
use super::scroll::Region;
use super::Core;

pub(crate) struct Screen {
    pub(crate) pages: PageList,
    pub(crate) cursor: Cursor,
    /// What DECSC saved. Each screen has its own.
    pub(crate) saved_cursor: Option<SavedCursor>,
    /// The most recent protection mode set (SPA or DECSCA). It is never
    /// reset to off: whether ECH and the erases respect protection depends
    /// on which mode was set last. Only a reset clears it.
    pub(crate) protected_mode: ProtectedMode,
    pub(crate) charset: CharsetState,
}

impl Screen {
    pub(crate) fn new(cols: u16, rows: u16, scrollback_lines: usize) -> Self {
        Screen {
            pages: PageList::new(cols, rows, scrollback_lines),
            cursor: Cursor::new(),
            saved_cursor: None,
            protected_mode: ProtectedMode::Off,
            charset: CharsetState::default(),
        }
    }

    /// Back to a blank screen: no content, no scrollback, the cursor at
    /// the top left with default state, nothing saved.
    pub(crate) fn reset(&mut self) {
        self.pages.reset();
        self.cursor = Cursor::new();
        self.saved_cursor = None;
        self.protected_mode = ProtectedMode::Off;
        self.charset = CharsetState::default();
    }

    /// Change the size (Ghostty's `Screen.resize`), reflowing soft-wrapped
    /// lines when `reflow` is set (see [`crate::storage::reflow`]). The
    /// cursor and the saved cursor follow the cells they were on; one that
    /// ends up in scrollback goes to the top left. A pending wrap that the
    /// resize moved away from the right edge becomes a move one cell right,
    /// so the next character lands where it would have.
    pub(crate) fn resize(&mut self, cols: u16, rows: u16, reflow: bool) {
        let top = self.pages.scrollback_rows();
        let (old_cols, old_rows) = (self.pages.cols(), self.pages.rows());
        let saved = self
            .saved_cursor
            .as_ref()
            .filter(|sc| sc.x < old_cols && sc.y < old_rows)
            .map(|sc| Pin {
                y: top + usize::from(sc.y),
                x: sc.x,
            });
        let mut pins = [
            Some(Pin {
                y: top + usize::from(self.cursor.y),
                x: self.cursor.x,
            }),
            saved,
        ];
        self.pages.resize(cols, rows, reflow, &mut pins);

        let (cols, rows) = (self.pages.cols(), self.pages.rows());
        let top = self.pages.scrollback_rows();
        let active = |pin: Option<Pin>| {
            pin.filter(|p| p.y >= top && p.y - top < usize::from(rows))
                .map(|p| (p.x, (p.y - top) as u16))
        };
        let cursor = &mut self.cursor;
        (cursor.x, cursor.y) = active(pins[0]).unwrap_or((0, 0));
        if cursor.pending_wrap && cursor.x != cols - 1 {
            cursor.pending_wrap = false;
            cursor.x += 1;
        }
        if saved.is_some() {
            let sc = self.saved_cursor.as_mut().expect("a saved cursor");
            match active(pins[1]) {
                Some((x, y)) => {
                    (sc.x, sc.y) = (x, y);
                    if sc.pending_wrap && sc.x != cols - 1 {
                        sc.pending_wrap = false;
                        sc.x += 1;
                    }
                }
                None => {
                    (sc.x, sc.y) = (0, 0);
                    sc.pending_wrap = false;
                }
            }
        }
    }
}

impl Core {
    // Character sets.

    /// Designate `set` into `slot` (`ESC ( B` and friends).
    pub(crate) fn configure_charset(&mut self, slot: Slot, set: Charset) {
        self.screen.charset.set(slot, set);
        self.update_print_path();
    }

    /// Invoke `slot` into GL or GR. A single shift (SS2, SS3) applies to
    /// the next character only and is always GL.
    pub(crate) fn invoke_charset(&mut self, active: ActiveSlot, slot: Slot, single: bool) {
        if single {
            debug_assert!(active == ActiveSlot::Gl);
            self.screen.charset.single_shift = Some(slot);
        } else {
            match active {
                ActiveSlot::Gl => self.screen.charset.gl = slot,
                ActiveSlot::Gr => self.screen.charset.gr = slot,
            }
        }
        self.update_print_path();
    }

    // Modes.

    /// Set or reset `mode` and do what that implies: what SM, RM, DECSET,
    /// DECRST and XTRESTORE do.
    pub(crate) fn set_mode(&mut self, mode: Mode, enabled: bool) {
        self.modes.set(mode, enabled);
        match mode {
            Mode::Origin => self.set_cursor_pos(1, 1),
            Mode::EnableLeftAndRightMargin => {
                if !enabled {
                    self.region.left = 0;
                    self.region.right = self.cols() - 1;
                }
            }
            Mode::AltScreenLegacy => self.switch_screen_mode(ScreenMode::M47, enabled),
            Mode::AltScreen => self.switch_screen_mode(ScreenMode::M1047, enabled),
            Mode::AltScreenSaveCursorClearEnter => {
                self.switch_screen_mode(ScreenMode::M1049, enabled)
            }
            Mode::SaveCursor => {
                if enabled {
                    self.save_cursor();
                } else {
                    self.restore_cursor();
                }
            }
            Mode::Column132 => self.deccolm(enabled),
            Mode::Insert | Mode::Wraparound => self.update_print_path(),
            _ => {}
        }
    }

    /// XTSAVE.
    pub(crate) fn save_mode(&mut self, mode: Mode) {
        self.modes.save(mode);
    }

    /// XTRESTORE: the saved value goes through [`Core::set_mode`], so a
    /// restored mode does what setting it does.
    pub(crate) fn restore_mode(&mut self, mode: Mode) {
        let value = self.modes.restore(mode);
        self.set_mode(mode, value);
    }

    // Screens.

    /// Make the alternate (`alt`) or the primary screen the active one.
    /// Nothing is cleared or copied here. Returns the cursor of the screen
    /// that was left, or `None` if `alt` was already active. The charsets
    /// come along to the new screen, as in Ghostty.
    fn switch_screen(&mut self, alt: bool) -> Option<Cursor> {
        if self.alt_active == alt {
            return None;
        }
        if self.other.is_none() {
            // Only the alternate can be missing, and only on the way in.
            self.other = Some(Screen::new(self.cols(), self.rows(), 0));
        }
        let old_cursor = self.screen.cursor.clone();
        let charset = self.screen.charset;
        std::mem::swap(
            &mut self.screen,
            self.other.as_mut().expect("the other screen exists"),
        );
        self.alt_active = alt;
        self.screen.charset = charset;
        self.update_print_path();
        self.full_damage = true;
        self.damage_cursor_y = self.screen.cursor.y;
        Some(old_cursor)
    }

    /// Switch screens the way mode 47, 1047 or 1049 does. The behaviour is
    /// xterm's (`srm_ALTBUF`, `srm_OPT_ALTBUF` and `srm_OPT_ALTBUF_CURSOR`
    /// in `charproc.c`), as in Ghostty's `switchScreenMode`.
    fn switch_screen_mode(&mut self, mode: ScreenMode, enabled: bool) {
        match mode {
            ScreenMode::M47 => {}
            // Leaving the alternate screen with 1047 clears it first.
            ScreenMode::M1047 => {
                if !enabled && self.alt_active {
                    self.erase_display(2, false);
                }
            }
            // 1049 saves the cursor on entering, even from the alternate
            // screen itself.
            ScreenMode::M1049 => {
                if enabled {
                    self.save_cursor();
                }
            }
        }

        let old_cursor = self.switch_screen(enabled);

        match mode {
            // The cursor is copied (all of it: position, pen, shape, wrap
            // state) whichever way the screens switch, but only if they did.
            ScreenMode::M47 | ScreenMode::M1047 => {
                if let Some(cursor) = old_cursor {
                    self.screen.cursor = cursor;
                }
            }
            ScreenMode::M1049 => {
                if enabled {
                    // The alternate screen starts blank, cleared with its
                    // own pen, then takes the primary cursor.
                    self.erase_display(2, false);
                    if let Some(cursor) = old_cursor {
                        self.screen.cursor = cursor;
                    }
                } else {
                    self.restore_cursor();
                }
            }
        }
    }

    /// DECCOLM (mode 3): 132 or 80 columns, only while mode 40 allows it.
    /// Resizes, clears the screen and homes the cursor.
    fn deccolm(&mut self, cols_132: bool) {
        if !self.modes.get(Mode::EnableMode3) {
            self.modes.set(Mode::Column132, false);
            return;
        }
        self.modes.set(Mode::Column132, cols_132);
        let rows = self.rows();
        self.resize(if cols_132 { 132 } else { 80 }, rows);
        self.erase_display(2, false);
        self.set_cursor_pos(1, 1);
    }

    // DECSCUSR.

    /// DECSCUSR: the cursor shape, and whether it blinks (mode 12). The
    /// default is a steady block.
    pub(crate) fn set_cursor_style(&mut self, shape: CursorStyle, blinking: bool) {
        self.modes.set(Mode::CursorBlinking, blinking);
        self.screen.cursor.shape = shape;
    }

    // Resets.

    /// RIS: back to the state of a new terminal of the same size. The
    /// alternate screen is dropped; the primary loses its content and
    /// scrollback.
    pub(crate) fn full_reset(&mut self) {
        if self.alt_active {
            self.switch_screen(false);
        }
        self.other = None;
        self.screen.reset();
        self.modes.reset();
        self.tabstops.reset(TABSTOP_INTERVAL);
        self.previous_char = None;
        self.title.clear();
        self.cwd = None;
        self.region = Region::full(self.cols(), self.rows());
        self.set_cursor_style(CursorStyle::Block, false);
        // The palette goes back to its defaults; the dynamic colours (OSC 10
        // to 12) are kept, as in Ghostty.
        self.reset_palette();
        self.update_print_path();
        self.full_damage = true;
        self.damage_cursor_y = 0;
    }

    /// DECSTR: reset what a program may have left behind, without clearing
    /// the screen or moving the cursor. Beyond what the VT510 manual lists
    /// this also resets what xterm's soft reset does: left and right
    /// margins and the cursor style.
    pub(crate) fn soft_reset(&mut self) {
        for mode in SOFT_RESET_MODES {
            self.modes.set(mode, self.modes.get_default(mode));
        }
        self.region = Region::full(self.cols(), self.rows());

        self.screen.cursor.style = Style::default();
        self.screen.cursor.protected = false;
        // xterm also forgets which protection mode was used last, so erasing
        // after a soft reset no longer skips ISO (SPA) protected cells.
        self.screen.protected_mode = ProtectedMode::Off;
        self.screen.charset = CharsetState::default();
        // A saved cursor now restores to the home position with defaults.
        self.screen.saved_cursor = None;
        self.set_cursor_style(CursorStyle::Block, false);
        // xterm resets the palette for DECSTR as well as RIS, as OSC 104
        // with no arguments would. Dynamic colours (OSC 10 to 12) are kept.
        self.reset_palette();
        self.update_print_path();
    }

    /// Put the palette back to its defaults and tell the app if a colour
    /// changed.
    fn reset_palette(&mut self) {
        if self.palette.reset_all() {
            self.events.push(Event::ColorsChanged);
        }
    }
}

/// The modes DECSTR puts back to their defaults.
const SOFT_RESET_MODES: [Mode; 10] = [
    Mode::CursorVisible,
    Mode::Insert,
    Mode::Origin,
    Mode::Wraparound,
    Mode::ReverseWrap,
    Mode::ReverseWrapExtended,
    Mode::DisableKeyboard,
    Mode::CursorKeys,
    Mode::KeypadKeys,
    Mode::EnableLeftAndRightMargin,
];

/// The three alternate screen modes, which differ in what they clear and
/// copy.
#[derive(Clone, Copy)]
enum ScreenMode {
    /// Legacy: switch screens and copy the cursor. Nothing is cleared.
    M47,
    /// Like 47, but the alternate screen is cleared when it is left.
    M1047,
    /// Save the primary cursor, enter a cleared alternate screen; on leaving
    /// restore the saved cursor.
    M1049,
}
