//! Kimbo's description of a key press ([`KeyInput`]) and its translation to
//! kimbo-vt's key encoder.
//!
//! Every engine encodes keys the same way: [`crate::engine::KimboVtEngine`]
//! calls [`encode_key_with`] with the options its terminal reports (kitty
//! keyboard protocol included); engines without a key encoder of their own
//! (alacritty_terminal) call [`encode_key_legacy`] with the modes they track.
//! Both apply Kimbo's own bindings first ([`SHIFT_ENTER_BYTES`], and
//! [`CTRL_BRACKET_BYTES`] outside the kitty keyboard protocol).

use kimbo_vt::input::{
    encode_key, encode_paste, Key, KeyAction, KeyEvent, KeyOptions, Mods,
    OptionAsAlt as VtOptionAsAlt, PasteOptions,
};

/// What Kimbo sends for Shift+Enter: ESC CR, which Claude Code and readline
/// read as "insert a newline" rather than "submit". The Tauri app sends the
/// same (`src-ui/terminal.ts`). Ghostty's encoder would send
/// `CSI 27 ; 2 ; 13 ~`.
pub const SHIFT_ENTER_BYTES: &[u8] = b"\x1b\r";

/// What Kimbo sends for Ctrl+[ while no kitty keyboard flags are set: ESC,
/// as xterm and the Tauri app do. Ghostty's encoder would send
/// `CSI 91 ; 5 u` (it keeps Ctrl+[ apart from Escape), which readline does
/// not read. With kitty flags set the engine's encoding stands.
pub const CTRL_BRACKET_BYTES: &[u8] = b"\x1b";

/// A key, independent of the layout's modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCode {
    /// A key that types a character: the character it types with no
    /// modifiers in the current layout (`'a'` for Shift+A, `' '` for the
    /// space bar). US layout keys map to their physical key for the kitty
    /// protocol; others are reported by character.
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    /// F1 to F24; anything else encodes nothing.
    F(u8),
}

/// The modifier keys held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeyMods {
    pub shift: bool,
    pub ctrl: bool,
    /// Option.
    pub alt: bool,
    /// Command.
    pub cmd: bool,
    /// The Option key held is the right one (matters for
    /// [`OptionAsAlt::Left`] and [`OptionAsAlt::Right`]).
    pub right_alt: bool,
}

/// Kimbo's "Option as Meta" setting: which Option keys act as Alt (Meta)
/// for the terminal instead of typing macOS characters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OptionAsAlt {
    /// Option types characters (Option+b is "∫"), as the Tauri app does.
    #[default]
    None,
    Left,
    Right,
    Both,
}

impl OptionAsAlt {
    fn applies(self, mods: KeyMods) -> bool {
        match self {
            OptionAsAlt::None => false,
            OptionAsAlt::Both => true,
            OptionAsAlt::Left => !mods.right_alt,
            OptionAsAlt::Right => mods.right_alt,
        }
    }

    fn to_vt(self) -> VtOptionAsAlt {
        match self {
            OptionAsAlt::None => VtOptionAsAlt::False,
            OptionAsAlt::Left => VtOptionAsAlt::Left,
            OptionAsAlt::Right => VtOptionAsAlt::Right,
            OptionAsAlt::Both => VtOptionAsAlt::True,
        }
    }
}

/// A key press as the view hands it to the engine. Not a gpui type.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyInput {
    /// The key, or `None` for text with no key (an IME commit).
    pub key: Option<KeyCode>,
    /// The text the key typed in the current layout with the modifiers
    /// held ("A" for Shift+a, "∫" for Option+b), or empty.
    pub text: String,
    pub mods: KeyMods,
    pub option_as_alt: OptionAsAlt,
    /// An auto-repeat of a held key.
    pub repeat: bool,
}

impl KeyInput {
    /// A press of `key` typing `text` with `mods` held.
    pub fn new(key: KeyCode, text: &str, mods: KeyMods) -> Self {
        KeyInput {
            key: Some(key),
            text: text.to_owned(),
            mods,
            option_as_alt: OptionAsAlt::None,
            repeat: false,
        }
    }

    /// The same key with the Option as Meta setting `option_as_alt`.
    pub fn with_option_as_alt(mut self, option_as_alt: OptionAsAlt) -> Self {
        self.option_as_alt = option_as_alt;
        self
    }
}

/// The terminal modes the legacy key encoding depends on, for engines that
/// track them but have no encoder (alacritty_terminal's `TermMode`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LegacyKeyModes {
    /// DECCKM (mode 1): arrows send `ESC O A` instead of `ESC [ A`.
    pub cursor_key_application: bool,
    /// DECKPAM (mode 66).
    pub keypad_key_application: bool,
    /// Mode 1036: Alt (Option acting as Alt) prefixes ESC. On by default.
    pub alt_esc_prefix: bool,
}

impl Default for LegacyKeyModes {
    fn default() -> Self {
        LegacyKeyModes {
            cursor_key_application: false,
            keypad_key_application: false,
            alt_esc_prefix: true,
        }
    }
}

/// Append the bytes for `key` in xterm's legacy encoding (no kitty keyboard
/// protocol, no `modifyOtherKeys`), with Kimbo's bindings. Returns whether
/// it wrote anything.
pub fn encode_key_legacy(key: &KeyInput, modes: LegacyKeyModes, out: &mut Vec<u8>) -> bool {
    let opts = KeyOptions {
        cursor_key_application: modes.cursor_key_application,
        keypad_key_application: modes.keypad_key_application,
        alt_esc_prefix: modes.alt_esc_prefix,
        ..KeyOptions::default()
    };
    encode_key_with(key, opts, out)
}

/// Append the bytes for `key` with kimbo-vt's encoder and the terminal's
/// key options (from `Terminal::key_options`), after Kimbo's bindings.
/// `opts.macos_option_as_alt` is overwritten from the key's setting.
/// Returns whether it wrote anything.
pub fn encode_key_with(key: &KeyInput, mut opts: KeyOptions, out: &mut Vec<u8>) -> bool {
    let start = out.len();
    if kimbo_binding(key, !opts.kitty_flags.is_empty(), out) {
        return true;
    }
    opts.macos_option_as_alt = key.option_as_alt.to_vt();
    let (vt_key, unshifted) = key.key.map_or((Key::Unidentified, None), vt_key);
    let option_is_alt = key.mods.alt && key.option_as_alt.applies(key.mods);

    // Named keys carry no text: macOS reports Enter as "\r" and arrows as
    // private-use characters, which the encoder must not see as typed text.
    let mut text_buf = [0u8; 4];
    let text: &str = match key.key {
        Some(KeyCode::Char(c)) if option_is_alt => {
            // Option acts as Alt: the key types what it types without
            // Option, not the macOS character ("b", not "∫").
            if key.mods.shift && c.is_ascii_lowercase() {
                c.to_ascii_uppercase().encode_utf8(&mut text_buf)
            } else if key.mods.shift && key.text.len() == 1 {
                key.text.as_str()
            } else {
                c.encode_utf8(&mut text_buf)
            }
        }
        // No key: text only (an IME commit).
        Some(KeyCode::Char(_)) | None => key.text.as_str(),
        Some(_) => "",
    };

    let mut mods = Mods::empty();
    mods.set(Mods::SHIFT, key.mods.shift);
    mods.set(Mods::CTRL, key.mods.ctrl);
    mods.set(Mods::ALT, key.mods.alt);
    mods.set(Mods::SUPER, key.mods.cmd);
    mods.set(Mods::ALT_RIGHT, key.mods.alt && key.mods.right_alt);

    // The modifiers the layout used up to make the text: Shift always,
    // Option only while it types characters.
    let mut consumed = Mods::empty();
    if !text.is_empty() {
        consumed.set(Mods::SHIFT, key.mods.shift);
        consumed.set(Mods::ALT, key.mods.alt && !option_is_alt);
    }

    let event = KeyEvent {
        action: if key.repeat {
            KeyAction::Repeat
        } else {
            KeyAction::Press
        },
        key: vt_key,
        mods,
        consumed_mods: consumed,
        composing: false,
        text,
        unshifted,
    };
    encode_key(&event, &opts, out);
    out.len() > start
}

/// Append a paste, wrapped in the bracketed paste markers when the
/// program set mode 2004 (`bracketed`). Every line ending (CRLF, LF)
/// becomes one CR in both modes, as xterm.js pastes
/// (`prepareTextForTerminal`). ESC and the other control bytes that act on
/// the tty become spaces, so a paste can never end its own bracket. Shared
/// by every engine.
pub fn encode_paste_with(text: &str, bracketed: bool, out: &mut Vec<u8>) {
    let normalized;
    let data = if text.contains('\n') {
        normalized = text.replace("\r\n", "\r").replace('\n', "\r");
        normalized.as_bytes()
    } else {
        text.as_bytes()
    };
    encode_paste(data, PasteOptions { bracketed }, out);
}

/// Kimbo's own key bindings, which win over the encoding. Ctrl+[ only
/// while the program set no kitty keyboard flags (`kitty`). Returns
/// whether one matched (and wrote).
fn kimbo_binding(key: &KeyInput, kitty: bool, out: &mut Vec<u8>) -> bool {
    let m = key.mods;
    if key.key == Some(KeyCode::Enter) && m.shift && !m.ctrl && !m.alt && !m.cmd {
        out.extend_from_slice(SHIFT_ENTER_BYTES);
        return true;
    }
    if !kitty && key.key == Some(KeyCode::Char('[')) && m.ctrl && !m.shift && !m.alt && !m.cmd {
        out.extend_from_slice(CTRL_BRACKET_BYTES);
        return true;
    }
    false
}

/// kimbo-vt's physical key and unshifted character for `code`.
fn vt_key(code: KeyCode) -> (Key, Option<char>) {
    let key = match code {
        KeyCode::Char(c) => {
            let lower = c.to_ascii_lowercase();
            let key = Key::ALL
                .iter()
                .copied()
                .find(|k| !k.is_keypad() && *k != Key::Tab && k.codepoint() == Some(lower))
                .unwrap_or(Key::Unidentified);
            return (key, Some(lower));
        }
        KeyCode::Enter => Key::Enter,
        KeyCode::Tab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Escape => Key::Escape,
        KeyCode::Delete => Key::Delete,
        KeyCode::Insert => Key::Insert,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::ArrowUp => Key::ArrowUp,
        KeyCode::ArrowDown => Key::ArrowDown,
        KeyCode::ArrowLeft => Key::ArrowLeft,
        KeyCode::ArrowRight => Key::ArrowRight,
        KeyCode::F(n) => {
            const F: [Key; 24] = [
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
            ];
            match usize::from(n).checked_sub(1).and_then(|i| F.get(i)) {
                Some(k) => *k,
                None => Key::Unidentified,
            }
        }
    };
    (key, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn legacy(key: KeyInput, modes: LegacyKeyModes) -> Vec<u8> {
        let mut out = Vec::new();
        let wrote = encode_key_legacy(&key, modes, &mut out);
        assert_eq!(wrote, !out.is_empty());
        out
    }

    fn mods(f: impl FnOnce(&mut KeyMods)) -> KeyMods {
        let mut m = KeyMods::default();
        f(&mut m);
        m
    }

    #[test]
    fn letters_type_their_text() {
        let d = LegacyKeyModes::default();
        let none = KeyMods::default();
        let shift = mods(|m| m.shift = true);
        assert_eq!(
            legacy(KeyInput::new(KeyCode::Char('a'), "a", none), d),
            b"a"
        );
        assert_eq!(
            legacy(KeyInput::new(KeyCode::Char('a'), "A", shift), d),
            b"A"
        );
        assert_eq!(
            legacy(KeyInput::new(KeyCode::Char(' '), " ", none), d),
            b" "
        );
    }

    #[test]
    fn ctrl_letters_send_c0() {
        let ctrl = mods(|m| m.ctrl = true);
        let d = LegacyKeyModes::default();
        assert_eq!(
            legacy(KeyInput::new(KeyCode::Char('c'), "c", ctrl), d),
            [0x03]
        );
        assert_eq!(
            legacy(KeyInput::new(KeyCode::Char('a'), "", ctrl), d),
            [0x01]
        );
    }

    #[test]
    fn named_keys() {
        let d = LegacyKeyModes::default();
        let none = KeyMods::default();
        let k = |code, text: &str| KeyInput::new(code, text, none);
        assert_eq!(legacy(k(KeyCode::Enter, "\r"), d), b"\r");
        assert_eq!(legacy(k(KeyCode::Tab, "\t"), d), b"\t");
        assert_eq!(legacy(k(KeyCode::Backspace, "\x7f"), d), [0x7f]);
        assert_eq!(legacy(k(KeyCode::Escape, "\x1b"), d), [0x1b]);
        assert_eq!(legacy(k(KeyCode::ArrowUp, "\u{f700}"), d), b"\x1b[A");
        assert_eq!(legacy(k(KeyCode::Home, ""), d), b"\x1b[H");
        assert_eq!(legacy(k(KeyCode::Delete, ""), d), b"\x1b[3~");
        assert_eq!(legacy(k(KeyCode::PageDown, ""), d), b"\x1b[6~");
        assert_eq!(legacy(k(KeyCode::F(1), ""), d), b"\x1bOP");
        assert_eq!(legacy(k(KeyCode::F(12), ""), d), b"\x1b[24~");
        assert!(legacy(k(KeyCode::F(0), ""), d).is_empty());
        let app = LegacyKeyModes {
            cursor_key_application: true,
            ..d
        };
        assert_eq!(legacy(k(KeyCode::ArrowUp, ""), app), b"\x1bOA");
        let shift = mods(|m| m.shift = true);
        assert_eq!(
            legacy(KeyInput::new(KeyCode::ArrowLeft, "", shift), d),
            b"\x1b[1;2D"
        );
    }

    #[test]
    fn shift_enter_is_kimbos_binding() {
        let shift = mods(|m| m.shift = true);
        let key = KeyInput::new(KeyCode::Enter, "\r", shift);
        assert_eq!(legacy(key, LegacyKeyModes::default()), SHIFT_ENTER_BYTES);
        // Ctrl+Shift+Enter is not the binding.
        let both = mods(|m| {
            m.shift = true;
            m.ctrl = true
        });
        let key = KeyInput::new(KeyCode::Enter, "\r", both);
        assert_ne!(legacy(key, LegacyKeyModes::default()), SHIFT_ENTER_BYTES);
    }

    #[test]
    fn option_as_alt_by_side() {
        let d = LegacyKeyModes::default();
        let left = mods(|m| m.alt = true);
        let right = mods(|m| {
            m.alt = true;
            m.right_alt = true
        });
        let key = |m, opt| KeyInput::new(KeyCode::Char('b'), "∫", m).with_option_as_alt(opt);
        assert_eq!(legacy(key(left, OptionAsAlt::None), d), "∫".as_bytes());
        assert_eq!(legacy(key(left, OptionAsAlt::Both), d), b"\x1bb");
        assert_eq!(legacy(key(left, OptionAsAlt::Left), d), b"\x1bb");
        assert_eq!(legacy(key(right, OptionAsAlt::Left), d), "∫".as_bytes());
        assert_eq!(legacy(key(right, OptionAsAlt::Right), d), b"\x1bb");
        // Shift keeps the letter's case.
        let shift_alt = mods(|m| {
            m.alt = true;
            m.shift = true
        });
        assert_eq!(legacy(key(shift_alt, OptionAsAlt::Both), d), b"\x1bB");
        // Mode 1036 off: no ESC prefix.
        let off = LegacyKeyModes {
            alt_esc_prefix: false,
            ..d
        };
        assert!(!legacy(key(left, OptionAsAlt::Both), off).starts_with(b"\x1b"));
    }

    #[test]
    fn ctrl_bracket_is_kimbos_escape_outside_kitty() {
        let ctrl = mods(|m| m.ctrl = true);
        let key = KeyInput::new(KeyCode::Char('['), "[", ctrl);
        assert_eq!(
            legacy(key.clone(), LegacyKeyModes::default()),
            CTRL_BRACKET_BYTES
        );
        let mut out = Vec::new();
        let kitty = KeyOptions {
            kitty_flags: kimbo_vt::input::KittyFlags::DISAMBIGUATE,
            ..KeyOptions::default()
        };
        assert!(encode_key_with(&key, kitty, &mut out));
        assert_eq!(out, b"\x1b[91;5u", "kitty flags: the engine's encoding");
    }

    #[test]
    fn text_without_a_key_is_sent_as_typed() {
        let key = KeyInput {
            text: "日本".into(),
            ..KeyInput::default()
        };
        assert_eq!(legacy(key, LegacyKeyModes::default()), "日本".as_bytes());
    }

    fn pasted(text: &str, bracketed: bool) -> Vec<u8> {
        let mut out = Vec::new();
        encode_paste_with(text, bracketed, &mut out);
        out
    }

    /// Line endings become CR in both modes, CRLF as one CR, as xterm.js
    /// pastes (`prepareTextForTerminal`): text copied with Windows line
    /// endings presses Enter once per line, not twice.
    #[test]
    fn paste_line_endings_become_one_cr() {
        let text = "a\r\nb\nc\rd\r\n";
        assert_eq!(pasted(text, false), b"a\rb\rc\rd\r");
        assert_eq!(
            pasted(text, true),
            b"\x1b[200~a\rb\rc\rd\r\x1b[201~".to_vec()
        );
        // The markers inside pasted text are still defused (ESC as a
        // space), and a lone CR stays one CR.
        assert_eq!(
            pasted("x\x1b[201~\r\ny", true),
            b"\x1b[200~x [201~\ry\x1b[201~".to_vec()
        );
    }

    #[test]
    fn command_types_nothing() {
        let cmd = mods(|m| m.cmd = true);
        let key = KeyInput::new(KeyCode::Char('c'), "c", cmd);
        assert!(legacy(key, LegacyKeyModes::default()).is_empty());
    }
}
