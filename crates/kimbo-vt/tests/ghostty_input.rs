// Ported from Ghostty (MIT), src/input/key_encode.zig,
// src/input/mouse_encode.zig, src/input/paste.zig,
// src/terminal/kitty/key.zig, src/terminal/focus.zig,
// src/terminal/stream.zig, src/terminal/stream_terminal.zig,
// src/terminal/Terminal.zig and src/terminal/Screen.zig at vt-1.0.2.

//! Input encoders and the terminal state they read.
//!
//! Ghostty's encoder tests call `kitty()` and `legacy()` directly; here they
//! go through [`encode_key`], which picks the kitty encoding exactly when
//! kitty flags are set, as Ghostty's `encode` does: every `kitty:` test sets
//! flags and every `legacy:` test leaves them off. Ghostty's tests build
//! their options from `Options` defaults (every mode off, Option not Alt);
//! [`KeyOptions::default`] is the same.
//!
//! The kitty flag stack, modifyOtherKeys, the mouse modes and the prompt
//! click tests drive the terminal with bytes. The tests of crate-private
//! pieces (`KittySequence`, the modifier numbers, `ctrlSeq`, the mouse
//! `shouldReport`) live beside them in `src/input/`. The differential
//! suite (`tools/vt-reference/tests/differential_input.rs`) compares the
//! encoders with libghostty-vt's over every key, modifier and mode.

mod common;

use common::*;
use kimbo_vt::input::{
    encode_focus, encode_key, encode_mouse, encode_paste, is_safe_paste, is_safe_paste_with,
    CellPos, Key, KeyAction, KeyEvent, KeyOptions, KittyFlags, Mods, MouseAction, MouseButton,
    MouseEvent, MouseFormat, MouseOptions, MouseShiftCapture, MouseSize, MouseTracking,
    OptionAsAlt, PasteOptions,
};
use kimbo_vt::{PromptClickMove, Terminal};

// Keys.

fn key(event: KeyEvent<'_>, opts: KeyOptions) -> String {
    let mut out = Vec::new();
    encode_key(&event, &opts, &mut out);
    String::from_utf8(out).expect("key output is UTF-8 in these tests")
}

fn kitty(flags: KittyFlags) -> KeyOptions {
    KeyOptions {
        kitty_flags: flags,
        ..KeyOptions::default()
    }
}

const D: KittyFlags = KittyFlags::DISAMBIGUATE;
const EVENTS: KittyFlags = KittyFlags::REPORT_EVENTS;
const ALTS: KittyFlags = KittyFlags::REPORT_ALTERNATES;
const ALL: KittyFlags = KittyFlags::REPORT_ALL;
const ASSOC: KittyFlags = KittyFlags::REPORT_ASSOCIATED;

fn every_flag() -> KittyFlags {
    D | EVENTS | ALTS | ALL | ASSOC
}

fn legacy() -> KeyOptions {
    KeyOptions::default()
}

#[test]
fn kitty_plain_text() {
    // Ghostty: key_encode.zig "kitty: plain text".
    let ev = KeyEvent {
        key: Key::KeyA,
        text: "abcd",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D)), "abcd");
}

#[test]
fn kitty_repeat_with_just_disambiguate() {
    // Ghostty: key_encode.zig "kitty: repeat with just disambiguate".
    let ev = KeyEvent {
        key: Key::KeyA,
        action: KeyAction::Repeat,
        text: "a",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D)), "a");
}

#[test]
fn kitty_enter_backspace_tab() {
    // Ghostty: key_encode.zig "kitty: enter, backspace, tab".
    let k = |k: Key, action: KeyAction, opts: KeyOptions| {
        key(
            KeyEvent {
                key: k,
                action,
                ..KeyEvent::default()
            },
            opts,
        )
    };
    use KeyAction::*;
    assert_eq!(k(Key::Enter, Press, kitty(D)), "\r");
    // DECBKM changes nothing in the kitty encoding.
    let bkm = |on: bool| KeyOptions {
        backarrow_key_mode: on,
        ..kitty(D)
    };
    assert_eq!(k(Key::Backspace, Press, bkm(false)), "\x7f");
    assert_eq!(k(Key::Backspace, Press, bkm(true)), "\x7f");
    assert_eq!(k(Key::Tab, Press, kitty(D)), "\t");
    // No release events unless "report all" is set.
    for kk in [Key::Enter, Key::Backspace, Key::Tab] {
        assert_eq!(k(kk, Release, kitty(D | EVENTS)), "", "{kk:?}");
    }
    assert_eq!(
        k(Key::Enter, Release, kitty(D | EVENTS | ALL)),
        "\x1b[13;1:3u"
    );
    assert_eq!(
        k(Key::Backspace, Release, kitty(D | EVENTS | ALL)),
        "\x1b[127;1:3u"
    );
    assert_eq!(k(Key::Tab, Release, kitty(D | EVENTS | ALL)), "\x1b[9;1:3u");
}

#[test]
fn kitty_shift_backspace_emits_csi_u() {
    // Ghostty: key_encode.zig "kitty: shift+backspace emits CSI u".
    let ev = KeyEvent {
        key: Key::Backspace,
        mods: Mods::SHIFT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D)), "\x1b[127;2u");
}

#[test]
fn kitty_alt_backspace_emits_csi_u() {
    // Ghostty: key_encode.zig "kitty: alt+backspace emits CSI u".
    let ev = KeyEvent {
        key: Key::Backspace,
        mods: Mods::ALT,
        consumed_mods: Mods::ALT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D)), "\x1b[127;3u");
}

#[test]
fn kitty_shift_enter_emits_csi_u() {
    // Ghostty: key_encode.zig "kitty: shift+enter emits CSI u".
    let ev = KeyEvent {
        key: Key::Enter,
        mods: Mods::SHIFT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D)), "\x1b[13;2u");
}

#[test]
fn kitty_shift_tab_emits_csi_u() {
    // Ghostty: key_encode.zig "kitty: shift+tab emits CSI u".
    let ev = KeyEvent {
        key: Key::Tab,
        mods: Mods::SHIFT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D)), "\x1b[9;2u");
}

#[test]
fn kitty_enter_with_all_flags() {
    // Ghostty: key_encode.zig "kitty: enter with all flags".
    let ev = KeyEvent {
        key: Key::Enter,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(every_flag())), "\x1b[13u");
}

#[test]
fn kitty_ctrl_with_all_flags() {
    // Ghostty: key_encode.zig "kitty: ctrl with all flags".
    let ev = KeyEvent {
        key: Key::ControlLeft,
        mods: Mods::CTRL,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(every_flag())), "\x1b[57442;5u");
}

#[test]
fn kitty_ctrl_release_with_ctrl_mod_set() {
    // Ghostty: key_encode.zig "kitty: ctrl release with ctrl mod set".
    let ev = KeyEvent {
        action: KeyAction::Release,
        key: Key::ControlLeft,
        mods: Mods::CTRL,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(every_flag())), "\x1b[57442;5:3u");
}

#[test]
fn kitty_delete() {
    // Ghostty: key_encode.zig "kitty: delete".
    let ev = KeyEvent {
        key: Key::Delete,
        text: "\x7f",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D)), "\x1b[3~");
}

#[test]
fn kitty_composing_with_no_modifier() {
    // Ghostty: key_encode.zig "kitty: composing with no modifier".
    let ev = KeyEvent {
        key: Key::KeyA,
        mods: Mods::SHIFT,
        composing: true,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D)), "");
}

#[test]
fn kitty_composing_with_modifier() {
    // Ghostty: key_encode.zig "kitty: composing with modifier".
    let ev = KeyEvent {
        key: Key::ShiftLeft,
        mods: Mods::SHIFT,
        composing: true,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALL)), "\x1b[57441;2u");
}

#[test]
fn kitty_composed_text_with_report_all() {
    // Ghostty: key_encode.zig "kitty: composed text with report all".
    let ev = KeyEvent {
        key: Key::Unidentified,
        text: "û",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(every_flag())), "û");
}

#[test]
fn kitty_text_fallback_on_release() {
    // Ghostty: key_encode.zig "kitty: text fallback on release".
    for report_all in [false, true] {
        let mut flags = D | EVENTS | ALTS | ASSOC;
        flags.set(ALL, report_all);
        let ev = KeyEvent {
            action: KeyAction::Release,
            key: Key::Unidentified,
            mods: Mods::SHIFT,
            text: "!",
            ..KeyEvent::default()
        };
        assert_eq!(key(ev, kitty(flags)), "", "report_all {report_all}");
    }
}

#[test]
fn kitty_text_fallback_on_repeat() {
    // Ghostty: key_encode.zig "kitty: text fallback on repeat".
    let ev = KeyEvent {
        action: KeyAction::Repeat,
        key: Key::Unidentified,
        mods: Mods::SHIFT,
        text: "!",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | EVENTS | ALTS | ASSOC)), "!");
}

#[test]
fn kitty_shift_a_on_us_keyboard() {
    // Ghostty: key_encode.zig "kitty: shift+a on US keyboard".
    let ev = KeyEvent {
        key: Key::KeyA,
        mods: Mods::SHIFT,
        text: "A",
        unshifted: Some('a'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALTS)), "\x1b[97:65;2u");
}

#[test]
fn kitty_matching_unshifted_codepoint() {
    // Ghostty: key_encode.zig "kitty: matching unshifted codepoint".
    // Not a valid encoding: a hypothetical one that checks the base layout
    // key is reported when the unshifted codepoint differs from it.
    let ev = KeyEvent {
        key: Key::KeyA,
        mods: Mods::SHIFT,
        text: "A",
        unshifted: Some('A'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALTS)), "\x1b[65::97;2u");
}

#[test]
fn kitty_report_alternates_with_caps() {
    // Ghostty: key_encode.zig "kitty: report alternates with caps".
    let ev = KeyEvent {
        key: Key::KeyJ,
        mods: Mods::CAPS_LOCK,
        text: "J",
        unshifted: Some('j'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALL | ALTS | ASSOC)), "\x1b[106;65;74u");
}

#[test]
fn kitty_report_alternates_colon() {
    // Ghostty: key_encode.zig "kitty: report alternates colon (shift+';')".
    let ev = KeyEvent {
        key: Key::Semicolon,
        mods: Mods::SHIFT,
        text: ":",
        unshifted: Some(';'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALL | ALTS | ASSOC)), "\x1b[59:58;2;58u");
}

#[test]
fn kitty_report_alternates_with_ru_layout() {
    // Ghostty: key_encode.zig "kitty: report alternates with ru layout".
    let ev = KeyEvent {
        key: Key::Semicolon,
        text: "ч",
        unshifted: Some('ч'),
        ..KeyEvent::default()
    };
    assert_eq!(
        key(ev, kitty(D | ALL | ALTS | ASSOC)),
        "\x1b[1095::59;;1095u"
    );
}

#[test]
fn kitty_report_alternates_with_ru_layout_shifted() {
    // Ghostty: key_encode.zig "kitty: report alternates with ru layout shifted".
    let ev = KeyEvent {
        key: Key::Semicolon,
        mods: Mods::SHIFT,
        text: "Ч",
        unshifted: Some('ч'),
        ..KeyEvent::default()
    };
    assert_eq!(
        key(ev, kitty(D | ALL | ALTS | ASSOC)),
        "\x1b[1095:1063:59;2;1063u"
    );
}

#[test]
fn kitty_report_alternates_with_ru_layout_caps_lock() {
    // Ghostty: key_encode.zig "kitty: report alternates with ru layout caps lock".
    let ev = KeyEvent {
        key: Key::Semicolon,
        mods: Mods::CAPS_LOCK,
        text: "Ч",
        unshifted: Some('ч'),
        ..KeyEvent::default()
    };
    assert_eq!(
        key(ev, kitty(D | ALL | ALTS | ASSOC)),
        "\x1b[1095::59;65;1063u"
    );
}

#[test]
fn kitty_report_alternates_with_hu_layout_release() {
    // Ghostty: key_encode.zig "kitty: report alternates with hu layout release".
    let ev = KeyEvent {
        action: KeyAction::Release,
        key: Key::BracketLeft,
        mods: Mods::CTRL,
        unshifted: Some('ő'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(every_flag())), "\x1b[337::91;5:3u");
}

#[test]
fn kitty_up_arrow_with_utf8() {
    // Ghostty: key_encode.zig "kitty: up arrow with utf8".
    // macOS gives arrow keys text.
    let ev = KeyEvent {
        key: Key::ArrowUp,
        text: "\x1e",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D)), "\x1b[A");
}

#[test]
fn kitty_shift_tab() {
    // Ghostty: key_encode.zig "kitty: shift+tab".
    let ev = KeyEvent {
        key: Key::Tab,
        mods: Mods::SHIFT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALTS)), "\x1b[9;2u");
}

#[test]
fn kitty_left_shift() {
    // Ghostty: key_encode.zig "kitty: left shift".
    let ev = KeyEvent {
        key: Key::ShiftLeft,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALTS)), "");
}

#[test]
fn kitty_left_shift_with_report_all() {
    // Ghostty: key_encode.zig "kitty: left shift with report all".
    let ev = KeyEvent {
        key: Key::ShiftLeft,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALL)), "\x1b[57441u");
}

#[test]
fn kitty_report_associated_with_alt_text_on_macos_with_option() {
    // Ghostty: key_encode.zig "kitty: report associated with alt text on macOS with option".
    let ev = KeyEvent {
        key: Key::KeyW,
        mods: Mods::ALT,
        text: "∑",
        unshifted: Some('w'),
        ..KeyEvent::default()
    };
    let opts = KeyOptions {
        macos_option_as_alt: OptionAsAlt::False,
        ..kitty(D | ALL | ALTS | ASSOC)
    };
    assert_eq!(key(ev, opts), "\x1b[119;3;8721u");
}

#[test]
fn kitty_report_associated_with_alt_text_on_macos_with_alt() {
    // Ghostty: key_encode.zig "kitty: report associated with alt text on macOS with alt".
    let opts = KeyOptions {
        macos_option_as_alt: OptionAsAlt::True,
        ..kitty(D | ALL | ALTS | ASSOC)
    };
    let ev = KeyEvent {
        key: Key::KeyW,
        mods: Mods::ALT,
        text: "∑",
        unshifted: Some('w'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, opts), "\x1b[119;3u");
    let ev = KeyEvent {
        mods: Mods::empty(),
        ..ev
    };
    assert_eq!(key(ev, opts), "\x1b[119;;8721u");
}

#[test]
fn kitty_report_associated_with_modifiers() {
    // Ghostty: key_encode.zig "kitty: report associated with modifiers".
    let ev = KeyEvent {
        key: Key::KeyJ,
        mods: Mods::CTRL,
        text: "j",
        unshifted: Some('j'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALL | ALTS | ASSOC)), "\x1b[106;5u");
}

#[test]
fn kitty_report_associated() {
    // Ghostty: key_encode.zig "kitty: report associated".
    let ev = KeyEvent {
        key: Key::KeyJ,
        mods: Mods::SHIFT,
        text: "J",
        unshifted: Some('j'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALL | ALTS | ASSOC)), "\x1b[106:74;2;74u");
}

#[test]
fn kitty_report_associated_on_release() {
    // Ghostty: key_encode.zig "kitty: report associated on release".
    let ev = KeyEvent {
        action: KeyAction::Release,
        key: Key::KeyJ,
        mods: Mods::SHIFT,
        text: "J",
        unshifted: Some('j'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(every_flag())), "\x1b[106:74;2:3u");
}

#[test]
fn kitty_alternates_omit_control_characters() {
    // Ghostty: key_encode.zig "kitty: alternates omit control characters".
    let ev = KeyEvent {
        key: Key::Delete,
        text: "\x7f",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALTS | ALL)), "\x1b[3~");
}

#[test]
fn kitty_enter_with_utf8_dead_key_state() {
    // Ghostty: key_encode.zig "kitty: enter with utf8 (dead key state)".
    let ev = KeyEvent {
        key: Key::Enter,
        text: "A",
        unshifted: Some('\r'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(D | ALTS | ALL)), "A");
}

#[test]
fn kitty_keypad_number() {
    // Ghostty: key_encode.zig "kitty: keypad number".
    let ev = KeyEvent {
        key: Key::Numpad1,
        text: "1",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(every_flag())), "\x1b[57400;;49u");
}

#[test]
fn kitty_backspace_with_utf8_dead_key_state() {
    // Ghostty: key_encode.zig "kitty: backspace with utf8 (dead key state)".
    let ev = KeyEvent {
        key: Key::Backspace,
        text: "A",
        unshifted: Some('\r'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, kitty(every_flag())), "");
}

#[test]
fn legacy_backspace_with_utf8_dead_key_state() {
    // Ghostty: key_encode.zig "legacy: backspace with utf8 (dead key state)".
    let ev = KeyEvent {
        key: Key::Backspace,
        text: "A",
        unshifted: Some('\r'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "");
}

#[test]
fn kitty_backspace_decbkm_report_all() {
    // Ghostty: key_encode.zig "kitty: backspace (DECBKM reset) (report_all: true)".
    // Ghostty: key_encode.zig "kitty: backspace (DECBKM set) (report_all: true)".
    for bkm in [false, true] {
        let ev = KeyEvent {
            key: Key::Backspace,
            ..KeyEvent::default()
        };
        let opts = KeyOptions {
            backarrow_key_mode: bkm,
            ..kitty(every_flag())
        };
        assert_eq!(key(ev, opts), "\x1b[127u", "DECBKM {bkm}");
    }
}

#[test]
fn legacy_enter_and_esc_with_utf8_dead_key_state() {
    // Ghostty: key_encode.zig "legacy: enter with utf8 (dead key state)".
    // Ghostty: key_encode.zig "legacy: esc with utf8 (dead key state)".
    for k in [Key::Enter, Key::Escape] {
        let ev = KeyEvent {
            key: k,
            text: "A",
            unshifted: Some('\r'),
            ..KeyEvent::default()
        };
        assert_eq!(key(ev, legacy()), "A", "{k:?}");
    }
}

fn mok2() -> KeyOptions {
    KeyOptions {
        modify_other_keys_state_2: true,
        ..KeyOptions::default()
    }
}

#[test]
fn legacy_alt_escape_with_modify_other_state_2() {
    // Ghostty: key_encode.zig "legacy: alt+escape with modify other state 2".
    let ev = KeyEvent {
        key: Key::Escape,
        mods: Mods::ALT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\x1b\x1b");
    assert_eq!(key(ev, mok2()), "\x1b[27;3;27~");
}

#[test]
fn legacy_ctrl_shift_minus() {
    // Ghostty: key_encode.zig "legacy: ctrl+shift+minus (underscore on US)".
    let ev = KeyEvent {
        key: Key::Minus,
        mods: Mods::CTRL | Mods::SHIFT,
        text: "_",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\x1f");
}

#[test]
fn legacy_ctrl_alt_c() {
    // Ghostty: key_encode.zig "legacy: ctrl+alt+c".
    let ev = KeyEvent {
        key: Key::KeyC,
        mods: Mods::CTRL | Mods::ALT,
        text: "c",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\x1b\x03");
}

fn alt_as_meta() -> KeyOptions {
    KeyOptions {
        alt_esc_prefix: true,
        macos_option_as_alt: OptionAsAlt::True,
        ..KeyOptions::default()
    }
}

#[test]
fn legacy_alt_c() {
    // Ghostty: key_encode.zig "legacy: alt+c".
    let ev = KeyEvent {
        key: Key::KeyC,
        text: "c",
        mods: Mods::ALT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, alt_as_meta()), "\x1bc");
}

#[test]
fn legacy_alt_e_only_unshifted() {
    // Ghostty: key_encode.zig "legacy: alt+e only unshifted".
    let ev = KeyEvent {
        key: Key::KeyE,
        unshifted: Some('e'),
        mods: Mods::ALT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, alt_as_meta()), "\x1be");
}

#[test]
fn legacy_alt_unicode() {
    // Ghostty: key_encode.zig "legacy: alt+unicode".
    for (text, cp) in [("é", 'é'), ("ő", 'ő'), ("界", '界'), ("😀", '😀')] {
        let ev = KeyEvent {
            key: Key::Unidentified,
            text,
            unshifted: Some(cp),
            mods: Mods::ALT,
            ..KeyEvent::default()
        };
        assert_eq!(key(ev, alt_as_meta()), format!("\x1b{text}"));
    }
}

#[test]
fn legacy_alt_unicode_only_unshifted() {
    // Ghostty: key_encode.zig "legacy: alt+unicode only unshifted".
    let ev = KeyEvent {
        key: Key::Unidentified,
        unshifted: Some('界'),
        mods: Mods::ALT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, alt_as_meta()), "\x1b界");
}

#[test]
fn legacy_alt_unicode_without_unshifted() {
    // Ghostty: key_encode.zig "legacy: alt+unicode without unshifted".
    let ev = KeyEvent {
        key: Key::Unidentified,
        text: "😀",
        mods: Mods::ALT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, alt_as_meta()), "\x1b😀");
}

#[test]
fn legacy_alt_x_macos() {
    // Ghostty: key_encode.zig "legacy: alt+x macos".
    let ev = KeyEvent {
        key: Key::KeyC,
        text: "≈",
        unshifted: Some('c'),
        mods: Mods::ALT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, alt_as_meta()), "\x1bc");
}

#[test]
fn legacy_shift_alt_period_macos() {
    // Ghostty: key_encode.zig "legacy: shift+alt+. macos".
    let ev = KeyEvent {
        key: Key::Period,
        text: ">",
        unshifted: Some('.'),
        mods: Mods::ALT | Mods::SHIFT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, alt_as_meta()), "\x1b>");
}

#[test]
fn legacy_alt_ef() {
    // Ghostty: key_encode.zig "legacy: alt+ф".
    let ev = KeyEvent {
        key: Key::KeyF,
        text: "ф",
        mods: Mods::ALT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, alt_as_meta()), "\x1bф");
}

#[test]
fn legacy_ctrl_c() {
    // Ghostty: key_encode.zig "legacy: ctrl+c".
    let ev = KeyEvent {
        key: Key::KeyC,
        mods: Mods::CTRL,
        text: "c",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\x03");
}

#[test]
fn legacy_ctrl_space() {
    // Ghostty: key_encode.zig "legacy: ctrl+space".
    let ev = KeyEvent {
        key: Key::Space,
        mods: Mods::CTRL,
        text: " ",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\x00");
}

#[test]
fn legacy_ctrl_shift_backspace() {
    // Ghostty: key_encode.zig "legacy: ctrl+shift+backspace".
    let ev = KeyEvent {
        key: Key::Backspace,
        mods: Mods::CTRL | Mods::SHIFT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\x08");
}

#[test]
fn legacy_ctrl_alt_shift_backspace() {
    // Ghostty: key_encode.zig "legacy: ctrl+alt+shift+backspace".
    let ev = KeyEvent {
        key: Key::Backspace,
        mods: Mods::CTRL | Mods::ALT | Mods::SHIFT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\x1b\x08");
    assert_eq!(key(ev, mok2()), "\x1b[27;8;127~");
}

#[test]
fn legacy_backspace_decbkm() {
    // Ghostty: key_encode.zig "legacy: backspace (DECBKM reset)".
    // Ghostty: key_encode.zig "legacy: backspace (DECBKM reset, with ctrl)".
    // Ghostty: key_encode.zig "legacy: backspace (DECBKM set)".
    // Ghostty: key_encode.zig "legacy: backspace (DECBKM set, with ctrl)".
    for (bkm, mods, want) in [
        (false, Mods::empty(), "\x7f"),
        (false, Mods::CTRL, "\x08"),
        (true, Mods::empty(), "\x08"),
        (true, Mods::CTRL, "\x7f"),
    ] {
        let ev = KeyEvent {
            key: Key::Backspace,
            mods,
            ..KeyEvent::default()
        };
        let opts = KeyOptions {
            backarrow_key_mode: bkm,
            ..legacy()
        };
        assert_eq!(key(ev, opts), want, "DECBKM {bkm} {mods:?}");
    }
}

#[test]
fn legacy_ctrl_char_and_modify_other_state_2() {
    // Ghostty: key_encode.zig "legacy: ctrl+shift+char with modify other state 2".
    // Ghostty: key_encode.zig "legacy: ctrl+char with modify other state 2".
    // Ghostty: key_encode.zig "legacy: ctrl+char without modify other state 2".
    // Ghostty: key_encode.zig "legacy: ctrl+shift+char with modify other state 2 and consumed mods".
    let h = KeyEvent {
        key: Key::KeyH,
        mods: Mods::CTRL | Mods::SHIFT,
        text: "H",
        ..KeyEvent::default()
    };
    assert_eq!(key(h, mok2()), "\x1b[27;6;72~");
    let p = KeyEvent {
        key: Key::KeyP,
        mods: Mods::CTRL,
        text: "p",
        ..KeyEvent::default()
    };
    assert_eq!(key(p, mok2()), "\x1b[27;5;112~");
    assert_eq!(key(p, legacy()), "\x10");
    let consumed = KeyEvent {
        consumed_mods: Mods::SHIFT,
        ..h
    };
    assert_eq!(key(consumed, mok2()), "\x1b[27;6;72~");
}

#[test]
fn legacy_alt_digit_with_modify_other_state_2() {
    // Ghostty: key_encode.zig "legacy: alt+digit with modify other state 2".
    let ev = KeyEvent {
        key: Key::Digit8,
        mods: Mods::ALT,
        text: "8",
        ..KeyEvent::default()
    };
    let opts = KeyOptions {
        macos_option_as_alt: OptionAsAlt::True,
        ..mok2()
    };
    assert_eq!(key(ev, opts), "\x1b[27;3;56~");
}

#[test]
fn legacy_alt_digit_with_modify_other_state_2_option_not_alt() {
    // Ghostty: key_encode.zig "legacy: alt+digit with modify other state 2 and macos-option-as-alt = false".
    // Option+8 types "[" on many European layouts.
    let ev = KeyEvent {
        key: Key::Digit8,
        mods: Mods::ALT,
        consumed_mods: Mods::ALT,
        text: "[",
        ..KeyEvent::default()
    };
    let opts = KeyOptions {
        macos_option_as_alt: OptionAsAlt::False,
        ..mok2()
    };
    assert_eq!(key(ev, opts), "[");
}

#[test]
fn legacy_fixterm_awkward_letters() {
    // Ghostty: key_encode.zig "legacy: fixterm awkward letters".
    let cases = [
        (Key::KeyI, Mods::CTRL, "i", None, "\x1b[105;5u"),
        (Key::KeyM, Mods::CTRL, "m", None, "\x1b[109;5u"),
        (Key::BracketLeft, Mods::CTRL, "[", None, "\x1b[91;5u"),
        (
            Key::Digit2,
            Mods::CTRL | Mods::SHIFT,
            "@",
            Some('2'),
            "\x1b[64;5u",
        ),
    ];
    for (k, mods, text, unshifted, want) in cases {
        let ev = KeyEvent {
            key: k,
            mods,
            text,
            unshifted,
            ..KeyEvent::default()
        };
        assert_eq!(key(ev, legacy()), want, "{k:?}");
    }
}

#[test]
fn legacy_ctrl_shift_letter_ascii() {
    // Ghostty: key_encode.zig "legacy: ctrl+shift+letter ascii".
    let ev = KeyEvent {
        key: Key::KeyM,
        mods: Mods::CTRL | Mods::SHIFT,
        text: "M",
        unshifted: Some('m'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\x1b[109;6u");
}

#[test]
fn legacy_shift_function_key_uses_all_mods() {
    // Ghostty: key_encode.zig "legacy: shift+function key should use all mods".
    let ev = KeyEvent {
        key: Key::ArrowUp,
        mods: Mods::SHIFT,
        consumed_mods: Mods::SHIFT,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\x1b[1;2A");
}

#[test]
fn legacy_keypad_enter() {
    // Ghostty: key_encode.zig "legacy: keypad enter".
    let ev = KeyEvent {
        key: Key::NumpadEnter,
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\r");
}

#[test]
fn legacy_keypad_1() {
    // Ghostty: key_encode.zig "legacy: keypad 1".
    let ev = KeyEvent {
        key: Key::Numpad1,
        text: "1",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "1");
}

#[test]
fn legacy_keypad_1_with_modify_other_state_2() {
    // Ghostty: key_encode.zig "legacy: keypad 1 with modify other state 2".
    let ev = KeyEvent {
        key: Key::Numpad1,
        mods: Mods::CTRL,
        text: "1",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, mok2()), "1");
    let opts = KeyOptions {
        keypad_key_application: true,
        ..mok2()
    };
    assert_eq!(key(ev, opts), "\x1bO5q");
}

#[test]
fn legacy_keypad_1_with_application_keypad() {
    // Ghostty: key_encode.zig "legacy: keypad 1 with application keypad".
    // Ghostty: key_encode.zig "legacy: keypad 1 with application keypad and numlock".
    // Ghostty: key_encode.zig "legacy: keypad 1 with application keypad and numlock ignore".
    let app = KeyOptions {
        keypad_key_application: true,
        ..legacy()
    };
    let ev = KeyEvent {
        key: Key::Numpad1,
        text: "1",
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, app), "\x1bOq");
    let numlock = KeyEvent {
        mods: Mods::NUM_LOCK,
        ..ev
    };
    assert_eq!(key(numlock, app), "\x1bOq");
    let ignore = KeyOptions {
        ignore_keypad_with_numlock: true,
        ..app
    };
    assert_eq!(key(ev, ignore), "1");
}

#[test]
fn legacy_f1_to_f5() {
    // Ghostty: key_encode.zig "legacy: f1".
    for (k, want) in [
        (Key::F1, "\x1b[1;5P"),
        (Key::F2, "\x1b[1;5Q"),
        (Key::F3, "\x1b[13;5~"),
        (Key::F4, "\x1b[1;5S"),
        (Key::F5, "\x1b[15;5~"),
    ] {
        let ev = KeyEvent {
            key: k,
            mods: Mods::CTRL,
            ..KeyEvent::default()
        };
        assert_eq!(key(ev, legacy()), want, "{k:?}");
    }
}

#[test]
fn legacy_f13_through_f25() {
    // Ghostty: key_encode.zig "legacy: f13 through f25".
    let cases = [
        (Key::F13, 25),
        (Key::F14, 26),
        (Key::F15, 28),
        (Key::F16, 29),
        (Key::F17, 31),
        (Key::F18, 32),
        (Key::F19, 33),
        (Key::F20, 34),
        (Key::F21, 42),
        (Key::F22, 43),
        (Key::F23, 44),
        (Key::F24, 45),
        (Key::F25, 46),
    ];
    for (k, code) in cases {
        let plain = KeyEvent {
            key: k,
            ..KeyEvent::default()
        };
        assert_eq!(key(plain, legacy()), format!("\x1b[{code}~"));
        let ctrl = KeyEvent {
            mods: Mods::CTRL,
            ..plain
        };
        assert_eq!(key(ctrl, mok2()), format!("\x1b[{code};5~"));
    }
}

#[test]
fn legacy_help_and_context_menu() {
    // Ghostty: key_encode.zig "legacy: help and context menu".
    for (k, code) in [(Key::Help, 28), (Key::ContextMenu, 29)] {
        let plain = KeyEvent {
            key: k,
            ..KeyEvent::default()
        };
        assert_eq!(key(plain, legacy()), format!("\x1b[{code}~"));
        let ctrl = KeyEvent {
            mods: Mods::CTRL,
            ..plain
        };
        assert_eq!(key(ctrl, mok2()), format!("\x1b[{code};5~"));
    }
}

#[test]
fn legacy_shift_tab_either_side() {
    // Ghostty: key_encode.zig "legacy: left_shift+tab".
    // Ghostty: key_encode.zig "legacy: right_shift+tab".
    for mods in [Mods::SHIFT, Mods::SHIFT | Mods::SHIFT_RIGHT] {
        let ev = KeyEvent {
            key: Key::Tab,
            mods,
            ..KeyEvent::default()
        };
        assert_eq!(key(ev, legacy()), "\x1b[Z");
    }
}

#[test]
fn legacy_hu_layout_ctrl_o_double_acute() {
    // Ghostty: key_encode.zig "legacy: hu layout ctrl+ő sends proper codepoint".
    let ev = KeyEvent {
        key: Key::BracketLeft,
        mods: Mods::CTRL,
        text: "ő",
        unshifted: Some('ő'),
        ..KeyEvent::default()
    };
    assert_eq!(key(ev, legacy()), "\x1b[337;5u");
}

#[test]
fn legacy_super_on_macos_types_no_text() {
    // Ghostty: key_encode.zig "legacy: super-only on macOS with text".
    // Ghostty: key_encode.zig "legacy: super and other mods on macOS with text".
    for (mods, text) in [(Mods::SUPER, "b"), (Mods::SUPER | Mods::SHIFT, "B")] {
        let ev = KeyEvent {
            key: Key::KeyB,
            text,
            mods,
            ..KeyEvent::default()
        };
        assert_eq!(key(ev, legacy()), "");
    }
}

#[test]
fn legacy_backspace_with_del_utf8() {
    // Ghostty: key_encode.zig "legacy: backspace with DEL utf8 (DECBKM reset)".
    // Ghostty: key_encode.zig "legacy: backspace with DEL utf8 (DECBKM set)".
    for (bkm, want) in [(false, "\x7f"), (true, "\x08")] {
        let ev = KeyEvent {
            key: Key::Backspace,
            text: "\x7f",
            unshifted: Some('\x08'),
            ..KeyEvent::default()
        };
        let opts = KeyOptions {
            backarrow_key_mode: bkm,
            ..legacy()
        };
        assert_eq!(key(ev, opts), want);
    }
}

/// Kimbo's daily programs: the keys that break first when an encoding is
/// wrong.
#[test]
fn keys_daily_programs_rely_on() {
    let ev = |k: Key, mods: Mods, text: &'static str| KeyEvent {
        key: k,
        mods,
        text,
        ..KeyEvent::default()
    };
    // Claude Code and Codex push kitty flags 1 (or more): Shift+Enter is
    // distinguishable from Enter.
    assert_eq!(key(ev(Key::Enter, Mods::empty(), ""), kitty(D)), "\r");
    assert_eq!(key(ev(Key::Enter, Mods::SHIFT, ""), kitty(D)), "\x1b[13;2u");
    // Option+arrows (word movement in zsh with Option as Alt): xterm form.
    assert_eq!(
        key(ev(Key::ArrowLeft, Mods::ALT, ""), legacy()),
        "\x1b[1;3D"
    );
    assert_eq!(
        key(ev(Key::ArrowLeft, Mods::ALT, ""), kitty(D)),
        "\x1b[1;3D"
    );
    // Ctrl+C is ^C in the legacy encoding; with kitty flag 1 it is a
    // `CSI u` sequence (the app passes the unshifted character).
    let ctrl_c = KeyEvent {
        unshifted: Some('c'),
        ..ev(Key::KeyC, Mods::CTRL, "c")
    };
    assert_eq!(key(ctrl_c, legacy()), "\x03");
    assert_eq!(key(ctrl_c, kitty(D)), "\x1b[99;5u");
    // vim in application cursor mode.
    let app = KeyOptions {
        cursor_key_application: true,
        ..legacy()
    };
    assert_eq!(key(ev(Key::ArrowUp, Mods::empty(), ""), app), "\x1bOA");
    assert_eq!(key(ev(Key::ArrowUp, Mods::empty(), ""), legacy()), "\x1b[A");
    // Escape alone.
    assert_eq!(key(ev(Key::Escape, Mods::empty(), ""), legacy()), "\x1b");
    assert_eq!(
        key(ev(Key::Escape, Mods::empty(), ""), kitty(D)),
        "\x1b[27u"
    );
}

// Kitty flag stack, through the byte stream.

fn feed(t: &mut Terminal, bytes: &str) {
    t.feed(bytes.as_bytes());
}

fn reply(t: &mut Terminal, bytes: &str) -> String {
    feed(t, bytes);
    String::from_utf8(t.take_pty_output()).expect("ASCII reply")
}

fn flags(bits: u8) -> KittyFlags {
    KittyFlags::from_bits(bits).expect("valid flags")
}

#[test]
fn flag_stack_push_pop() {
    // Ghostty: kitty/key.zig "FlagStack: push pop".
    let mut t = term(10, 5);
    feed(&mut t, "\x1b[>1u");
    assert_eq!(t.kitty_flags(), D);
    feed(&mut t, "\x1b[<1u");
    assert_eq!(t.kitty_flags(), KittyFlags::empty());
}

#[test]
fn flag_stack_pop_big_number() {
    // Ghostty: kitty/key.zig "FlagStack: pop big number".
    let mut t = term(10, 5);
    feed(&mut t, "\x1b[>1u\x1b[>3u\x1b[<100u");
    assert_eq!(t.kitty_flags(), KittyFlags::empty());
    // Everything is gone: pushing one and popping it leaves nothing behind.
    feed(&mut t, "\x1b[>5u\x1b[<u");
    assert_eq!(t.kitty_flags(), KittyFlags::empty());
}

#[test]
fn flag_stack_set() {
    // Ghostty: kitty/key.zig "FlagStack: set".
    let mut t = term(10, 5);
    feed(&mut t, "\x1b[=1u");
    assert_eq!(t.kitty_flags(), D);
    feed(&mut t, "\x1b[=2;2u");
    assert_eq!(t.kitty_flags(), D | EVENTS);
    feed(&mut t, "\x1b[=2;3u");
    assert_eq!(t.kitty_flags(), D);
}

#[test]
fn flag_stack_wraps_after_eight() {
    // Ghostty's anonymous FlagStack test: the index wraps both ways. Nine
    // pushes evict the oldest; popping past the bottom wraps to the top.
    let mut t = term(10, 5);
    for n in 1..=9 {
        feed(&mut t, &format!("\x1b[>{n}u"));
    }
    assert_eq!(t.kitty_flags(), flags(9));
    for want in [8, 7, 6, 5, 4, 3, 2] {
        feed(&mut t, "\x1b[<u");
        assert_eq!(t.kitty_flags(), flags(want));
    }
    // The ninth push overwrote the first slot, so popping on finds 9's
    // slot already cleared and then the cleared ones.
    feed(&mut t, "\x1b[<u");
    assert_eq!(t.kitty_flags(), KittyFlags::empty());
}

#[test]
fn stream_pop_kitty_keyboard_with_no_params_defaults_to_1() {
    // Ghostty: stream.zig "stream: pop kitty keyboard with no params defaults to 1".
    let mut t = term(10, 5);
    feed(&mut t, "\x1b[>1u\x1b[>3u\x1b[<u");
    assert_eq!(t.kitty_flags(), D);
}

#[test]
fn kitty_keyboard_query() {
    // stream_terminal.zig "kitty_keyboard_query".
    let mut t = term(80, 24);
    assert_eq!(reply(&mut t, "\x1b[?u"), "\x1b[?0u");
    assert_eq!(reply(&mut t, "\x1b[>1u\x1b[?u"), "\x1b[?1u");
}

#[test]
fn kitty_flag_stack_round_trip() {
    let mut t = term(80, 24);
    feed(&mut t, "\x1b[>1u\x1b[>3u");
    assert_eq!(t.kitty_flags(), flags(3));
    assert_eq!(reply(&mut t, "\x1b[<u\x1b[?u"), "\x1b[?1u");
    assert_eq!(t.kitty_flags(), D);
    assert_eq!(t.key_options().kitty_flags, D);
}

#[test]
fn kitty_flags_out_of_range_are_ignored() {
    // Flags above 31 do not fit the five bits: Ghostty drops the sequence.
    let mut t = term(10, 5);
    feed(&mut t, "\x1b[>1u\x1b[>32u\x1b[=99u");
    assert_eq!(t.kitty_flags(), D);
    // A set mode other than 1, 2 or 3 is dropped too.
    feed(&mut t, "\x1b[=2;4u");
    assert_eq!(t.kitty_flags(), D);
}

#[test]
fn kitty_flags_belong_to_each_screen() {
    let mut t = term(10, 5);
    feed(&mut t, "\x1b[>1u");
    feed(&mut t, "\x1b[?1049h");
    assert_eq!(
        t.kitty_flags(),
        KittyFlags::empty(),
        "alternate starts clear"
    );
    feed(&mut t, "\x1b[>5u");
    assert_eq!(t.kitty_flags(), flags(5));
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(t.kitty_flags(), D, "primary kept its own");
    feed(&mut t, "\x1b[?1049h");
    assert_eq!(t.kitty_flags(), flags(5), "alternate kept its own");
}

#[test]
fn full_reset_clears_alt_screen_kitty_keyboard_state() {
    // Ghostty: Terminal.zig "Terminal: fullReset clears alt screen kitty keyboard state".
    let mut t = term(10, 10);
    feed(&mut t, "\x1b[?1049h\x1b[>29u\x1b[?1049l");
    feed(&mut t, "\x1bc");
    // The alternate screen is gone: entering it again finds a fresh stack.
    feed(&mut t, "\x1b[?1049h");
    assert_eq!(t.kitty_flags(), KittyFlags::empty());
    feed(&mut t, "\x1b[?1049l");
    assert_eq!(t.kitty_flags(), KittyFlags::empty());
}

#[test]
fn kitty_flags_of_two_terminals_are_independent() {
    let mut a = term(10, 5);
    let mut b = term(10, 5);
    feed(&mut a, "\x1b[>31u");
    assert_eq!(a.kitty_flags(), KittyFlags::all());
    assert_eq!(b.kitty_flags(), KittyFlags::empty());
    assert_eq!(reply(&mut b, "\x1b[?u"), "\x1b[?0u");
}

// modifyOtherKeys, XTSHIFTESCAPE and the key options from the terminal.

#[test]
fn modify_other_keys_state_follows_the_sequences() {
    let mut t = term(10, 5);
    let mok = |t: &Terminal| t.key_options().modify_other_keys_state_2;
    assert!(!mok(&t));
    feed(&mut t, "\x1b[>4;2m");
    assert!(mok(&t));
    // Invalid forms change nothing.
    feed(&mut t, "\x1b[>5;2m\x1b[>4;2;1m");
    assert!(mok(&t));
    // Any other format clears it.
    feed(&mut t, "\x1b[>4m");
    assert!(!mok(&t));
    feed(&mut t, "\x1b[>4;2m\x1b[>4;1m");
    assert!(!mok(&t));
    feed(&mut t, "\x1b[>4;2m\x1b[>m");
    assert!(!mok(&t));
    feed(&mut t, "\x1b[>4;2m\x1b[>1m");
    assert!(!mok(&t));
    // CSI > n reverts to numeric-except.
    feed(&mut t, "\x1b[>4;2m\x1b[>4n");
    assert!(!mok(&t));
    // Soft and full reset clear it.
    feed(&mut t, "\x1b[>4;2m\x1b[!p");
    assert!(!mok(&t));
    feed(&mut t, "\x1b[>4;2m\x1bc");
    assert!(!mok(&t));
}

#[test]
fn key_options_read_the_terminal_modes() {
    let mut t = term(10, 5);
    let o = t.key_options();
    assert_eq!(
        o,
        KeyOptions {
            ignore_keypad_with_numlock: true,
            alt_esc_prefix: true,
            ..KeyOptions::default()
        },
        "defaults: modes 1035 and 1036 on"
    );
    feed(
        &mut t,
        "\x1b[?1h\x1b=\x1b[?67h\x1b[?1035l\x1b[?1036l\x1b[>4;2m\x1b[>3u",
    );
    assert_eq!(
        t.key_options(),
        KeyOptions {
            cursor_key_application: true,
            keypad_key_application: true,
            backarrow_key_mode: true,
            ignore_keypad_with_numlock: false,
            alt_esc_prefix: false,
            modify_other_keys_state_2: true,
            kitty_flags: flags(3),
            macos_option_as_alt: OptionAsAlt::False,
        }
    );
}

#[test]
fn xtshiftescape() {
    let mut t = term(10, 5);
    assert_eq!(t.mouse_shift_capture(), None);
    feed(&mut t, "\x1b[>1s");
    assert_eq!(t.mouse_shift_capture(), Some(true));
    feed(&mut t, "\x1b[>2s");
    assert_eq!(t.mouse_shift_capture(), Some(true), "invalid value ignored");
    feed(&mut t, "\x1b[>s");
    assert_eq!(t.mouse_shift_capture(), Some(false));
    feed(&mut t, "\x1b[>1s\x1bc");
    assert_eq!(t.mouse_shift_capture(), None);
}

#[test]
fn mouse_shift_capture_setting_and_request() {
    // Ghostty's Surface.mouseShiftCapture: never and always win, otherwise
    // the program's request, otherwise the setting.
    use MouseShiftCapture::*;
    for req in [None, Some(false), Some(true)] {
        assert!(!Never.captures(req));
        assert!(Always.captures(req));
    }
    assert!(!False.captures(None));
    assert!(True.captures(None));
    assert!(False.captures(Some(true)));
    assert!(!True.captures(Some(false)));
}

// Mouse.

fn test_size() -> MouseSize {
    MouseSize {
        screen_width: 1000,
        screen_height: 1000,
        cell_width: 1,
        cell_height: 1,
        ..MouseSize::default()
    }
}

fn mouse_opts(tracking: MouseTracking, format: MouseFormat) -> MouseOptions {
    MouseOptions {
        tracking,
        format,
        size: test_size(),
        any_button_pressed: false,
    }
}

fn mev(button: Option<MouseButton>, action: MouseAction, x: f32, y: f32) -> MouseEvent {
    MouseEvent {
        action,
        button,
        mods: Mods::empty(),
        x,
        y,
    }
}

fn mouse(event: MouseEvent, opts: MouseOptions, last: &mut Option<CellPos>) -> Vec<u8> {
    let mut out = Vec::new();
    encode_mouse(&event, &opts, Some(last), &mut out);
    out
}

#[test]
fn x10_press_left() {
    // Ghostty: mouse_encode.zig "x10 press left".
    let ev = MouseEvent {
        mods: Mods::SHIFT | Mods::ALT | Mods::CTRL,
        ..mev(Some(MouseButton::Left), MouseAction::Press, 0.0, 0.0)
    };
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::X10, MouseFormat::X10),
        &mut None,
    );
    assert_eq!(out, [0x1b, b'[', b'M', 32, 33, 33]);
}

#[test]
fn x10_ignores_release() {
    // Ghostty: mouse_encode.zig "x10 ignores release".
    let ev = mev(Some(MouseButton::Left), MouseAction::Release, 0.0, 0.0);
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::X10, MouseFormat::X10),
        &mut None,
    );
    assert!(out.is_empty());
}

#[test]
fn normal_ignores_motion() {
    // Ghostty: mouse_encode.zig "normal ignores motion".
    let ev = mev(Some(MouseButton::Left), MouseAction::Motion, 0.0, 0.0);
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::Normal, MouseFormat::Sgr),
        &mut None,
    );
    assert!(out.is_empty());
}

#[test]
fn button_mode_requires_button() {
    // Ghostty: mouse_encode.zig "button mode requires button".
    let ev = mev(None, MouseAction::Motion, 0.0, 0.0);
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::Button, MouseFormat::Sgr),
        &mut None,
    );
    assert!(out.is_empty());
}

#[test]
fn sgr_release_keeps_button_identity() {
    // Ghostty: mouse_encode.zig "sgr release keeps button identity".
    let ev = mev(Some(MouseButton::Right), MouseAction::Release, 4.0, 5.0);
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::Any, MouseFormat::Sgr),
        &mut None,
    );
    assert_eq!(out, b"\x1b[<2;5;6m");
}

#[test]
fn sgr_motion_with_no_button() {
    // Ghostty: mouse_encode.zig "sgr motion with no button".
    let ev = mev(None, MouseAction::Motion, 1.0, 2.0);
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::Any, MouseFormat::Sgr),
        &mut None,
    );
    assert_eq!(out, b"\x1b[<35;2;3M");
}

#[test]
fn urxvt_with_modifiers() {
    // Ghostty: mouse_encode.zig "urxvt with modifiers".
    let ev = MouseEvent {
        mods: Mods::SHIFT | Mods::ALT | Mods::CTRL,
        ..mev(Some(MouseButton::Left), MouseAction::Press, 2.0, 3.0)
    };
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::Any, MouseFormat::Urxvt),
        &mut None,
    );
    assert_eq!(out, b"\x1b[60;3;4M");
}

#[test]
fn utf8_encodes_large_coordinates() {
    // Ghostty: mouse_encode.zig "utf8 encodes large coordinates".
    let ev = mev(Some(MouseButton::Left), MouseAction::Press, 300.0, 400.0);
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::Any, MouseFormat::Utf8),
        &mut None,
    );
    assert_eq!(&out[..4], &[0x1b, b'[', b'M', 32]);
    let rest: Vec<char> = std::str::from_utf8(&out[4..])
        .expect("UTF-8")
        .chars()
        .collect();
    // 333 and 433
    assert_eq!(rest, ['\u{14d}', '\u{1b1}']);
}

#[test]
fn utf8_encodes_extended_mouse_buttons() {
    // Ghostty: mouse_encode.zig "utf8 encodes extended mouse buttons".
    let ev = mev(Some(MouseButton::Eight), MouseAction::Press, 2.0, 3.0);
    let mut out = Vec::new();
    encode_mouse(
        &ev,
        &mouse_opts(MouseTracking::Any, MouseFormat::Utf8),
        None,
        &mut out,
    );
    assert_eq!(out, "\x1b[M\u{a0}#$".as_bytes());
}

#[test]
fn x10_coordinate_limit() {
    // Ghostty: mouse_encode.zig "x10 coordinate limit".
    let ev = mev(Some(MouseButton::Left), MouseAction::Press, 223.0, 0.0);
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::X10, MouseFormat::X10),
        &mut None,
    );
    assert!(out.is_empty());
    // 222 is the last column that fits.
    let ev = mev(Some(MouseButton::Left), MouseAction::Press, 222.0, 0.0);
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::X10, MouseFormat::X10),
        &mut None,
    );
    assert_eq!(out, [0x1b, b'[', b'M', 32, 255, 33]);
}

#[test]
fn sgr_wheel_button_mappings() {
    // Ghostty: mouse_encode.zig "sgr wheel button mappings".
    for (b, code) in [
        (MouseButton::Four, 64),
        (MouseButton::Five, 65),
        (MouseButton::Six, 66),
        (MouseButton::Seven, 67),
    ] {
        let ev = mev(Some(b), MouseAction::Press, 0.0, 0.0);
        let out = mouse(
            ev,
            mouse_opts(MouseTracking::Any, MouseFormat::Sgr),
            &mut None,
        );
        assert_eq!(out, format!("\x1b[<{code};1;1M").as_bytes());
    }
}

#[test]
fn urxvt_release_uses_legacy_button_3() {
    // Ghostty: mouse_encode.zig "urxvt release uses legacy button 3 encoding".
    let ev = mev(Some(MouseButton::Right), MouseAction::Release, 2.0, 3.0);
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::Any, MouseFormat::Urxvt),
        &mut None,
    );
    assert_eq!(out, b"\x1b[35;3;4M");
}

#[test]
fn unsupported_button_is_ignored() {
    // Ghostty: mouse_encode.zig "unsupported button is ignored".
    let ev = mev(Some(MouseButton::Ten), MouseAction::Press, 1.0, 1.0);
    let out = mouse(
        ev,
        mouse_opts(MouseTracking::Any, MouseFormat::Sgr),
        &mut None,
    );
    assert!(out.is_empty());
}

#[test]
fn sgr_pixels() {
    // Ghostty: mouse_encode.zig "sgr pixels uses terminal-space cursor coordinates".
    // Ghostty: mouse_encode.zig "sgr pixels release keeps button identity".
    let opts = mouse_opts(MouseTracking::Any, MouseFormat::SgrPixels);
    let ev = mev(Some(MouseButton::Left), MouseAction::Press, 10.0, 20.0);
    assert_eq!(mouse(ev, opts, &mut None), b"\x1b[<0;10;20M");
    let ev = mev(Some(MouseButton::Right), MouseAction::Release, 10.0, 20.0);
    assert_eq!(mouse(ev, opts, &mut None), b"\x1b[<2;10;20m");
}

#[test]
fn position_at_viewport_boundary_is_in_final_cell() {
    // Ghostty: mouse_encode.zig "position exactly at viewport boundary is encoded in final cell".
    let opts = MouseOptions {
        size: MouseSize {
            screen_width: 10,
            screen_height: 10,
            cell_width: 2,
            cell_height: 2,
            ..MouseSize::default()
        },
        ..mouse_opts(MouseTracking::Any, MouseFormat::Sgr)
    };
    let ev = mev(Some(MouseButton::Left), MouseAction::Press, 10.0, 10.0);
    assert_eq!(mouse(ev, opts, &mut None), b"\x1b[<0;5;5M");
}

#[test]
fn outside_viewport_motion() {
    // Ghostty: mouse_encode.zig "outside viewport motion with no pressed button is ignored".
    // Ghostty: mouse_encode.zig "outside viewport motion with pressed button is reported".
    let ev = mev(Some(MouseButton::Left), MouseAction::Motion, -1.0, -1.0);
    let opts = mouse_opts(MouseTracking::Any, MouseFormat::Sgr);
    assert!(mouse(ev, opts, &mut None).is_empty());
    let pressed = MouseOptions {
        any_button_pressed: true,
        ..opts
    };
    assert_eq!(mouse(ev, pressed, &mut None), b"\x1b[<32;1;1M");
}

#[test]
fn motion_is_deduped_by_last_cell_except_sgr_pixels() {
    // Ghostty: mouse_encode.zig "motion is deduped by last cell except sgr pixels".
    let mut last = None;
    let ev = mev(Some(MouseButton::Left), MouseAction::Motion, 5.0, 6.0);
    let sgr = mouse_opts(MouseTracking::Any, MouseFormat::Sgr);
    assert!(!mouse(ev, sgr, &mut last).is_empty());
    assert_eq!(last, Some(CellPos { x: 5, y: 6 }));
    assert!(mouse(ev, sgr, &mut last).is_empty());
    let px = mouse_opts(MouseTracking::Any, MouseFormat::SgrPixels);
    assert!(!mouse(ev, px, &mut last).is_empty());
}

#[test]
fn mouse_padding_and_cells() {
    // A view with padding: positions in the padding clamp to the edge
    // cells, the pixel format reports positions relative to the grid.
    let opts = MouseOptions {
        size: MouseSize {
            screen_width: 100,
            screen_height: 60,
            cell_width: 10,
            cell_height: 20,
            padding_left: 5,
            padding_top: 4,
            padding_right: 5,
            padding_bottom: 4,
        },
        ..mouse_opts(MouseTracking::Normal, MouseFormat::Sgr)
    };
    let ev = mev(Some(MouseButton::Left), MouseAction::Press, 2.0, 2.0);
    assert_eq!(mouse(ev, opts, &mut None), b"\x1b[<0;1;1M");
    let ev = mev(Some(MouseButton::Left), MouseAction::Press, 26.0, 25.0);
    assert_eq!(mouse(ev, opts, &mut None), b"\x1b[<0;3;2M");
    let ev = mev(Some(MouseButton::Left), MouseAction::Press, 99.0, 59.0);
    assert_eq!(mouse(ev, opts, &mut None), b"\x1b[<0;9;2M");
    let px = MouseOptions {
        format: MouseFormat::SgrPixels,
        ..opts
    };
    let ev = mev(Some(MouseButton::Left), MouseAction::Press, 2.4, 2.6);
    assert_eq!(mouse(ev, px, &mut None), b"\x1b[<0;-3;-1M");
}

#[test]
fn mouse_modes_follow_the_last_mode_set() {
    let mut t = term(10, 5);
    assert_eq!(t.mouse_tracking(), MouseTracking::None);
    assert_eq!(t.mouse_format(), MouseFormat::X10);
    feed(&mut t, "\x1b[?1000h");
    assert_eq!(t.mouse_tracking(), MouseTracking::Normal);
    feed(&mut t, "\x1b[?1002h");
    assert_eq!(t.mouse_tracking(), MouseTracking::Button);
    // Resetting 1000 turns tracking off although 1002 is still set.
    feed(&mut t, "\x1b[?1000l");
    assert_eq!(t.mouse_tracking(), MouseTracking::None);
    assert!(t.modes().get(kimbo_vt::Mode::MouseEventButton));
    feed(&mut t, "\x1b[?9h");
    assert_eq!(t.mouse_tracking(), MouseTracking::X10);
    feed(&mut t, "\x1b[?1003h");
    assert_eq!(t.mouse_tracking(), MouseTracking::Any);
    feed(&mut t, "\x1b[?1006h");
    assert_eq!(t.mouse_format(), MouseFormat::Sgr);
    feed(&mut t, "\x1b[?1015h");
    assert_eq!(t.mouse_format(), MouseFormat::Urxvt);
    feed(&mut t, "\x1b[?1006l");
    assert_eq!(t.mouse_format(), MouseFormat::X10);
    feed(&mut t, "\x1b[?1005h");
    assert_eq!(t.mouse_format(), MouseFormat::Utf8);
    feed(&mut t, "\x1b[?1016h");
    assert_eq!(t.mouse_format(), MouseFormat::SgrPixels);
    // DECSTR leaves the mouse alone; RIS resets it.
    feed(&mut t, "\x1b[!p");
    assert_eq!(t.mouse_tracking(), MouseTracking::Any);
    assert_eq!(t.mouse_format(), MouseFormat::SgrPixels);
    feed(&mut t, "\x1bc");
    assert_eq!(t.mouse_tracking(), MouseTracking::None);
    assert_eq!(t.mouse_format(), MouseFormat::X10);
}

#[test]
fn mouse_modes_restore_through_set_mode() {
    let mut t = term(10, 5);
    feed(&mut t, "\x1b[?1002h\x1b[?1006h\x1b[?1002;1006s");
    feed(&mut t, "\x1b[?1002l\x1b[?1006l");
    assert_eq!(t.mouse_tracking(), MouseTracking::None);
    feed(&mut t, "\x1b[?1002;1006r");
    assert_eq!(t.mouse_tracking(), MouseTracking::Button);
    assert_eq!(t.mouse_format(), MouseFormat::Sgr);
}

#[test]
fn mouse_modes_of_two_terminals_are_independent() {
    let mut a = term(10, 5);
    let b = term(10, 5);
    feed(&mut a, "\x1b[?1003h\x1b[?1006h");
    assert_eq!(a.mouse_tracking(), MouseTracking::Any);
    assert_eq!(b.mouse_tracking(), MouseTracking::None);
    assert_eq!(b.mouse_format(), MouseFormat::X10);
}

// Paste.

fn paste(data: &[u8], bracketed: bool) -> Vec<u8> {
    let mut out = Vec::new();
    encode_paste(data, PasteOptions { bracketed }, &mut out);
    out
}

#[test]
fn encode_writer_bracketed() {
    // Ghostty: paste.zig "encodeWriter bracketed".
    assert_eq!(
        paste(b"hel\x1blo\nworld", true),
        b"\x1b[200~hel lo\nworld\x1b[201~"
    );
}

#[test]
fn encode_writer_unbracketed() {
    // Ghostty: paste.zig "encodeWriter unbracketed".
    assert_eq!(paste(b"hel\x00lo\r\nworld", false), b"hel lo\r\rworld");
}

#[test]
fn encode_writer_empty() {
    // Ghostty: paste.zig "encodeWriter empty".
    assert_eq!(paste(b"", true), b"\x1b[200~\x1b[201~");
    assert_eq!(paste(b"", false), b"");
}

#[test]
fn encode_writer_chunks() {
    // Ghostty: paste.zig "encodeWriter chunks through a small writer buffer".
    // The output is one growing buffer here, so there are no chunks; the
    // result must be the same.
    assert_eq!(
        paste(b"line one\nline\x1btwo\nline three\n", true),
        b"\x1b[200~line one\nline two\nline three\n\x1b[201~"
    );
}

#[test]
fn encode_paste_frames_and_newlines() {
    // Ghostty: paste.zig "encode bracketed".
    // Ghostty: paste.zig "encode unbracketed no newlines".
    // Ghostty: paste.zig "encode unbracketed newlines".
    // Ghostty: paste.zig "encode unbracketed windows-stye newline".
    assert_eq!(paste(b"hello", true), b"\x1b[200~hello\x1b[201~");
    assert_eq!(paste(b"hello", false), b"hello");
    assert_eq!(paste(b"hello\nworld", false), b"hello\rworld");
    assert_eq!(paste(b"hello\r\nworld", false), b"hello\r\rworld");
}

#[test]
fn encode_paste_strips_unsafe_bytes() {
    // Ghostty: paste.zig "encode strip unsafe bytes mutable bracketed".
    // Ghostty: paste.zig "encode strip unsafe bytes mutable unbracketed".
    // Ghostty: paste.zig "encode strip multiple unsafe bytes".
    assert_eq!(
        paste(b"hel\x1blo\x00world", true),
        b"\x1b[200~hel lo world\x1b[201~"
    );
    assert_eq!(paste(b"hel\x03lo", false), b"hel lo");
    assert_eq!(paste(b"\x00\x08\x7f", true), b"\x1b[200~   \x1b[201~");
    // Every byte on xterm's list, and nothing else below 0x20.
    let all: Vec<u8> = (0u8..0x20).chain([0x7f]).collect();
    let out = paste(&all, true);
    let body = &out[6..out.len() - 6];
    let replaced: Vec<u8> = (0u8..0x20)
        .chain([0x7f])
        .filter(|b| body[if *b == 0x7f { 0x20 } else { usize::from(*b) }] == b' ')
        .collect();
    assert_eq!(
        replaced,
        [
            0x00, 0x03, 0x04, 0x05, 0x08, 0x0f, 0x11, 0x12, 0x13, 0x15, 0x16, 0x17, 0x1a, 0x1b,
            0x1c, 0x7f
        ]
    );
}

#[test]
fn paste_end_marker_cannot_escape_the_frame() {
    // The ESC of an embedded end marker becomes a space, so the program
    // never sees the frame end early.
    let out = paste(b"a\x1b[201~rm -rf ~\n", true);
    assert_eq!(out, b"\x1b[200~a [201~rm -rf ~\n\x1b[201~");
}

#[test]
fn is_safe() {
    // paste.zig `test isSafe`.
    assert!(is_safe_paste(b"hello"));
    assert!(is_safe_paste(b"hello\tworld"));
    assert!(!is_safe_paste(b"hello\n"));
    assert!(!is_safe_paste(b"hello\nworld"));
    assert!(!is_safe_paste(b"he\x1b[201~llo"));
    assert!(!is_safe_paste(b"hello\r"));
    assert!(!is_safe_paste(b"hello\rworld"));
    assert!(!is_safe_paste(b"hello\r\nworld"));
    assert!(!is_safe_paste(b"\r"));
}

#[test]
fn is_safe_with() {
    // paste.zig `test isSafeWith`.
    let b = PasteOptions { bracketed: true };
    let u = PasteOptions { bracketed: false };
    assert!(is_safe_paste_with(b"hello", b));
    assert!(is_safe_paste_with(b"hello\nworld", b));
    assert!(is_safe_paste_with(b"hello\rworld", b));
    assert!(is_safe_paste_with(b"hello\r\nworld", b));
    assert!(!is_safe_paste_with(b"he\x1b[201~llo", b));
    assert!(!is_safe_paste_with(b"hello\n\x1b[201~", b));
    assert!(is_safe_paste_with(b"hello", u));
    assert!(!is_safe_paste_with(b"hello\nworld", u));
    assert!(!is_safe_paste_with(b"hello\rworld", u));
    assert!(!is_safe_paste_with(b"hello\r", u));
    assert!(!is_safe_paste_with(b"he\x1b[201~llo", u));
}

#[test]
fn paste_options_follow_mode_2004() {
    let mut t = term(10, 5);
    assert!(!t.paste_options().bracketed);
    feed(&mut t, "\x1b[?2004h");
    assert!(t.paste_options().bracketed);
}

// Focus.

#[test]
fn focus_reports_need_mode_1004() {
    // focus.zig "encode focus gained" and "encode focus lost", plus the
    // mode check Ghostty's surface makes before encoding.
    let mut t = term(10, 5);
    let mut out = Vec::new();
    encode_focus(true, t.modes(), &mut out);
    assert!(out.is_empty());
    feed(&mut t, "\x1b[?1004h");
    encode_focus(true, t.modes(), &mut out);
    assert_eq!(out, b"\x1b[I");
    out.clear();
    encode_focus(false, t.modes(), &mut out);
    assert_eq!(out, b"\x1b[O");
}

// Clicks at the prompt (OSC 133 cl=).

/// Ghostty's tests set `semantic_prompt.click = .{ .cl = .line }` and the
/// cursor's semantic content directly; here OSC 133 does it: `A;cl=line`
/// starts the prompt (`.prompt = .initial`), `B` the input
/// (`.input = .clear_explicit`), `C` output, `P;k=c` a continuation
/// prompt. `cursorAbsolute(x, y)` is CUP.
const PROMPT: &str = "\x1b]133;A;cl=line\x07";
const INPUT: &str = "\x1b]133;B\x07";
const OUTPUT: &str = "\x1b]133;C\x07";

fn cup(x: u16, y: u16) -> String {
    format!("\x1b[{};{}H", y + 1, x + 1)
}

fn move_of(t: &Terminal, x: u16, y: u16) -> (usize, usize) {
    let m = t.prompt_click_move(x, y);
    (m.left, m.right)
}

#[test]
fn prompt_click_move_line_right_basic() {
    // Ghostty: Screen.zig "Screen: promptClickMove line right basic".
    let mut t = term_no_scrollback(20, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}hello{}", cup(2, 0)));
    assert_eq!(move_of(&t, 4, 0), (0, 2));
}

#[test]
fn prompt_click_move_line_right_cursor_not_on_input() {
    // Ghostty: Screen.zig "Screen: promptClickMove line right cursor not on input".
    let mut t = term_no_scrollback(20, 5);
    feed(
        &mut t,
        &format!("{PROMPT}> {INPUT}hello{OUTPUT}{}", cup(0, 0)),
    );
    assert_eq!(t.prompt_click_move(4, 0), PromptClickMove::ZERO);
}

#[test]
fn prompt_click_move_line_right_click_on_same_position() {
    // Ghostty: Screen.zig "Screen: promptClickMove line right click on same position".
    let mut t = term_no_scrollback(20, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}hello{}", cup(4, 0)));
    assert_eq!(t.prompt_click_move(4, 0), PromptClickMove::ZERO);
}

#[test]
fn prompt_click_move_line_right_skips_non_input_cells() {
    // Ghostty: Screen.zig "Screen: promptClickMove line right skips non-input cells".
    let mut t = term_no_scrollback(20, 5);
    feed(
        &mut t,
        &format!("{PROMPT}> {INPUT}h{OUTPUT}X{INPUT}llo{}", cup(2, 0)),
    );
    assert_eq!(move_of(&t, 5, 0), (0, 2));
}

#[test]
fn prompt_click_move_line_right_soft_wrapped_line() {
    // Ghostty: Screen.zig "Screen: promptClickMove line right soft-wrapped line".
    let mut t = term_no_scrollback(10, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}abcdefghij"));
    assert_eq!(plain(&t).trim_end(), "> abcdefgh\nij");
    feed(&mut t, &cup(2, 0));
    assert_eq!(move_of(&t, 1, 1), (0, 9));
}

#[test]
fn prompt_click_move_disabled_when_click_is_none() {
    // Ghostty: Screen.zig "Screen: promptClickMove disabled when click is none".
    let mut t = term_no_scrollback(20, 5);
    assert_eq!(t.prompt_click(), kimbo_vt::PromptClick::None);
    feed(
        &mut t,
        &format!("\x1b]133;A\x07> {INPUT}hello{}", cup(2, 0)),
    );
    assert_eq!(t.prompt_click_move(4, 0), PromptClickMove::ZERO);
}

#[test]
fn prompt_click_move_line_right_stops_at_hard_wrap() {
    // Ghostty: Screen.zig "Screen: promptClickMove line right stops at hard wrap".
    let mut t = term_no_scrollback(20, 5);
    feed(
        &mut t,
        &format!("{PROMPT}> {INPUT}hello\r\nworld{}", cup(2, 0)),
    );
    assert_eq!(move_of(&t, 0, 1), (0, 5));
}

#[test]
fn prompt_click_move_line_right_stops_at_non_continuation_row() {
    // Ghostty: Screen.zig "Screen: promptClickMove line right stops at non-continuation row".
    let mut t = term_no_scrollback(20, 5);
    feed(
        &mut t,
        &format!(
            "{PROMPT}> {INPUT}hello\r\n\x1b]133;P;k=c\x07{INPUT}world\r\n{PROMPT}> {INPUT}again"
        ),
    );
    assert_eq!(plain(&t).trim_end(), "> hello\nworld\n> again");
    feed(&mut t, &cup(0, 1));
    assert_eq!(move_of(&t, 2, 2), (0, 5));
}

#[test]
fn prompt_click_move_line_left_basic() {
    // Ghostty: Screen.zig "Screen: promptClickMove line left basic".
    let mut t = term_no_scrollback(20, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}hello{}", cup(6, 0)));
    assert_eq!(move_of(&t, 2, 0), (4, 0));
}

#[test]
fn prompt_click_move_line_left_skips_non_input_cells() {
    // Ghostty: Screen.zig "Screen: promptClickMove line left skips non-input cells".
    let mut t = term_no_scrollback(20, 5);
    feed(
        &mut t,
        &format!("{PROMPT}> {INPUT}h{OUTPUT}X{INPUT}llo{}", cup(6, 0)),
    );
    assert_eq!(move_of(&t, 2, 0), (3, 0));
}

#[test]
fn prompt_click_move_line_left_soft_wrapped_line() {
    // Ghostty: Screen.zig "Screen: promptClickMove line left soft-wrapped line".
    let mut t = term_no_scrollback(10, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}abcdefghij"));
    assert_eq!(plain(&t).trim_end(), "> abcdefgh\nij");
    feed(&mut t, &cup(1, 1));
    assert_eq!(move_of(&t, 2, 0), (9, 0));
}

#[test]
fn prompt_click_move_line_left_stops_at_hard_wrap() {
    // Ghostty: Screen.zig "Screen: promptClickMove line left stops at hard wrap".
    let mut t = term_no_scrollback(20, 5);
    feed(
        &mut t,
        &format!("{PROMPT}> {INPUT}hello\r\nworld{}", cup(4, 1)),
    );
    assert_eq!(move_of(&t, 2, 0), (4, 0));
}

#[test]
fn prompt_click_move_click_right_of_input_same_line() {
    // Ghostty: Screen.zig "Screen: promptClickMove click right of input same line".
    let mut t = term_no_scrollback(20, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}hello{}", cup(2, 0)));
    assert_eq!(move_of(&t, 15, 0), (0, 5));
}

#[test]
fn prompt_click_move_click_right_of_input_cursor_at_end() {
    // Ghostty: Screen.zig "Screen: promptClickMove click right of input cursor at end".
    let mut t = term_no_scrollback(20, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}hello"));
    assert_eq!(move_of(&t, 15, 0), (0, 0));
}

#[test]
fn prompt_click_move_click_right_of_input_on_lower_line() {
    // Ghostty: Screen.zig "Screen: promptClickMove click right of input on lower line".
    let mut t = term_no_scrollback(20, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}hello{}", cup(2, 0)));
    assert_eq!(move_of(&t, 5, 1), (0, 5));
}

#[test]
fn prompt_click_move_click_right_of_input_cursor_at_end_lower_line() {
    // Ghostty: Screen.zig "Screen: promptClickMove click right of input cursor at end lower line".
    let mut t = term_no_scrollback(20, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}hello"));
    assert_eq!(move_of(&t, 5, 1), (0, 0));
}

#[test]
fn prompt_click_move_click_right_of_input_cursor_on_last_char() {
    // Ghostty: Screen.zig "Screen: promptClickMove click right of input cursor on last char".
    let mut t = term_no_scrollback(20, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}hello{}", cup(6, 0)));
    assert_eq!(move_of(&t, 15, 0), (0, 1));
}

#[test]
fn prompt_click_move_out_of_range_click_is_zero() {
    let mut t = term_no_scrollback(20, 5);
    feed(&mut t, &format!("{PROMPT}> {INPUT}hello{}", cup(2, 0)));
    assert_eq!(t.prompt_click_move(20, 0), PromptClickMove::ZERO);
    assert_eq!(t.prompt_click_move(0, 5), PromptClickMove::ZERO);
}

#[test]
fn prompt_click_move_encodes_cursor_keys() {
    let m = PromptClickMove { left: 2, right: 1 };
    let mut out = Vec::new();
    m.encode(false, &mut out);
    assert_eq!(out, b"\x1b[D\x1b[D\x1b[C");
    out.clear();
    m.encode(true, &mut out);
    assert_eq!(out, b"\x1bOD\x1bOD\x1bOC");
}
