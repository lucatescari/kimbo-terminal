// Ported from Ghostty (MIT), src/input/key.zig, src/input/key_mods.zig,
// src/input/function_keys.zig and src/input/key_encode.zig at vt-1.0.2.

//! Key events and their encoding: the legacy encoding (xterm's PC-style
//! function keys and `modifyOtherKeys`, fixterms `CSI u` for ctrl
//! combinations without a C0 byte) and the dispatch to the kitty keyboard
//! protocol (`super::kitty`).

use super::kitty::{self, KittyFlags, KittyMods, KittySequence, SeqEvent};
use super::{is_control, is_control_text, push_decimal};

/// A physical key, independent of the keyboard layout (W3C `code` values,
/// in Ghostty's order). The text the key produces in the current layout
/// is the event's [`KeyEvent::text`]; the key itself says which key was
/// pressed: `KeyA` is the key labelled A on a US keyboard and ф on a
/// Russian one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Key {
    #[default]
    Unidentified,
    Backquote,
    Backslash,
    BracketLeft,
    BracketRight,
    Comma,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Equal,
    IntlBackslash,
    IntlRo,
    IntlYen,
    KeyA,
    KeyB,
    KeyC,
    KeyD,
    KeyE,
    KeyF,
    KeyG,
    KeyH,
    KeyI,
    KeyJ,
    KeyK,
    KeyL,
    KeyM,
    KeyN,
    KeyO,
    KeyP,
    KeyQ,
    KeyR,
    KeyS,
    KeyT,
    KeyU,
    KeyV,
    KeyW,
    KeyX,
    KeyY,
    KeyZ,
    Minus,
    Period,
    Quote,
    Semicolon,
    Slash,
    AltLeft,
    AltRight,
    Backspace,
    CapsLock,
    ContextMenu,
    ControlLeft,
    ControlRight,
    Enter,
    MetaLeft,
    MetaRight,
    ShiftLeft,
    ShiftRight,
    Space,
    Tab,
    Convert,
    KanaMode,
    NonConvert,
    Delete,
    End,
    Help,
    Home,
    Insert,
    PageDown,
    PageUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    NumLock,
    Numpad0,
    Numpad1,
    Numpad2,
    Numpad3,
    Numpad4,
    Numpad5,
    Numpad6,
    Numpad7,
    Numpad8,
    Numpad9,
    NumpadAdd,
    NumpadBackspace,
    NumpadClear,
    NumpadClearEntry,
    NumpadComma,
    NumpadDecimal,
    NumpadDivide,
    NumpadEnter,
    NumpadEqual,
    NumpadMemoryAdd,
    NumpadMemoryClear,
    NumpadMemoryRecall,
    NumpadMemoryStore,
    NumpadMemorySubtract,
    NumpadMultiply,
    NumpadParenLeft,
    NumpadParenRight,
    NumpadSubtract,
    NumpadSeparator,
    NumpadUp,
    NumpadDown,
    NumpadRight,
    NumpadLeft,
    NumpadBegin,
    NumpadHome,
    NumpadEnd,
    NumpadInsert,
    NumpadDelete,
    NumpadPageUp,
    NumpadPageDown,
    Escape,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    F13,
    F14,
    F15,
    F16,
    F17,
    F18,
    F19,
    F20,
    F21,
    F22,
    F23,
    F24,
    F25,
    Fn,
    FnLock,
    PrintScreen,
    ScrollLock,
    Pause,
    BrowserBack,
    BrowserFavorites,
    BrowserForward,
    BrowserHome,
    BrowserRefresh,
    BrowserSearch,
    BrowserStop,
    Eject,
    LaunchApp1,
    LaunchApp2,
    LaunchMail,
    MediaPlayPause,
    MediaSelect,
    MediaStop,
    MediaTrackNext,
    MediaTrackPrevious,
    Power,
    Sleep,
    AudioVolumeDown,
    AudioVolumeMute,
    AudioVolumeUp,
    WakeUp,
    Copy,
    Cut,
    Paste,
}

impl Key {
    /// Every key, in order.
    pub const ALL: [Key; 176] = [
        Key::Unidentified,
        Key::Backquote,
        Key::Backslash,
        Key::BracketLeft,
        Key::BracketRight,
        Key::Comma,
        Key::Digit0,
        Key::Digit1,
        Key::Digit2,
        Key::Digit3,
        Key::Digit4,
        Key::Digit5,
        Key::Digit6,
        Key::Digit7,
        Key::Digit8,
        Key::Digit9,
        Key::Equal,
        Key::IntlBackslash,
        Key::IntlRo,
        Key::IntlYen,
        Key::KeyA,
        Key::KeyB,
        Key::KeyC,
        Key::KeyD,
        Key::KeyE,
        Key::KeyF,
        Key::KeyG,
        Key::KeyH,
        Key::KeyI,
        Key::KeyJ,
        Key::KeyK,
        Key::KeyL,
        Key::KeyM,
        Key::KeyN,
        Key::KeyO,
        Key::KeyP,
        Key::KeyQ,
        Key::KeyR,
        Key::KeyS,
        Key::KeyT,
        Key::KeyU,
        Key::KeyV,
        Key::KeyW,
        Key::KeyX,
        Key::KeyY,
        Key::KeyZ,
        Key::Minus,
        Key::Period,
        Key::Quote,
        Key::Semicolon,
        Key::Slash,
        Key::AltLeft,
        Key::AltRight,
        Key::Backspace,
        Key::CapsLock,
        Key::ContextMenu,
        Key::ControlLeft,
        Key::ControlRight,
        Key::Enter,
        Key::MetaLeft,
        Key::MetaRight,
        Key::ShiftLeft,
        Key::ShiftRight,
        Key::Space,
        Key::Tab,
        Key::Convert,
        Key::KanaMode,
        Key::NonConvert,
        Key::Delete,
        Key::End,
        Key::Help,
        Key::Home,
        Key::Insert,
        Key::PageDown,
        Key::PageUp,
        Key::ArrowDown,
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::ArrowUp,
        Key::NumLock,
        Key::Numpad0,
        Key::Numpad1,
        Key::Numpad2,
        Key::Numpad3,
        Key::Numpad4,
        Key::Numpad5,
        Key::Numpad6,
        Key::Numpad7,
        Key::Numpad8,
        Key::Numpad9,
        Key::NumpadAdd,
        Key::NumpadBackspace,
        Key::NumpadClear,
        Key::NumpadClearEntry,
        Key::NumpadComma,
        Key::NumpadDecimal,
        Key::NumpadDivide,
        Key::NumpadEnter,
        Key::NumpadEqual,
        Key::NumpadMemoryAdd,
        Key::NumpadMemoryClear,
        Key::NumpadMemoryRecall,
        Key::NumpadMemoryStore,
        Key::NumpadMemorySubtract,
        Key::NumpadMultiply,
        Key::NumpadParenLeft,
        Key::NumpadParenRight,
        Key::NumpadSubtract,
        Key::NumpadSeparator,
        Key::NumpadUp,
        Key::NumpadDown,
        Key::NumpadRight,
        Key::NumpadLeft,
        Key::NumpadBegin,
        Key::NumpadHome,
        Key::NumpadEnd,
        Key::NumpadInsert,
        Key::NumpadDelete,
        Key::NumpadPageUp,
        Key::NumpadPageDown,
        Key::Escape,
        Key::F1,
        Key::F2,
        Key::F3,
        Key::F4,
        Key::F5,
        Key::F6,
        Key::F7,
        Key::F8,
        Key::F9,
        Key::F10,
        Key::F11,
        Key::F12,
        Key::F13,
        Key::F14,
        Key::F15,
        Key::F16,
        Key::F17,
        Key::F18,
        Key::F19,
        Key::F20,
        Key::F21,
        Key::F22,
        Key::F23,
        Key::F24,
        Key::F25,
        Key::Fn,
        Key::FnLock,
        Key::PrintScreen,
        Key::ScrollLock,
        Key::Pause,
        Key::BrowserBack,
        Key::BrowserFavorites,
        Key::BrowserForward,
        Key::BrowserHome,
        Key::BrowserRefresh,
        Key::BrowserSearch,
        Key::BrowserStop,
        Key::Eject,
        Key::LaunchApp1,
        Key::LaunchApp2,
        Key::LaunchMail,
        Key::MediaPlayPause,
        Key::MediaSelect,
        Key::MediaStop,
        Key::MediaTrackNext,
        Key::MediaTrackPrevious,
        Key::Power,
        Key::Sleep,
        Key::AudioVolumeDown,
        Key::AudioVolumeMute,
        Key::AudioVolumeUp,
        Key::WakeUp,
        Key::Copy,
        Key::Cut,
        Key::Paste,
    ];

    /// The character the key types on a US layout without modifiers, for
    /// the keys that type one (Ghostty's `codepoint`): letters, digits,
    /// punctuation, space, tab and the keypad's digits and operators.
    pub fn codepoint(self) -> Option<char> {
        use Key::*;
        Some(match self {
            KeyA => 'a',
            KeyB => 'b',
            KeyC => 'c',
            KeyD => 'd',
            KeyE => 'e',
            KeyF => 'f',
            KeyG => 'g',
            KeyH => 'h',
            KeyI => 'i',
            KeyJ => 'j',
            KeyK => 'k',
            KeyL => 'l',
            KeyM => 'm',
            KeyN => 'n',
            KeyO => 'o',
            KeyP => 'p',
            KeyQ => 'q',
            KeyR => 'r',
            KeyS => 's',
            KeyT => 't',
            KeyU => 'u',
            KeyV => 'v',
            KeyW => 'w',
            KeyX => 'x',
            KeyY => 'y',
            KeyZ => 'z',
            Digit0 | Numpad0 => '0',
            Digit1 | Numpad1 => '1',
            Digit2 | Numpad2 => '2',
            Digit3 | Numpad3 => '3',
            Digit4 | Numpad4 => '4',
            Digit5 | Numpad5 => '5',
            Digit6 | Numpad6 => '6',
            Digit7 | Numpad7 => '7',
            Digit8 | Numpad8 => '8',
            Digit9 | Numpad9 => '9',
            Semicolon => ';',
            Space => ' ',
            Quote => '\'',
            Comma => ',',
            Backquote => '`',
            Period | NumpadDecimal => '.',
            Slash | NumpadDivide => '/',
            Minus | NumpadSubtract => '-',
            Equal | NumpadEqual => '=',
            BracketLeft => '[',
            BracketRight => ']',
            Backslash => '\\',
            Tab => '\t',
            NumpadMultiply => '*',
            NumpadAdd => '+',
            _ => return None,
        })
    }

    /// Whether this is one of the eight modifier keys.
    pub fn is_modifier(self) -> bool {
        matches!(
            self,
            Key::ShiftLeft
                | Key::ShiftRight
                | Key::ControlLeft
                | Key::ControlRight
                | Key::AltLeft
                | Key::AltRight
                | Key::MetaLeft
                | Key::MetaRight
        )
    }

    /// Whether this is a keypad key.
    pub fn is_keypad(self) -> bool {
        (Key::Numpad0 as u8..=Key::NumpadPageDown as u8).contains(&(self as u8))
    }
}

bitflags::bitflags! {
    /// Modifier keys and lock states. The `*_RIGHT` bits say which side's
    /// key is down; they mean something only with the modifier's own bit
    /// set (Ghostty's `Mods.sides`; left when clear). The bit values are
    /// Ghostty's.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Mods: u16 {
        const SHIFT = 1;
        const CTRL = 2;
        const ALT = 4;
        /// Command on macOS.
        const SUPER = 8;
        const CAPS_LOCK = 16;
        const NUM_LOCK = 32;
        const SHIFT_RIGHT = 64;
        const CTRL_RIGHT = 128;
        const ALT_RIGHT = 256;
        const SUPER_RIGHT = 512;
    }
}

impl Mods {
    /// Shift, ctrl, alt and super only: no locks, no sides (Ghostty's
    /// `binding`).
    pub fn binding(self) -> Mods {
        self & (Mods::SHIFT | Mods::CTRL | Mods::ALT | Mods::SUPER)
    }
}

/// What happened to the key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyAction {
    #[default]
    Press,
    Repeat,
    Release,
}

/// Whether the macOS Option key acts as Alt (Meta) for the terminal
/// (Ghostty's `macos-option-as-alt`).
///
/// With [`OptionAsAlt::False`] Option is the macOS character key: the app
/// sends the text the layout produced (Option+e is a dead key, Option+w is
/// "∑") and the encoder sends that text as typed. With `True` Option is
/// Alt: Option+w sends `ESC w` (with mode 1036 on, the default), and in the
/// kitty protocol and `modifyOtherKeys` it counts as the alt modifier.
/// `Left` and `Right` make only that side's Option key Alt, which needs the
/// app to set [`Mods::ALT_RIGHT`] for the right key.
///
/// Kimbo today (xterm.js with its default `macOptionIsMeta: false`) behaves
/// as `False`; a setting for this maps one to one onto this option.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OptionAsAlt {
    #[default]
    False,
    True,
    Left,
    Right,
}

/// A key event, as the app translates it from the native one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyEvent<'a> {
    pub action: KeyAction,
    /// The physical key.
    pub key: Key,
    /// The modifiers held.
    pub mods: Mods,
    /// The modifiers the layout used up to produce [`KeyEvent::text`]
    /// (shift for "A", Option for "∑"); meaningless without text.
    pub consumed_mods: Mods,
    /// The key is part of a dead key or IME composition that has not
    /// finished. No text is sent while composing.
    pub composing: bool,
    /// The text the key produced in the current layout, before any ctrl
    /// translation, or empty. While composing it is the preedit text.
    pub text: &'a str,
    /// The character the key produces with no modifiers in the current
    /// layout ('a' for shift+a, 'ф' on a Russian layout).
    pub unshifted: Option<char>,
}

impl KeyEvent<'_> {
    /// The modifiers that still count after the layout used some for the
    /// text (Ghostty's `effectiveMods`).
    pub fn effective_mods(&self) -> Mods {
        if self.text.is_empty() {
            self.mods
        } else {
            self.mods - self.consumed_mods
        }
    }
}

/// The state that decides how keys are encoded: the terminal's part comes
/// from [`crate::Terminal::key_options`], `macos_option_as_alt` from the
/// app's settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyOptions {
    /// DECCKM (mode 1).
    pub cursor_key_application: bool,
    /// DECKPAM (mode 66).
    pub keypad_key_application: bool,
    /// DECBKM (mode 67): backspace sends BS instead of DEL.
    pub backarrow_key_mode: bool,
    /// Mode 1035.
    pub ignore_keypad_with_numlock: bool,
    /// Mode 1036: Alt prefixes ESC.
    pub alt_esc_prefix: bool,
    /// xterm `modifyOtherKeys` state 2 (`CSI > 4 ; 2 m`).
    pub modify_other_keys_state_2: bool,
    /// The kitty keyboard flags of the active screen.
    pub kitty_flags: KittyFlags,
    pub macos_option_as_alt: OptionAsAlt,
}

/// Append the bytes for `event` to `out`. Many events send nothing (a
/// release in the legacy encoding, a modifier key alone, a key while
/// composing). The kitty keyboard protocol is used whenever any kitty flag
/// is set.
pub fn encode_key(event: &KeyEvent<'_>, opts: &KeyOptions, out: &mut Vec<u8>) {
    if opts.kitty_flags.is_empty() {
        legacy(event, opts, out);
    } else {
        kitty(event, opts, out);
    }
}

/// Whether Option acts as Alt for this event (the side of the Option key
/// matters for `Left` and `Right`).
fn option_is_alt(opt: OptionAsAlt, mods: Mods) -> bool {
    let right = mods.contains(Mods::ALT_RIGHT);
    match opt {
        OptionAsAlt::False => false,
        OptionAsAlt::True => true,
        OptionAsAlt::Left => !right,
        OptionAsAlt::Right => right,
    }
}

/// The kitty keyboard protocol.
fn kitty(event: &KeyEvent<'_>, opts: &KeyOptions, out: &mut Vec<u8>) {
    let flags = opts.kitty_flags;
    let report_all = flags.contains(KittyFlags::REPORT_ALL);

    // Releases only with "report events"; Enter, Tab and Backspace
    // releases only with "report all" too.
    if event.action == KeyAction::Release {
        if !flags.contains(KittyFlags::REPORT_EVENTS) {
            return;
        }
        if !report_all && matches!(event.key, Key::Enter | Key::Backspace | Key::Tab) {
            return;
        }
    }

    let all_mods = event.mods;
    let binding_mods = event.effective_mods().binding();
    let text = event.text;

    // The functional key, or the key's unshifted character.
    let entry = kitty::entry(event.key).or_else(|| {
        event.unshifted.map(|c| kitty::Entry {
            key: event.key,
            code: u32::from(c),
            final_byte: b'u',
            modifier: false,
        })
    });

    if event.composing {
        // While composing only modifier keys are sent.
        if !entry.is_some_and(|e| e.modifier) {
            return;
        }
    } else {
        // An IME commit still sends Enter: with text it is the text.
        if !text.is_empty()
            && matches!(event.key, Key::Enter | Key::Backspace)
            && !is_control_text(text)
        {
            if event.key == Key::Enter {
                out.extend_from_slice(text.as_bytes());
            }
            return;
        }

        if !report_all {
            // Enter, Tab and Backspace keep their legacy bytes so a shell
            // stays usable after a program left the protocol on.
            if binding_mods.is_empty() {
                match event.key {
                    Key::Enter => return out.push(b'\r'),
                    Key::Tab => return out.push(b'\t'),
                    Key::Backspace => return out.push(0x7F),
                    _ => {}
                }
            }
            // Unmodified printable text goes as is.
            if !text.is_empty()
                && binding_mods.is_empty()
                && event.action != KeyAction::Release
                && !text.chars().any(|c| is_control(u32::from(c)))
            {
                out.extend_from_slice(text.as_bytes());
                return;
            }
        }
    }

    let Some(entry) = entry else {
        // No key to report: composed or IME text is sent as text (never
        // on release).
        if event.action != KeyAction::Release {
            out.extend_from_slice(text.as_bytes());
        }
        return;
    };

    // A modifier key alone is reported only with "report all".
    if entry.modifier && !report_all {
        return;
    }

    let mut seq = KittySequence {
        key: entry.code,
        final_byte: entry.final_byte,
        mods: KittyMods::from_input(event.action, event.key, all_mods),
        ..KittySequence::default()
    };

    if flags.contains(KittyFlags::REPORT_EVENTS) {
        seq.event = match event.action {
            KeyAction::Press => SeqEvent::Press,
            KeyAction::Repeat => SeqEvent::Repeat,
            KeyAction::Release => SeqEvent::Release,
        };
    }

    if flags.contains(KittyFlags::REPORT_ALTERNATES) && !is_control(seq.key) {
        let base = event.key.codepoint().map(u32::from);
        let mut chars = text.chars().map(u32::from);
        match chars.next() {
            Some(cp1) => {
                // The shifted key, when shift made a different one.
                if cp1 != seq.key && seq.mods.has(KittyMods::SHIFT) {
                    seq.alternates[0] = Some(cp1);
                }
                // The base layout key, when the text is one character
                // that differs from it.
                let single = chars.next().is_none();
                if let Some(base) = base {
                    if base != seq.key && cp1 != base && single {
                        seq.alternates[1] = Some(base);
                    }
                }
            }
            None => {
                if let Some(base) = base {
                    if base != seq.key {
                        seq.alternates[1] = Some(base);
                    }
                }
            }
        }
    }

    if flags.contains(KittyFlags::REPORT_ASSOCIATED) && seq.event != SeqEvent::Release {
        // On macOS, Option keeps the text it typed unless it acts as Alt.
        let alt_prevents_text = option_is_alt(opts.macos_option_as_alt, all_mods);
        if !seq.mods.prevents_text(alt_prevents_text) {
            seq.text = text;
        }
    }

    seq.encode(out);
}

/// The legacy encoding: xterm's, with `modifyOtherKeys` and fixterms.
fn legacy(event: &KeyEvent<'_>, opts: &KeyOptions, out: &mut Vec<u8>) {
    let all_mods = event.mods;
    let binding_mods = event.effective_mods().binding();
    let text = event.text;

    if !matches!(event.action, KeyAction::Press | KeyAction::Repeat) {
        return;
    }
    // A dead key in progress sends nothing.
    if event.composing {
        return;
    }

    if let Some(sequence) = pc_style_function_key(event.key, all_mods, opts) {
        // With text, Backspace, Enter and Escape act on the composition
        // (Korean and Japanese IMEs): Backspace sends nothing, Enter and
        // Escape send the committed text below. Control characters as
        // text are how macOS reports these keys and do not count.
        let committed = !text.is_empty()
            && matches!(event.key, Key::Backspace | Key::Enter | Key::Escape)
            && !is_control_text(text);
        if !committed {
            sequence.write(out);
            return;
        }
        if event.key == Key::Backspace {
            return;
        }
    }

    // modifyOtherKeys state 2: `CSI 27 ; mods ; char ~` for a character
    // with modifiers, before ctrl makes a C0 byte of it.
    if opts.modify_other_keys_state_2 {
        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            let cp = u32::from(c);
            let mut mods = all_mods.binding();
            if !option_is_alt(opts.macos_option_as_alt, all_mods) {
                mods.remove(Mods::ALT);
            }
            // xterm's `ModifyOtherKeys` test.
            let should_modify = (0x40..=0x7F).contains(&cp)
                || !(mods - Mods::SHIFT).is_empty()
                || cp == u32::from(' ');
            if should_modify && !mods.is_empty() {
                out.extend_from_slice(b"\x1b[27;");
                push_decimal(out, xterm_modifier(mods));
                out.push(b';');
                push_decimal(out, cp);
                out.push(b'~');
                return;
            }
        }
    }

    if let Some(byte) = ctrl_seq(event.key, text, event.unshifted, all_mods) {
        // A C0 byte takes the ESC prefix for alt.
        if binding_mods.contains(Mods::ALT) {
            out.push(0x1B);
        }
        out.push(byte);
        return;
    }

    if text.is_empty() {
        legacy_alt_prefix(event, binding_mods, all_mods, opts, out);
        return;
    }

    // fixterms `CSI char ; mods u` for ctrl with a character that has no
    // C0 byte. All modifiers count, as kitty does.
    if all_mods.contains(Mods::CTRL) {
        let mut chars = text.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            let mut mods = CsiUMods {
                shift: all_mods.contains(Mods::SHIFT),
                alt: all_mods.contains(Mods::ALT),
                ctrl: true,
            };
            let mut c = u32::from(c);
            // Kitty's rule over fixterms: a shifted letter goes lowercase
            // with shift kept.
            if (u32::from('A')..=u32::from('Z')).contains(&c) && mods.shift {
                c += 0x20;
            }
            // Shift that produced a different character is not reported.
            if event.unshifted.map_or(0, u32::from) != c {
                mods.shift = false;
            }
            out.extend_from_slice(b"\x1b[");
            push_decimal(out, c);
            out.push(b';');
            push_decimal(out, mods.seq_int());
            out.push(b'u');
            return;
        }
    }

    if legacy_alt_prefix(event, binding_mods, all_mods, opts, out) {
        return;
    }

    // Command never types text on macOS.
    if all_mods.contains(Mods::SUPER) {
        return;
    }

    out.extend_from_slice(text.as_bytes());
}

/// Alt with mode 1036: ESC before the key's text. On macOS only when
/// Option acts as Alt, and then with the key's unshifted character rather
/// than the text Option made of it. Returns whether it wrote.
fn legacy_alt_prefix(
    event: &KeyEvent<'_>,
    binding_mods: Mods,
    mods: Mods,
    opts: &KeyOptions,
    out: &mut Vec<u8>,
) -> bool {
    if !binding_mods.contains(Mods::ALT) || !opts.alt_esc_prefix {
        return false;
    }
    if !option_is_alt(opts.macos_option_as_alt, mods) {
        return false;
    }
    let text = event.text;
    // One byte is exactly the text to prefix (shifted punctuation stays).
    if text.len() == 1 {
        out.push(0x1B);
        out.extend_from_slice(text.as_bytes());
        return true;
    }
    let mut buf = [0u8; 4];
    let value: &str = match event.unshifted {
        Some(c) => c.encode_utf8(&mut buf),
        None if !text.is_empty() => text,
        None => return false,
    };
    out.push(0x1B);
    out.extend_from_slice(value.as_bytes());
    true
}

/// The xterm modifier parameter: 1 plus shift 1, alt 2, ctrl 4, super 8.
fn xterm_modifier(mods: Mods) -> u32 {
    let mut n = 1;
    for (m, bit) in [
        (Mods::SHIFT, 1),
        (Mods::ALT, 2),
        (Mods::CTRL, 4),
        (Mods::SUPER, 8),
    ] {
        if mods.contains(m) {
            n += bit;
        }
    }
    n
}

/// The bytes of a PC-style function key: a fixed string, or one with the
/// xterm modifier parameter between a prefix and a suffix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FnSeq {
    Fixed(&'static [u8]),
    Modified(&'static [u8], u32, &'static [u8]),
}

impl FnSeq {
    fn write(self, out: &mut Vec<u8>) {
        match self {
            FnSeq::Fixed(s) => out.extend_from_slice(s),
            FnSeq::Modified(prefix, m, suffix) => {
                out.extend_from_slice(prefix);
                push_decimal(out, m);
                out.extend_from_slice(suffix);
            }
        }
    }
}

/// xterm's PC-style function keys (Ghostty's `function_keys.keys` table,
/// from foot's keymap), as a match: with modifiers a key takes the
/// modifier parameter; without, cursor and keypad application modes
/// choose the form. Only shift, ctrl, alt and super count.
fn pc_style_function_key(key: Key, mods: Mods, opts: &KeyOptions) -> Option<FnSeq> {
    use FnSeq::*;
    let mods = mods.binding();
    let m = xterm_modifier(mods);
    let any = !mods.is_empty();
    // Mode 1035 forces the numeric keypad.
    let keypad_app = !opts.ignore_keypad_with_numlock && opts.keypad_key_application;
    let mok2 = opts.modify_other_keys_state_2;
    let bkm = opts.backarrow_key_mode;

    // `CSI 1 ; m X`, else `CSI X` or `SS3 X` in cursor application mode.
    let cursor = |normal: &'static [u8], app: &'static [u8], modified: &'static [u8]| {
        if any {
            Modified(b"\x1b[1;", m, modified)
        } else if opts.cursor_key_application {
            Fixed(app)
        } else {
            Fixed(normal)
        }
    };
    // `CSI n ; m ~`, else `CSI n ~`.
    let tilde = |prefix: &'static [u8], plain: &'static [u8]| {
        if any {
            Modified(prefix, m, b"~")
        } else {
            Fixed(plain)
        }
    };
    // `SS3 m c` / `SS3 c` in keypad application mode, else the character.
    let keypad = |app: &'static [u8], modified: &'static [u8], normal: &'static [u8]| {
        if !keypad_app {
            Fixed(normal)
        } else if any {
            Modified(b"\x1bO", m, modified)
        } else {
            Fixed(app)
        }
    };
    // `CSI 27 ; m ; code ~`.
    let other = |suffix: &'static [u8]| Modified(b"\x1b[27;", m, suffix);

    Some(match key {
        Key::ArrowUp | Key::NumpadUp => cursor(b"\x1b[A", b"\x1bOA", b"A"),
        Key::ArrowDown | Key::NumpadDown => cursor(b"\x1b[B", b"\x1bOB", b"B"),
        Key::ArrowRight | Key::NumpadRight => cursor(b"\x1b[C", b"\x1bOC", b"C"),
        Key::ArrowLeft | Key::NumpadLeft => cursor(b"\x1b[D", b"\x1bOD", b"D"),
        Key::NumpadBegin => cursor(b"\x1b[E", b"\x1bOE", b"E"),
        Key::Home | Key::NumpadHome => cursor(b"\x1b[H", b"\x1bOH", b"H"),
        Key::End | Key::NumpadEnd => cursor(b"\x1b[F", b"\x1bOF", b"F"),
        Key::Insert | Key::NumpadInsert => tilde(b"\x1b[2;", b"\x1b[2~"),
        Key::Delete | Key::NumpadDelete => tilde(b"\x1b[3;", b"\x1b[3~"),
        Key::PageUp | Key::NumpadPageUp => tilde(b"\x1b[5;", b"\x1b[5~"),
        Key::PageDown | Key::NumpadPageDown => tilde(b"\x1b[6;", b"\x1b[6~"),
        Key::Help => tilde(b"\x1b[28;", b"\x1b[28~"),
        Key::ContextMenu => tilde(b"\x1b[29;", b"\x1b[29~"),
        Key::F1 if any => Modified(b"\x1b[1;", m, b"P"),
        Key::F1 => Fixed(b"\x1bOP"),
        Key::F2 if any => Modified(b"\x1b[1;", m, b"Q"),
        Key::F2 => Fixed(b"\x1bOQ"),
        Key::F3 if any => Modified(b"\x1b[13;", m, b"~"),
        Key::F3 => Fixed(b"\x1bOR"),
        Key::F4 if any => Modified(b"\x1b[1;", m, b"S"),
        Key::F4 => Fixed(b"\x1bOS"),
        Key::F5 => tilde(b"\x1b[15;", b"\x1b[15~"),
        Key::F6 => tilde(b"\x1b[17;", b"\x1b[17~"),
        Key::F7 => tilde(b"\x1b[18;", b"\x1b[18~"),
        Key::F8 => tilde(b"\x1b[19;", b"\x1b[19~"),
        Key::F9 => tilde(b"\x1b[20;", b"\x1b[20~"),
        Key::F10 => tilde(b"\x1b[21;", b"\x1b[21~"),
        Key::F11 => tilde(b"\x1b[23;", b"\x1b[23~"),
        Key::F12 => tilde(b"\x1b[24;", b"\x1b[24~"),
        Key::F13 => tilde(b"\x1b[25;", b"\x1b[25~"),
        Key::F14 => tilde(b"\x1b[26;", b"\x1b[26~"),
        Key::F15 => tilde(b"\x1b[28;", b"\x1b[28~"),
        Key::F16 => tilde(b"\x1b[29;", b"\x1b[29~"),
        Key::F17 => tilde(b"\x1b[31;", b"\x1b[31~"),
        Key::F18 => tilde(b"\x1b[32;", b"\x1b[32~"),
        Key::F19 => tilde(b"\x1b[33;", b"\x1b[33~"),
        Key::F20 => tilde(b"\x1b[34;", b"\x1b[34~"),
        Key::F21 => tilde(b"\x1b[42;", b"\x1b[42~"),
        Key::F22 => tilde(b"\x1b[43;", b"\x1b[43~"),
        Key::F23 => tilde(b"\x1b[44;", b"\x1b[44~"),
        Key::F24 => tilde(b"\x1b[45;", b"\x1b[45~"),
        Key::F25 => tilde(b"\x1b[46;", b"\x1b[46~"),
        Key::Numpad0 => keypad(b"\x1bOp", b"p", b"0"),
        Key::Numpad1 => keypad(b"\x1bOq", b"q", b"1"),
        Key::Numpad2 => keypad(b"\x1bOr", b"r", b"2"),
        Key::Numpad3 => keypad(b"\x1bOs", b"s", b"3"),
        Key::Numpad4 => keypad(b"\x1bOt", b"t", b"4"),
        Key::Numpad5 => keypad(b"\x1bOu", b"u", b"5"),
        Key::Numpad6 => keypad(b"\x1bOv", b"v", b"6"),
        Key::Numpad7 => keypad(b"\x1bOw", b"w", b"7"),
        Key::Numpad8 => keypad(b"\x1bOx", b"x", b"8"),
        Key::Numpad9 => keypad(b"\x1bOy", b"y", b"9"),
        Key::NumpadDecimal => keypad(b"\x1bOn", b"n", b"."),
        Key::NumpadDivide => keypad(b"\x1bOo", b"o", b"/"),
        Key::NumpadMultiply => keypad(b"\x1bOj", b"j", b"*"),
        Key::NumpadSubtract => keypad(b"\x1bOm", b"m", b"-"),
        Key::NumpadAdd => keypad(b"\x1bOk", b"k", b"+"),
        Key::NumpadEnter => keypad(b"\x1bOM", b"M", b"\r"),
        Key::Backspace => {
            // Ctrl alone and no modifiers have DECBKM forms; every other
            // combination is DEL or BS with ESC for alt, or the
            // modifyOtherKeys form.
            if mods == Mods::CTRL {
                Fixed(if bkm { b"\x7f" } else { b"\x08" })
            } else if !any {
                Fixed(if bkm { b"\x08" } else { b"\x7f" })
            } else if mok2 {
                other(b";127~")
            } else {
                let ctrl = mods.contains(Mods::CTRL);
                Fixed(match (mods.contains(Mods::ALT), ctrl) {
                    (false, false) => b"\x7f",
                    (true, false) => b"\x1b\x7f",
                    (false, true) => b"\x08",
                    (true, true) => b"\x1b\x08",
                })
            }
        }
        Key::Tab => match () {
            _ if !any => Fixed(b"\t"),
            _ if mods == Mods::SHIFT && !mok2 => Fixed(b"\x1b[Z"),
            _ if mods == Mods::ALT && !mok2 => Fixed(b"\x1b\t"),
            _ => other(b";9~"),
        },
        Key::Enter => match () {
            _ if !any => Fixed(b"\r"),
            _ if mods == Mods::ALT && !mok2 => Fixed(b"\x1b\r"),
            _ => other(b";13~"),
        },
        Key::Escape => match () {
            _ if !any => Fixed(b"\x1b"),
            _ if mods == Mods::ALT && !mok2 => Fixed(b"\x1b\x1b"),
            _ => other(b";27~"),
        },
        _ => return None,
    })
}

/// The C0 byte ctrl turns the key into, if it does (Ghostty's `ctrlSeq`,
/// which follows kitty). Ctrl must be the only modifier besides alt
/// (which the caller turns into an ESC prefix) and shift on non-letters.
/// `i`, `m` and `[` are left to fixterms `CSI u`, so Ctrl+I is not Tab.
pub(super) fn ctrl_seq(key: Key, text: &str, unshifted: Option<char>, mods: Mods) -> Option<u8> {
    if !mods.contains(Mods::CTRL) {
        return None;
    }
    let mut unset = mods.binding() - Mods::ALT;
    let mut c = if text.len() == 1 {
        text.as_bytes()[0]
    } else {
        // A layout whose key types something else (ф on a Russian layout)
        // still sends the US letter's control byte, with ctrl alone.
        let byte = key.codepoint().and_then(|c| u8::try_from(c).ok())?;
        if unset != Mods::CTRL {
            return None;
        }
        byte
    };
    // Shift that made a non-letter (ctrl+shift+- is ^_) does not count,
    // except for '@' (fixterms).
    if unset.contains(Mods::SHIFT) && !c.is_ascii_uppercase() && c != b'@' {
        unset.remove(Mods::SHIFT);
    }
    // Caps lock: the unshifted character decides.
    if c.is_ascii_uppercase() {
        if let Some(u) = unshifted.and_then(|u| u8::try_from(u).ok()) {
            c = u;
        }
    }
    if unset != Mods::CTRL {
        return None;
    }
    Some(match c {
        b' ' => 0,
        b'/' => 31,
        b'0' => 48,
        b'1' => 49,
        b'2' => 0,
        b'3' => 27,
        b'4' => 28,
        b'5' => 29,
        b'6' => 30,
        b'7' => 31,
        b'8' => 127,
        b'9' => 57,
        b'?' => 127,
        b'@' => 0,
        b'\\' => 28,
        b']' => 29,
        b'^' => 30,
        b'_' => 31,
        b'a'..=b'h' | b'j'..=b'l' | b'n'..=b'z' => c - b'a' + 1,
        b'~' => 30,
        _ => return None,
    })
}

/// The fixterms `CSI u` modifier bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CsiUMods {
    pub(super) shift: bool,
    pub(super) alt: bool,
    pub(super) ctrl: bool,
}

impl CsiUMods {
    /// The number sent: shift 1, alt 2, ctrl 4, plus one.
    pub(super) fn seq_int(self) -> u32 {
        1 + u32::from(self.shift) + 2 * u32::from(self.alt) + 4 * u32::from(self.ctrl)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csi_u_mods_sequence_values() {
        // Ghostty: key_encode.zig "modifier sequence values".
        let m = |shift, alt, ctrl| CsiUMods { shift, alt, ctrl }.seq_int();
        assert_eq!(m(false, false, false), 1);
        assert_eq!(m(true, false, false), 2);
        assert_eq!(m(false, true, false), 3);
        assert_eq!(m(false, false, true), 5);
        assert_eq!(m(true, true, false), 4);
        assert_eq!(m(true, false, true), 6);
        assert_eq!(m(false, true, true), 7);
        assert_eq!(m(true, true, true), 8);
    }

    #[test]
    fn ctrlseq_normal_ctrl_c() {
        // Ghostty: key_encode.zig "ctrlseq: normal ctrl c".
        // Ghostty: key_encode.zig "ctrlseq: normal ctrl c, right control".
        // Ghostty: key_encode.zig "ctrlseq: alt should be allowed".
        for mods in [
            Mods::CTRL,
            Mods::CTRL | Mods::CTRL_RIGHT,
            Mods::CTRL | Mods::ALT,
        ] {
            assert_eq!(
                ctrl_seq(Key::Unidentified, "c", Some('c'), mods),
                Some(0x03)
            );
        }
    }

    #[test]
    fn ctrlseq_no_ctrl_does_nothing() {
        // Ghostty: key_encode.zig "ctrlseq: no ctrl does nothing".
        assert_eq!(
            ctrl_seq(Key::Unidentified, "c", Some('c'), Mods::empty()),
            None
        );
    }

    #[test]
    fn ctrlseq_shifted_non_character() {
        // Ghostty: key_encode.zig "ctrlseq: shifted non-character".
        let mods = Mods::CTRL | Mods::SHIFT;
        assert_eq!(
            ctrl_seq(Key::Unidentified, "_", Some('-'), mods),
            Some(0x1f)
        );
    }

    #[test]
    fn ctrlseq_caps_ascii_letter() {
        // Ghostty: key_encode.zig "ctrlseq: caps ascii letter".
        let mods = Mods::CTRL | Mods::CAPS_LOCK;
        assert_eq!(
            ctrl_seq(Key::Unidentified, "C", Some('c'), mods),
            Some(0x03)
        );
    }

    #[test]
    fn ctrlseq_shift_does_not_generate_ctrl_seq() {
        // Ghostty: key_encode.zig "ctrlseq: shift does not generate ctrl seq".
        assert_eq!(
            ctrl_seq(Key::Unidentified, "C", Some('c'), Mods::SHIFT),
            None
        );
        let mods = Mods::SHIFT | Mods::CTRL;
        assert_eq!(ctrl_seq(Key::Unidentified, "C", Some('c'), mods), None);
    }

    #[test]
    fn ctrlseq_russian() {
        // Ghostty: key_encode.zig "ctrlseq: russian ctrl c".
        // Ghostty: key_encode.zig "ctrlseq: russian shifted ctrl c".
        // Ghostty: key_encode.zig "ctrlseq: russian alt ctrl c".
        // Ghostty: key_encode.zig "ctrlseq: right ctrl c".
        let es = Some('\u{441}');
        assert_eq!(ctrl_seq(Key::KeyC, "с", es, Mods::CTRL), Some(0x03));
        assert_eq!(ctrl_seq(Key::KeyC, "с", es, Mods::CTRL | Mods::SHIFT), None);
        assert_eq!(
            ctrl_seq(Key::KeyC, "с", es, Mods::CTRL | Mods::ALT),
            Some(0x03)
        );
        let right = Mods::CTRL | Mods::CTRL_RIGHT;
        assert_eq!(ctrl_seq(Key::KeyC, "с", Some('c'), right), Some(0x03));
    }

    #[test]
    fn key_order_matches_ghostty() {
        // The discriminants are Ghostty's (and libghostty-vt's C API's).
        for (i, k) in Key::ALL.iter().enumerate() {
            assert_eq!(*k as usize, i);
        }
        assert_eq!(Key::Paste as u8, 175);
        assert!(Key::Numpad0.is_keypad() && Key::NumpadPageDown.is_keypad());
        assert!(!Key::Digit1.is_keypad() && !Key::Escape.is_keypad());
        assert_eq!(Key::Numpad7.codepoint(), Some('7'));
        assert_eq!(Key::Tab.codepoint(), Some('\t'));
        assert_eq!(Key::Enter.codepoint(), None);
    }
}
