// Ported from Ghostty (MIT), src/terminal/modes.zig at vt-1.0.2.

//! The terminal modes: ANSI modes (`CSI Pm h`) and DEC private modes
//! (`CSI ? Pm h`), their defaults, and the save and restore XTSAVE and
//! XTRESTORE do.
//!
//! Every mode Ghostty knows is here, set or not, so a program that sets one
//! reads it back with [`Modes::get`]. What a mode does lives with the
//! operation it changes (printing, cursor movement, screens). The modes
//! the input encoders read reach them through `Terminal::key_options`,
//! `Terminal::paste_options` and the mouse tracking and format, which
//! follow the last mouse mode set (see `crate::input`).

macro_rules! modes {
    ($( $name:ident = $value:literal, $ansi:literal, default $default:literal, configurable $cfg:literal; )*) => {
        /// A terminal mode.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        #[expect(clippy::enum_variant_names, reason = "the names follow Ghostty's mode names")]
        pub enum Mode {
            $( $name, )*
        }

        /// One mode's number and defaults.
        struct Entry {
            mode: Mode,
            value: u16,
            ansi: bool,
            default: bool,
            default_configurable: bool,
        }

        /// Every mode, in the order of [`Mode`].
        const ENTRIES: &[Entry] = &[
            $( Entry {
                mode: Mode::$name,
                value: $value,
                ansi: $ansi,
                default: $default,
                default_configurable: $cfg,
            }, )*
        ];

        /// The mode a number stands for, or `None` if it is unknown.
        ///
        /// ANSI and DEC private modes are numbered separately, so the same
        /// number can mean two different modes: `CSI ? 4 h` is
        /// `mode_from_int(4, false)` (slow scroll) and `CSI 4 h` is
        /// `mode_from_int(4, true)` (insert).
        pub fn mode_from_int(value: u16, ansi: bool) -> Option<Mode> {
            match (ansi, value) {
                $( ($ansi, $value) => Some(Mode::$name), )*
                _ => None,
            }
        }
    };
}

modes! {
    // ANSI.
    // KAM
    DisableKeyboard = 2, true, default false, configurable true;
    Insert = 4, true, default false, configurable true;
    // SRM
    SendReceiveMode = 12, true, default true, configurable true;
    Linefeed = 20, true, default false, configurable true;

    // DEC.
    // DECCKM
    CursorKeys = 1, false, default false, configurable true;
    Column132 = 3, false, default false, configurable false;
    SlowScroll = 4, false, default false, configurable true;
    ReverseColors = 5, false, default false, configurable true;
    Origin = 6, false, default false, configurable false;
    Wraparound = 7, false, default true, configurable true;
    Autorepeat = 8, false, default false, configurable true;
    MouseEventX10 = 9, false, default false, configurable false;
    CursorBlinking = 12, false, default false, configurable false;
    CursorVisible = 25, false, default true, configurable true;
    EnableMode3 = 40, false, default false, configurable true;
    ReverseWrap = 45, false, default false, configurable true;
    AltScreenLegacy = 47, false, default false, configurable false;
    KeypadKeys = 66, false, default false, configurable true;
    // DEC Backarrow Key Mode (DECBKM): false sends 0x7f for backspace, true
    // sends 0x08.
    BackarrowKeyMode = 67, false, default false, configurable true;
    EnableLeftAndRightMargin = 69, false, default false, configurable false;
    MouseEventNormal = 1000, false, default false, configurable false;
    MouseEventButton = 1002, false, default false, configurable false;
    MouseEventAny = 1003, false, default false, configurable false;
    FocusEvent = 1004, false, default false, configurable true;
    MouseFormatUtf8 = 1005, false, default false, configurable false;
    MouseFormatSgr = 1006, false, default false, configurable false;
    MouseAlternateScroll = 1007, false, default true, configurable true;
    MouseFormatUrxvt = 1015, false, default false, configurable false;
    MouseFormatSgrPixels = 1016, false, default false, configurable false;
    IgnoreKeypadWithNumlock = 1035, false, default true, configurable true;
    AltEscPrefix = 1036, false, default true, configurable true;
    AltSendsEscape = 1039, false, default false, configurable true;
    ReverseWrapExtended = 1045, false, default false, configurable true;
    AltScreen = 1047, false, default false, configurable false;
    SaveCursor = 1048, false, default false, configurable false;
    AltScreenSaveCursorClearEnter = 1049, false, default false, configurable false;
    BracketedPaste = 2004, false, default false, configurable true;
    SynchronizedOutput = 2026, false, default false, configurable false;
    GraphemeCluster = 2027, false, default false, configurable true;
    ReportColorScheme = 2031, false, default false, configurable true;
    ReportVisibility = 2033, false, default false, configurable false;
    InBandSizeReports = 2048, false, default false, configurable true;
    // Kitty clipboard protocol paste events.
    KittyPasteEvents = 5522, false, default false, configurable true;
}

impl Mode {
    /// The number the mode has in a control sequence.
    pub fn value(self) -> u16 {
        ENTRIES[self as usize].value
    }

    /// Whether this is an ANSI mode rather than a DEC private one.
    pub fn is_ansi(self) -> bool {
        ENTRIES[self as usize].ansi
    }

    /// The value the mode has after a reset.
    pub fn default_value(self) -> bool {
        ENTRIES[self as usize].default
    }

    /// Whether an embedder may safely configure this bit as reset policy.
    /// Modes that perform a transition or mirror more terminal state must
    /// use their own configuration instead.
    pub fn default_configurable(self) -> bool {
        ENTRIES[self as usize].default_configurable
    }

    #[inline(always)]
    const fn bit(self) -> u64 {
        1 << (self as u8)
    }
}

/// The bits of every mode at its default.
const DEFAULTS: u64 = {
    let mut bits = 0;
    let mut i = 0;
    while i < ENTRIES.len() {
        if ENTRIES[i].default {
            bits |= ENTRIES[i].mode.bit();
        }
        i += 1;
    }
    bits
};

// One bit per mode, in a u64.
const _: () = assert!(ENTRIES.len() <= 64);

/// The values of all modes. The terminal sets them through
/// [`crate::terminal::Core`], which also does what each mode does.
#[derive(Clone, Debug)]
pub struct Modes {
    values: u64,
    /// The values XTSAVE stored. Each mode is saved once: saving again
    /// overwrites, and restoring does not clear it.
    saved: u64,
    /// What a reset sets the modes to.
    default: u64,
}

impl Default for Modes {
    fn default() -> Self {
        Modes {
            values: DEFAULTS,
            saved: DEFAULTS,
            default: DEFAULTS,
        }
    }
}

impl Modes {
    #[inline(always)]
    pub fn get(&self, mode: Mode) -> bool {
        self.values & mode.bit() != 0
    }

    /// Whether `mode` is set after a reset.
    pub fn get_default(&self, mode: Mode) -> bool {
        self.default & mode.bit() != 0
    }

    #[inline(always)]
    pub(crate) fn set(&mut self, mode: Mode, value: bool) {
        set_bit(&mut self.values, mode, value);
    }

    /// Set the value `mode` has now and after a reset (Ghostty's
    /// `default_modes`, which its configuration fills in).
    pub(crate) fn set_default(&mut self, mode: Mode, value: bool) {
        set_bit(&mut self.values, mode, value);
        set_bit(&mut self.default, mode, value);
    }

    /// Back to the defaults, forgetting what was saved.
    pub(crate) fn reset(&mut self) {
        self.values = self.default;
        self.saved = DEFAULTS;
    }

    /// XTSAVE: remember the value of `mode`.
    pub(crate) fn save(&mut self, mode: Mode) {
        let value = self.get(mode);
        set_bit(&mut self.saved, mode, value);
    }

    /// XTRESTORE: set `mode` to the saved value and return it. Without a
    /// save this is the built-in default, not one set through `set_default`.
    pub(crate) fn restore(&mut self, mode: Mode) -> bool {
        let value = self.saved & mode.bit() != 0;
        self.set(mode, value);
        value
    }
}

#[inline(always)]
fn set_bit(bits: &mut u64, mode: Mode, value: bool) {
    if value {
        *bits |= mode.bit();
    } else {
        *bits &= !mode.bit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ghostty: modes.zig "modeFromInt" (the test of that function).
    #[test]
    fn mode_from_int_known_and_unknown() {
        assert_eq!(mode_from_int(4, true), Some(Mode::Insert));
        assert_eq!(mode_from_int(9, true), None);
        assert_eq!(mode_from_int(9, false), Some(Mode::MouseEventX10));
        assert_eq!(mode_from_int(14, true), None);

        // Numbers too large for Ghostty's 15-bit tag must not be mistaken
        // for an ANSI mode.
        assert_eq!(mode_from_int(4 | 0x8000, false), None);
        assert_eq!(mode_from_int(u16::MAX, true), None);
    }

    // Ghostty: modes.zig "modeFromInt matches entries exhaustively".
    #[test]
    fn mode_from_int_matches_entries_exhaustively() {
        // Compare every possible input against a plain scan of the entries.
        for ansi in [false, true] {
            for v in 0..=u16::MAX {
                let expected = ENTRIES
                    .iter()
                    .find(|e| e.value == v && e.ansi == ansi)
                    .map(|e| e.mode);
                assert_eq!(mode_from_int(v, ansi), expected, "mode {v} ansi {ansi}");
            }
        }
    }

    // Ghostty: modes.zig "order": the entries line up with the enum.
    #[test]
    fn entries_follow_the_enum_order() {
        for (i, e) in ENTRIES.iter().enumerate() {
            assert_eq!(e.mode as usize, i);
            assert_eq!(mode_from_int(e.value, e.ansi), Some(e.mode));
        }
    }

    // Ghostty: modes.zig "ModeState".
    #[test]
    fn mode_state() {
        let mut state = Modes::default();

        // Normal set/get.
        assert!(!state.get(Mode::CursorKeys));
        state.set(Mode::CursorKeys, true);
        assert!(state.get(Mode::CursorKeys));

        // Save/restore.
        state.save(Mode::CursorKeys);
        state.set(Mode::CursorKeys, false);
        assert!(!state.get(Mode::CursorKeys));
        assert!(state.restore(Mode::CursorKeys));
        assert!(state.get(Mode::CursorKeys));
    }

    // Ghostty: modes.zig "ModeState set default updates current and reset
    // value".
    #[test]
    fn set_default_updates_current_and_reset_value() {
        let mut state = Modes::default();

        state.set_default(Mode::GraphemeCluster, true);
        assert!(state.get(Mode::GraphemeCluster));
        assert!(state.get_default(Mode::GraphemeCluster));

        state.set(Mode::GraphemeCluster, false);
        assert!(!state.get(Mode::GraphemeCluster));
        assert!(state.get_default(Mode::GraphemeCluster));

        state.set_default(Mode::GraphemeCluster, true);
        assert!(state.get(Mode::GraphemeCluster));

        state.set(Mode::GraphemeCluster, false);
        state.reset();
        assert!(state.get(Mode::GraphemeCluster));
    }

    // Ghostty: modes.zig "default configurable modes".
    #[test]
    fn default_configurable_modes() {
        assert!(Mode::GraphemeCluster.default_configurable());
        assert!(Mode::Wraparound.default_configurable());
        assert!(!Mode::AltScreen.default_configurable());
        assert!(!Mode::CursorBlinking.default_configurable());
    }

    #[test]
    fn defaults_are_the_entries_defaults() {
        let state = Modes::default();
        for e in ENTRIES {
            assert_eq!(state.get(e.mode), e.default, "{:?}", e.mode);
        }
        assert!(state.get(Mode::Wraparound));
        assert!(state.get(Mode::CursorVisible));
        assert!(!state.get(Mode::Origin));
    }

    #[test]
    fn restore_without_a_save_is_the_default() {
        let mut state = Modes::default();
        state.set(Mode::Wraparound, false);
        assert!(state.restore(Mode::Wraparound), "wraparound defaults on");
        state.set(Mode::BracketedPaste, true);
        assert!(!state.restore(Mode::BracketedPaste));
    }

    #[test]
    fn reset_forgets_saves() {
        let mut state = Modes::default();
        state.set(Mode::BracketedPaste, true);
        state.save(Mode::BracketedPaste);
        state.reset();
        assert!(!state.get(Mode::BracketedPaste));
        assert!(!state.restore(Mode::BracketedPaste));
    }

    #[test]
    fn numbers_and_names_of_the_modes() {
        assert_eq!(Mode::Insert.value(), 4);
        assert!(Mode::Insert.is_ansi());
        assert_eq!(Mode::AltScreenSaveCursorClearEnter.value(), 1049);
        assert!(!Mode::AltScreenSaveCursorClearEnter.is_ansi());
    }
}
